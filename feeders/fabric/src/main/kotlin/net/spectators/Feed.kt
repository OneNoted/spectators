package net.spectators

import com.google.gson.JsonParser
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.LinkedBlockingQueue
import org.slf4j.LoggerFactory

internal class PositionRequest(val id: Long, val reply: (Frame) -> Unit)

internal class Recording(val history: History = History()) {
    var hello: Frame? = null
    val current = linkedMapOf<Kind, Frame>()
    var playing = false
}

// Only the accept, reader and writer threads own sockets. Producers just publish immutable frames.
internal class Feed(private val host: String, private val port: Int) {
    private val log = LoggerFactory.getLogger("spectators")
    private var active: Recording? = null
    private var camera: Camera? = null

    private class Delivery(val pages: List<List<Frame>>, val charge: Int)
    private class Camera(val socket: Socket) {
        val queue = LinkedBlockingQueue<Delivery>(8192)
        val requests = ArrayBlockingQueue<PositionRequest>(64)
        var queuedBytes = 0
        @Volatile var failed = false
    }

    fun start() {
        Thread.ofVirtual().name("spectators-listener").start {
            var delay = 500L
            while (true) {
                try {
                    ServerSocket().use { listener ->
                        listener.reuseAddress = true
                        listener.bind(InetSocketAddress(host, port))
                        listener.soTimeout = 250
                        delay = 500
                        log.info("Listening for spectators at {}:{}", host, port)
                        while (true) {
                            val socket = try { listener.accept() } catch (_: SocketTimeoutException) { null }
                            if (socket != null) connect(socket)
                            val failed = synchronized(this) { camera?.takeIf { it.failed } }
                            if (failed != null) disconnect(failed)
                        }
                    }
                } catch (e: Exception) {
                    log.warn("Feed listener at {}:{}: {}", host, port, e.message)
                    Thread.sleep(delay)
                    delay = (delay * 2).coerceAtMost(30_000)
                }
            }
        }
    }

    private fun connect(socket: Socket) {
        val peer = Camera(socket)
        socket.tcpNoDelay = true
        val previous = synchronized(this) {
            val old = camera
            camera = peer
            replay()
            old
        }
        previous?.let(::disconnect)
        Thread.ofVirtual().name("spectators-writer").start {
            try {
                val out = DataOutputStream(BufferedOutputStream(socket.getOutputStream()))
                while (!peer.failed) {
                    val job = peer.queue.poll(250, java.util.concurrent.TimeUnit.MILLISECONDS) ?: continue
                    synchronized(this) { peer.queuedBytes -= job.charge }
                    for (page in job.pages) for (frame in page) frame.write(out)
                    out.flush()
                }
            } catch (_: java.io.IOException) {
                // A restarted camera will request a fresh replay.
            } finally { disconnect(peer) }
        }
        Thread.ofVirtual().name("spectators-requests").start {
            try {
                val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
                while (!peer.failed) {
                    val size = input.readInt()
                    if (size !in 1..8192) break
                    val type = input.readUnsignedByte()
                    val data = ByteArray(size - 1).also(input::readFully)
                    if (type == 0x81) {
                        val req = JsonParser.parseString(data.toString(Charsets.UTF_8)).asJsonObject["req"].asLong
                        if (!requestPositions(peer, req)) break
                    }
                }
            } catch (_: Exception) {
                // EOF or a malformed camera request only closes this feed connection.
            } finally { disconnect(peer) }
        }
    }

    @Synchronized private fun requestPositions(peer: Camera, id: Long): Boolean {
        if (camera !== peer) return false
        val world = active
        if (world?.hello == null) {
            send(json(Kind.POSITIONS, mapOf("req" to id, "entities" to emptyList<Any>())))
            return true
        }
        return peer.requests.offer(PositionRequest(id) { frame ->
            synchronized(this) {
                if (active === world && camera === peer) send(frame)
            }
        })
    }

    private fun disconnect(peer: Camera) {
        synchronized(this) {
            peer.failed = true
            if (camera === peer) camera = null
        }
        peer.socket.close()
    }

    // Called with this feed's monitor held. Never wait for a slow camera.
    private fun enqueue(pages: List<List<Frame>>, charge: Int) {
        val peer = camera ?: return
        if (peer.failed) return
        if (charge > MAX_BACKLOG - peer.queuedBytes || !peer.queue.offer(Delivery(pages, charge))) {
            peer.failed = true
        } else peer.queuedBytes += charge
    }

    private fun send(frame: Frame) = enqueue(listOf(listOf(frame)), frame.size)

    private fun replay() {
        val rec = active
        val hello = rec?.hello
        if (rec == null || hello == null || !rec.history.replayable) {
            send(json(Kind.OFFLINE, mapOf("reason" to "waiting for a multiplayer world")))
            return
        }
        val done = Frame(Kind.HISTORY_DONE)
        val current = rec.current.values.toList()
        val pages = listOf(listOf(hello)) + rec.history.snapshot() + listOf(listOf(done), current)
        enqueue(pages, hello.size + rec.history.wireBytes + done.size + current.sumOf { it.size })
    }

    @Synchronized fun begin(previous: Recording? = null): Recording {
        active?.let(::leave)
        return Recording(previous?.history?.reconfigured() ?: History()).also { active = it }
    }

    @Synchronized fun packet(rec: Recording, frame: Frame) {
        if (rec !== active) return
        val time = rec.history.add(frame)
        if (rec.hello != null) {
            time?.let(::send)
            send(frame)
        }
    }

    @Synchronized fun join(rec: Recording, hello: Frame) {
        if (rec !== active) return
        rec.hello = hello
        if (camera != null) replay()
    }

    @Synchronized fun publish(rec: Recording, frame: Frame, remember: Boolean = false) {
        if (rec !== active || rec.hello == null) return
        if (remember) rec.current[frame.kind] = frame
        if (camera != null) send(frame)
    }

    @Synchronized fun takeRequest(rec: Recording): PositionRequest? =
        if (active === rec) camera?.requests?.poll() else null

    @Synchronized fun leave(rec: Recording) {
        if (rec !== active) return
        active = null
        camera?.requests?.clear()
        if (camera != null) send(json(Kind.OFFLINE, mapOf("reason" to "left the world")))
    }
}
