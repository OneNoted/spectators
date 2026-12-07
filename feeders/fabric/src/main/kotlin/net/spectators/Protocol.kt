package net.spectators

import com.google.gson.Gson
import java.io.DataOutput
import java.nio.ByteBuffer

internal val gson = Gson()
internal const val MAX_BACKLOG = 96 * 1024 * 1024

internal enum class Kind(val id: Int) {
    HELLO(1), CONFIG(2), PLAY(3), POSE(4), STATUS(5), CHAT(6), HISTORY_DONE(7),
    POSITIONS(8), SWING(9), DIG(10), EQUIPMENT(11), OFFLINE(12), INVENTORY(13), TIME(14)
}

internal class Frame(val kind: Kind, val bytes: ByteArray = byteArrayOf()) {
    val size get() = bytes.size + 5

    fun write(out: DataOutput) {
        out.writeInt(bytes.size + 1)
        out.writeByte(kind.id)
        out.write(bytes)
    }
}

/** When the packets after it were received (unix ms), so a replay is dated by when it happened. */
internal fun time(millis: Long) = Frame(Kind.TIME, ByteBuffer.allocate(8).putLong(millis).array())

internal fun json(kind: Kind, value: Any) = Frame(kind, gson.toJson(value).toByteArray(Charsets.UTF_8))

internal data class Pose(val x: Double, val y: Double, val z: Double, val yaw: Float, val pitch: Float, val onGround: Boolean) {
    fun frame() = Frame(Kind.POSE, ByteBuffer.allocate(33)
        .putDouble(x).putDouble(y).putDouble(z).putFloat(yaw).putFloat(pitch).put(if (onGround) 1 else 0).array())
}

// Sealed pages are shared with the writer. Attaching a camera copies only page references
// and at most one short, unfinished page while the packet recorder holds its lock.
internal class History private constructor(private val budget: Int, inherited: Map<Int, Page>) {
    constructor(budget: Int = MAX_BACKLOG) : this(budget, emptyMap())

    private companion object {
        const val REGISTRY_DATA = 7
        const val ENABLED_FEATURES = 13
        const val TAGS = 14
        const val KNOWN_PACKS = 15
        val registryOrder = listOf(KNOWN_PACKS, ENABLED_FEATURES, REGISTRY_DATA, TAGS)
    }

    private class Page {
        val frames = ArrayList<Frame>()
        var cost = 0
        var wireBytes = 0
        fun append(frame: Frame) {
            frames.add(frame)
            wireBytes += frame.size
            cost += frame.size + 32 // include a charge for the object and its array
        }
    }

    private val bootstrap = ArrayList<Page>()
    private val play = ArrayDeque<Page>()
    // A reconfiguration can return straight to play without sending any registries.
    // Carry the last effective vanilla configuration across that transition on this channel.
    private val baseline = inherited.toMutableMap()
    private val updated = mutableMapOf<Int, Page>()
    private var pinned = inherited.values.sumOf { it.cost }
    var wireBytes = inherited.values.sumOf { it.wireBytes }
        private set
    private var used = pinned
    private var receivedLogin = false
    private var stamped = -1L // the second the last TIME frame told
    var replayable = true
        private set

    private fun trackRegistry(frame: Frame) {
        val id = frame.bytes.firstOrNull()?.toInt() ?: return
        if (id !in registryOrder) return
        baseline.remove(id)?.let { old ->
            pinned -= old.cost
            used -= old.cost
            wireBytes -= old.wireBytes
        }
        // Each registry has its own data packet. The other three describe complete settings.
        val page = if (id == REGISTRY_DATA) updated.getOrPut(id) { Page() }
                   else Page().also { updated[id] = it }
        page.append(frame)
    }

    /** Record a packet received at [now] (unix ms). Returns the TIME frame placed before it, if one was due. */
    fun add(frame: Frame, now: Long = System.currentTimeMillis()): Frame? {
        if (!replayable) return null
        if (frame.kind == Kind.CONFIG) trackRegistry(frame)
        val pages: MutableList<Page> = if (receivedLogin) play else bootstrap
        val tail = pages.lastOrNull()
        val fresh = tail == null || tail.frames.size >= 256 || tail.cost >= 256 * 1024
        // One TIME per second of packets, and one at the head of every page: a page that outlives
        // the ones before it still says when its packets arrived.
        val stamp = if (fresh || now / 1000 != stamped) time(now) else null
        val cost = frame.size + 32 + (stamp?.let { it.size + 32 } ?: 0)
        if (!receivedLogin && pinned + cost > budget) {
            replayable = false
            bootstrap.clear()
            updated.clear()
            baseline.clear()
            return null
        }
        val page = if (fresh) Page().also(pages::add) else tail!!
        stamp?.let(page::append)
        page.append(frame)
        stamped = now / 1000
        used += cost
        wireBytes += frame.size + (stamp?.size ?: 0)
        if (!receivedLogin) {
            pinned += cost
            // ClientboundLoginPacket, protocol 777. Keep configuration and join-game across eviction.
            receivedLogin = frame.kind == Kind.PLAY && frame.bytes.firstOrNull() == 0x32.toByte()
        }
        while (used > budget && play.isNotEmpty()) {
            val evicted = play.removeFirst()
            used -= evicted.cost
            wireBytes -= evicted.wireBytes
        }
        return stamp
    }

    // The channel is done writing this epoch. Reuse its registry pages by reference.
    fun reconfigured() = History(budget, baseline + updated)

    fun snapshot(): List<List<Frame>> {
        fun freeze(pages: List<Page>): List<List<Frame>> = pages.mapIndexed { i, p ->
            if (i == pages.lastIndex) p.frames.toList() else p.frames
        }
        return registryOrder.mapNotNull { baseline[it]?.frames } + freeze(bootstrap) + freeze(play)
    }
}
