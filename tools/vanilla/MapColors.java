import java.util.*;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

/** Prints crates/atlas/data/map-colors-26.3.txt: the colour a map item draws each block state in. */
public class MapColors {
  public static void main(String[] args) {
    var out = System.out; // the game wraps stdout in its logger
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    var rows = new LinkedHashMap<String, StringBuilder>();
    for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
      var name = BuiltInRegistries.BLOCK.getKey(s.getBlock()).getPath();
      int id = s.getMapColor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO).id;
      if (id < 0 || id > 63) throw new IllegalStateException(name + " has map colour " + id);
      rows.computeIfAbsent(name, n -> new StringBuilder()).append((char) ('0' + id));
    }
    out.println("# The base colour a map item draws each block state in, from the game itself");
    out.println("# (tools/vanilla/MapColors.java). A colour is its id in the game's map colour table, 0 to 63,");
    out.println("# written as the character '0' + id: '0' is none (the map shows what is underneath), '1' grass,");
    out.println("# '<' water, and so on. The client owns the table; these ids are all a map packet carries.");
    out.println("# One character for a block whose states all agree, else one per state in state order.");
    out.println("# Blocks left out are '0' throughout.");
    for (var row : rows.entrySet()) {
      var ids = row.getValue().toString();
      boolean same = ids.chars().distinct().count() == 1;
      if (same && ids.charAt(0) == '0') continue;
      out.println(row.getKey() + " " + (same ? ids.substring(0, 1) : ids));
    }
    System.exit(0);
  }
}
