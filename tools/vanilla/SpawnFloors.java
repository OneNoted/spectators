import java.util.*;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.entity.EntityTypes;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.NaturalSpawner;
import net.minecraft.world.level.block.BaseRailBlock;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

/** Prints crates/atlas/data/spawn-26.3.txt: where the game lets a monster spawn, per block state. */
public class SpawnFloors {
  static char classOf(BlockState s) {
    var level = EmptyBlockGetter.INSTANCE;
    var pos = BlockPos.ZERO;
    // what the spawner asks of the block under a monster's feet
    if (s.isValidSpawn(level, pos, EntityTypes.ZOMBIE)) return 'f';
    // and of the block it would stand in. Tags aren't loaded here, so the one that matters
    // (prevent_mob_spawning_inside: rails) is checked by class; a monster's box must fit as well.
    boolean inside = NaturalSpawner.isValidEmptySpawnBlock(level, pos, s, s.getFluidState(), EntityTypes.ZOMBIE)
        && !(s.getBlock() instanceof BaseRailBlock)
        && s.getCollisionShape(level, pos).isEmpty();
    return inside ? 'o' : '.';
  }

  public static void main(String[] args) {
    var out = System.out; // the game wraps stdout in its logger
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    var rows = new LinkedHashMap<String, StringBuilder>();
    for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
      var name = BuiltInRegistries.BLOCK.getKey(s.getBlock()).getPath();
      rows.computeIfAbsent(name, n -> new StringBuilder()).append(classOf(s));
    }
    out.println("# Where a monster can spawn, from the game itself (tools/vanilla/SpawnFloors.java), per block state:");
    out.println("#   f  it can stand on this: the block under its feet");
    out.println("#   o  it can spawn inside this (air, plants, a dusting of snow)");
    out.println("#   .  neither");
    out.println("# One letter for a block whose states all agree, else one per state in state order.");
    out.println("# Blocks left out are 'f' throughout: most of the world is.");
    for (var row : rows.entrySet()) {
      var classes = row.getValue().toString();
      boolean same = classes.chars().distinct().count() == 1;
      if (same && classes.charAt(0) == 'f') continue;
      out.println(row.getKey() + " " + (same ? classes.substring(0, 1) : classes));
    }
    System.exit(0);
  }
}
