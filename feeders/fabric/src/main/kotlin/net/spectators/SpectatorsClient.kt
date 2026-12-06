package net.spectators

import com.google.gson.JsonParser
import com.google.gson.JsonPrimitive
import com.mojang.serialization.JsonOps
import io.netty.buffer.ByteBuf
import io.netty.buffer.ByteBufUtil
import io.netty.buffer.Unpooled
import io.netty.channel.Channel
import io.netty.util.AttributeKey
import net.fabricmc.api.ClientModInitializer
import net.fabricmc.loader.api.FabricLoader
import net.minecraft.client.Minecraft
import net.minecraft.client.player.LocalPlayer
import net.minecraft.core.BlockPos
import net.minecraft.core.registries.BuiltInRegistries
import net.minecraft.network.Connection
import net.minecraft.network.ConnectionProtocol
import net.minecraft.network.RegistryFriendlyByteBuf
import net.minecraft.network.chat.Component
import net.minecraft.network.chat.ComponentSerialization
import net.minecraft.world.entity.Entity
import net.minecraft.world.item.ItemStack
import net.spectators.mixin.ConnectionAccess
import net.spectators.mixin.GameModeAccess
import org.slf4j.LoggerFactory
import java.net.URI
import java.nio.file.Files
import kotlin.math.ceil

internal fun packetBytes(input: ByteBuf) =
    ByteBufUtil.getBytes(input, input.readerIndex(), input.readableBytes(), true)

class SpectatorsClient : ClientModInitializer {
    override fun onInitializeClient() {
        val file = FabricLoader.getInstance().configDir.resolve("spectators.json")
        try {
            val config = if (Files.exists(file)) Files.newBufferedReader(file).use { JsonParser.parseReader(it).asJsonObject } else null
            if (config?.get("enabled")?.asBoolean == false) return
            val address = URI("tcp://" + (config?.get("address")?.asString ?: "127.0.0.1:25567"))
            require(address.host != null && address.port in 1..65535 && address.path.isEmpty())
            feed = Feed(address.host, address.port).also { it.start() }
        } catch (e: Exception) {
            LoggerFactory.getLogger("spectators").warn("Cannot start spectator feed using {}: {}", file, e.message)
        }
    }

    companion object {
        @Volatile private var feed: Feed? = null
        private val recordingKey = AttributeKey.valueOf<Recording>("spectators.recording")
        private var state: PlayerState? = null // accessed only on the client thread

        @JvmStatic fun packet(channel: Channel, phase: ConnectionProtocol, bytes: ByteBuf) {
            val output = feed ?: return
            val kind = when (phase) {
                ConnectionProtocol.CONFIGURATION -> Kind.CONFIG
                ConnectionProtocol.PLAY -> Kind.PLAY
                else -> return
            }
            val attr = channel.attr(recordingKey)
            var rec = attr.get()
            if (rec == null) {
                rec = output.begin()
                attr.set(rec)
                channel.closeFuture().addListener { attr.getAndSet(null)?.let(output::leave) }
            } else if (kind == Kind.CONFIG && rec.playing) {
                rec = output.begin(rec)
                attr.set(rec)
            }
            rec.playing = kind == Kind.PLAY
            output.packet(rec, Frame(kind, packetBytes(bytes)))
        }

        @JvmStatic fun join(connection: Connection) {
            val output = feed ?: return
            val channel = (connection as ConnectionAccess).`spectators$channel`()
            val rec = channel.attr(recordingKey).get() ?: return
            val mc = Minecraft.getInstance()
            val p = mc.player ?: return
            state = PlayerState(output, rec, connection)
            output.join(rec, json(Kind.HELLO, mapOf("v" to 2, "version" to "26.3", "username" to p.gameProfile.name,
                "uuid" to p.uuid.toString(), "entityId" to p.id)))
            mc.gui.hud.chat.addClientSystemMessage(Component.literal("spectators: sharing this world with your spectator server"))
        }

        @JvmStatic fun tick(mc: Minecraft) {
            val s = state ?: return
            if (mc.connection?.connection !== s.connection || mc.player == null) {
                state = null
                return
            }
            s.sample(mc, mc.player!!)
        }

        @JvmStatic fun swing() { state?.send(Frame(Kind.SWING)) }

        @JvmStatic fun chat(line: Component) {
            val s = state ?: return
            val level = Minecraft.getInstance().level ?: return
            val value = ComponentSerialization.CODEC.encodeStart(level.registryAccess().createSerializationContext(JsonOps.INSTANCE), line)
                .result().orElseGet { JsonPrimitive(line.string) }
            s.send(json(Kind.CHAT, mapOf("plain" to line.string, "json" to value)))
        }
    }
}

private fun pose(e: Entity) = Pose(e.x, e.y, e.z, e.yRot, e.xRot, e.onGround())

private data class Status(val health: Float, val food: Int, val saturation: Float, val xp: Int, val dim: String,
                          val x: Double, val y: Double, val z: Double, val held: String?, val heldId: String?,
                          val ping: Int?, val players: Int, val dig: Boolean)

private class PlayerState(private val feed: Feed, private val rec: Recording, val connection: Connection) {
    private var lastPose: Pose? = null
    private var lastStatus: Status? = null
    private val lastStacks = arrayOfNulls<ItemStack>(46)
    private val slots = Array(46) { "00" }
    private var equipment = emptyList<String>()
    private var dig: BlockPos? = null

    fun send(frame: Frame, remember: Boolean = false) = feed.publish(rec, frame, remember)

    fun sample(mc: Minecraft, p: LocalPlayer) {
        val level = mc.level ?: return
        val pos = pose(p)
        if (pos != lastPose) {
            send(pos.frame(), true)
            lastPose = pos
        }
        val gameMode = mc.gameMode
        val target = if (gameMode?.isDestroying == true) (gameMode as GameModeAccess).`spectators$destroyPos`() else null
        if (target != dig) {
            dig = target
            if (target == null) send(json(Kind.DIG, mapOf("end" to true)), true)
            else {
                val speed = level.getBlockState(target).getDestroyProgress(p, level, target)
                val ms = if (speed > 0) ceil(1.0 / speed).toLong().coerceIn(1, 12000) * 50 else 1000
                send(json(Kind.DIG, mapOf("x" to target.x, "y" to target.y, "z" to target.z, "ms" to ms)), true)
            }
        }
        val held = p.mainHandItem
        val info = mc.connection
        val status = Status(p.health, p.foodData.foodLevel, p.foodData.saturationLevel, p.experienceLevel,
            level.dimension().identifier().toString(), p.x, p.y, p.z, held.takeUnless { it.isEmpty }?.hoverName?.string,
            held.takeUnless { it.isEmpty }?.let { BuiltInRegistries.ITEM.getKey(it.item).path },
            info?.getPlayerInfo(p.uuid)?.latency, info?.onlinePlayers?.size ?: 0, target != null)
        if (status != lastStatus) {
            send(json(Kind.STATUS, status), true)
            lastStatus = status
        }

        var changed = false
        for (i in slots.indices) {
            val item = p.inventoryMenu.getSlot(i).item
            if (lastStacks[i]?.let { ItemStack.matches(it, item) } == true) continue
            slots[i] = if (item.isEmpty) "00" else {
                val buf = RegistryFriendlyByteBuf(Unpooled.buffer(), level.registryAccess())
                try {
                    ItemStack.OPTIONAL_STREAM_CODEC.encode(buf, item)
                    ByteBufUtil.hexDump(buf)
                } finally { buf.release() }
            }
            lastStacks[i] = item.copy()
            changed = true
        }
        if (changed) send(json(Kind.INVENTORY, mapOf("slots" to slots)), true)
        val worn = listOf(slots[36 + p.inventory.selectedSlot], slots[45], slots[8], slots[7], slots[6], slots[5])
        if (worn != equipment) {
            send(json(Kind.EQUIPMENT, mapOf("slots" to worn)), true)
            equipment = worn
        }
        val req = feed.takeRequest(rec) ?: return
        val entities = level.entitiesForRendering().filter { it !== p }.map { e ->
            mapOf("id" to e.id, "uuid" to e.uuid, "x" to e.x, "y" to e.y, "z" to e.z,
                "yaw" to e.yRot, "pitch" to e.xRot, "headYaw" to e.yHeadRot, "onGround" to e.onGround())
        }
        req.reply(json(Kind.POSITIONS, mapOf("req" to req.id, "bot" to pos, "entities" to entities)))
    }
}
