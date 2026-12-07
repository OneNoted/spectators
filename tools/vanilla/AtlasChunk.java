import io.netty.buffer.Unpooled;
import java.util.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.*;
import net.minecraft.network.protocol.game.*;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.entity.*;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.levelgen.Heightmap;

// Build sections with vanilla's palette machinery, then encode the whole packet body.
public class AtlasChunk {
  public static void main(String[] args) throws Exception {
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    var plains = VanillaRegistries.createWorldLookup().lookupOrThrow(Registries.BIOME).getOrThrow(Biomes.PLAINS);
    var ids = new IdMapper<Holder<Biome>>();
    ids.add(plains);
    var biomes = new PalettedContainer<Holder<Biome>>(plains, Strategy.createForBiomes(ids));
    var strategy = Strategy.createForBlockStates(Block.BLOCK_STATE_REGISTRY);
    var bottom = new LevelChunkSection(new PalettedContainer<>(Blocks.STONE.defaultBlockState(), strategy), biomes);
    var top = new LevelChunkSection(new PalettedContainer<>(Blocks.AIR.defaultBlockState(), strategy), biomes);
    top.setBlockState(2, 1, 5, Blocks.SPAWNER.defaultBlockState());
    top.setBlockState(2, 2, 5, Blocks.WATER.defaultBlockState());
    var sectionBytes = new FriendlyByteBuf(Unpooled.buffer());
    bottom.write(sectionBytes);
    top.write(sectionBytes);
    byte[] sections = new byte[sectionBytes.readableBytes()];
    sectionBytes.readBytes(sections);

    var entity = new CompoundTag();
    entity.putString("id", "minecraft:blaze");
    var data = new CompoundTag();
    data.put("entity", entity);
    var spawner = new CompoundTag();
    spawner.put("SpawnData", data);
    var be = Class.forName(ClientboundLevelChunkPacketData.class.getName() + "$BlockEntityInfo")
      .getDeclaredConstructor(byte.class, short.class, BlockEntityType.class, Optional.class);
    be.setAccessible(true);
    var body = ClientboundLevelChunkPacketData.class.getDeclaredConstructor(Map.class, byte[].class, List.class);
    body.setAccessible(true);
    var heights = new net.minecraft.util.SimpleBitStorage(6, 256);
    for (int i = 0; i < 256; i++) heights.set(i, i == 5 * 16 + 2 ? 19 : 16);
    var chunk = body.newInstance(Map.of(Heightmap.Types.WORLD_SURFACE, heights.getRaw()), sections,
      List.of(be.newInstance((byte)0x25, (short)-47, BlockEntityTypes.MOB_SPAWNER, Optional.of(spawner))));
    var mask = new BitSet();
    var light = new ClientboundLightUpdatePacketData(mask, mask, mask, mask, List.of(), List.of());
    var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY));
    ClientboundLevelChunkWithLightPacket.STREAM_CODEC.encode(buf, new ClientboundLevelChunkWithLightPacket(-3, 5, chunk, light));
    byte[] bytes = new byte[buf.readableBytes()];
    buf.readBytes(bytes);
    System.out.println("CHUNK " + HexFormat.of().formatHex(bytes));

    // The same chunk, lit. Light comes in layers from one below the world to one above it: four
    // here. Sky light: the bottom section all dark, the top one as data, nothing for the rest.
    var sky = new DataLayer();
    sky.set(2, 3, 5, 15);
    sky.set(2, 0, 5, 6);
    var glow = new DataLayer();
    glow.set(2, 3, 5, 9);
    glow.set(3, 0, 4, 14);
    var lit = new ClientboundLightUpdatePacketData(BitSet.valueOf(new long[]{0b0100}), BitSet.valueOf(new long[]{0b0100}),
      BitSet.valueOf(new long[]{0b0010}), mask, List.of(sky.getData()), List.of(glow.getData()));
    buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY));
    ClientboundLevelChunkWithLightPacket.STREAM_CODEC.encode(buf, new ClientboundLevelChunkWithLightPacket(-3, 5, chunk, lit));
    bytes = new byte[buf.readableBytes()];
    buf.readBytes(bytes);
    System.out.println("LIT " + HexFormat.of().formatHex(bytes));
    // And a light update for it: block light for both sections, the top one's replaced.
    var low = new DataLayer();
    low.set(0, 15, 0, 11);
    var later = new DataLayer();
    later.set(2, 3, 5, 2);
    var update = new ClientboundLightUpdatePacketData(mask, BitSet.valueOf(new long[]{0b0110}), mask, mask, List.of(), List.of(low.getData(), later.getData()));
    var plain = Unpooled.buffer();
    ClientboundLightUpdatePacket.STREAM_CODEC.encode(plain, new ClientboundLightUpdatePacket(-3, 5, update));
    bytes = new byte[plain.readableBytes()];
    plain.readBytes(bytes);
    System.out.println("LIGHT " + HexFormat.of().formatHex(bytes));
    for (int i = 0; i <= 256; i++) top.getStates().set(i & 15, i >> 8, (i >> 4) & 15, Block.stateById(i));
    System.out.printf("DIRECT %d states, %d bits%n", Block.BLOCK_STATE_REGISTRY.size(), top.getStates().bitsPerEntry());
    System.exit(0);
  }
}
