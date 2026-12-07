package net.spectators

import io.netty.buffer.ByteBuf
import io.netty.buffer.Unpooled
import io.netty.channel.embedded.EmbeddedChannel
import net.minecraft.network.CompressionDecoder
import net.minecraft.network.CompressionEncoder
import net.minecraft.network.Varint21FrameDecoder
import net.minecraft.network.Varint21LengthFieldPrepender
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.util.HexFormat

class ProtocolTest {
    @Test fun poseMatchesFeedWireFormat() {
        val bytes = ByteArrayOutputStream()
        Pose(1.0, -2.0, 0.5, 90f, -45f, true).frame().write(DataOutputStream(bytes))
        assertEquals("00000022043ff0000000000000c0000000000000003fe000000000000042b40000c234000001",
            HexFormat.of().formatHex(bytes.toByteArray()))
    }

    @Test fun copiesOnlyReadableBytesWithoutConsumingOrAliasingThePacket() {
        val input = Unpooled.wrappedBuffer(byteArrayOf(9, 0x32, 1, 2)).skipBytes(1)
        try {
            val copied = packetBytes(input)
            assertEquals(1, input.readerIndex())
            input.setByte(1, 0)
            assertArrayEquals(byteArrayOf(0x32, 1, 2), copied)
        } finally { input.release() }
    }

    @Test fun capturesTheSameBytesAcrossBothVanillaPipelineShapes() {
        // Also exercise a short uncompressed frame on a compression-enabled connection.
        for (threshold in listOf(-1, 1, 256)) {
            val encoder = EmbeddedChannel(Varint21LengthFieldPrepender())
            val decoder = EmbeddedChannel(Varint21FrameDecoder(null))
            if (threshold >= 0) {
                encoder.pipeline().addLast(CompressionEncoder(threshold))
                decoder.pipeline().addLast(CompressionDecoder(threshold, true))
            }
            try {
                for (id in listOf(0x0f, 0x32)) {
                    val raw = byteArrayOf(id.toByte(), 0, -1, 1, 2)
                    encoder.writeOutbound(Unpooled.wrappedBuffer(raw))
                    val wire: ByteBuf = encoder.readOutbound()
                    decoder.writeInbound(wire.readRetainedSlice(1))
                    decoder.writeInbound(wire)
                    val packet: ByteBuf = decoder.readInbound()
                    try {
                        assertArrayEquals(raw, packetBytes(packet))
                        assertEquals(id, packet.readUnsignedByte().toInt())
                    } finally { packet.release() }
                }
            } finally {
                encoder.finishAndReleaseAll()
                decoder.finishAndReleaseAll()
            }
        }
    }

    @Test fun reconfigurationWithoutRegistrySyncRetainsTheLastKnownPacksAndRegistryBytes() {
        val initial = History()
        val packs = Frame(Kind.CONFIG, byteArrayOf(15))
        val registry = Frame(Kind.CONFIG, byteArrayOf(7, 1))
        val tags = Frame(Kind.CONFIG, byteArrayOf(14, 1))
        listOf(packs, registry, tags, Frame(Kind.PLAY, byteArrayOf(0x32))).forEach { initial.add(it) }
        val next = initial.reconfigured()
        val finish = Frame(Kind.CONFIG, byteArrayOf(3))
        next.add(finish)
        assertEquals(listOf(packs, registry, tags, finish), next.packets())
        val replacement = Frame(Kind.CONFIG, byteArrayOf(7, 2))
        val third = next.reconfigured()
        third.add(replacement)
        assertFalse(third.snapshot().flatten().contains(registry))
        assertTrue(third.snapshot().flatten().contains(replacement))
    }

    @Test fun replayKeepsConfigurationAndLoginAcrossRollingEviction() {
        val history = History(800)
        val config = Frame(Kind.CONFIG, byteArrayOf(15))
        val login = Frame(Kind.PLAY, byteArrayOf(0x32))
        history.add(config)
        history.add(login)
        val first = history.packets()
        repeat(200) { history.add(Frame(Kind.PLAY, byteArrayOf(3, it.toByte()))) }
        val replay = history.packets()
        assertEquals(listOf(config, login), first)
        assertEquals(listOf(config, login), replay.take(2))
        assertEquals(199.toByte(), replay.last().bytes.last())
        assertTrue(replay.size < 202)
        assertEquals(history.snapshot().flatten().sumOf { it.size }, history.wireBytes)
    }

    @Test fun historyDatesItsPacketsOncePerSecondAndAtTheHeadOfEveryPage() {
        val history = History()
        val packet = { n: Int -> Frame(Kind.PLAY, byteArrayOf(3, n.toByte())) }
        val first = history.add(Frame(Kind.PLAY, byteArrayOf(0x32)), 5_000)
        assertEquals("00000009" + "0e" + "0000000000001388", HexFormat.of().formatHex(wire(first!!)))
        assertNotNull(history.add(packet(0), 5_000), "play packets start a page of their own after the login")
        assertNull(history.add(packet(1), 5_999), "the same second needs no new TIME")
        assertArrayEquals(time(6_000).bytes, history.add(packet(2), 6_000)!!.bytes)
        // 256 frames fill a page; the next packet opens one, which dates itself
        var dated = 0
        repeat(300) { if (history.add(packet(it), 6_500) != null) dated++ }
        assertEquals(1, dated)
        val kinds = history.snapshot().map { page -> page.first().kind }
        assertTrue(kinds.all { it == Kind.TIME }, "every page starts with its time")
        assertEquals(history.snapshot().flatten().sumOf { it.size }, history.wireBytes)
    }

    private fun History.packets() = snapshot().flatten().filter { it.kind != Kind.TIME }
    private fun wire(frame: Frame) = ByteArrayOutputStream().also { frame.write(DataOutputStream(it)) }.toByteArray()
}
