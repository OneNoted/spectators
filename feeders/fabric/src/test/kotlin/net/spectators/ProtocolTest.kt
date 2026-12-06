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
        listOf(packs, registry, tags, Frame(Kind.PLAY, byteArrayOf(0x32))).forEach(initial::add)
        val next = initial.reconfigured()
        val finish = Frame(Kind.CONFIG, byteArrayOf(3))
        next.add(finish)
        assertEquals(listOf(packs, registry, tags, finish), next.snapshot().flatten())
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
        val first = history.snapshot()
        repeat(200) { history.add(Frame(Kind.PLAY, byteArrayOf(3, it.toByte()))) }
        val replay = history.snapshot().flatten()
        assertEquals(listOf(config, login), first.flatten())
        assertEquals(listOf(config, login), replay.take(2))
        assertEquals(199.toByte(), replay.last().bytes.last())
        assertTrue(replay.size < 202)
        assertEquals(replay.sumOf { it.size }, history.wireBytes)
    }
}
