import java.util.*;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.levelgen.structure.placement.*;

public class Placement {
  public static void main(String[] args) {
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    var sets = List.of(
      new RandomSpreadStructurePlacement(34, 8, RandomSpreadType.LINEAR, 10387312),
      new RandomSpreadStructurePlacement(32, 5, RandomSpreadType.TRIANGULAR, 10387313),
      new RandomSpreadStructurePlacement(24, 8, RandomSpreadType.LINEAR, 20083232));
    for (long seed : new long[]{0, -9876543210L, Long.MAX_VALUE}) {
      System.out.println("SEED " + seed + " " + BiomeManager.obfuscateSeed(seed));
      for (var set : sets) for (int[] cell : new int[][]{{0, 0}, {-103, 58}}) {
        var p = set.getPotentialStructureChunk(seed, cell[0] * set.spacing(), cell[1] * set.spacing());
        System.out.printf("CELL %d %d %d %d %d %d%n", seed, set.spacing(), cell[0], cell[1], p.x(), p.z());
      }
    }
    System.exit(0);
  }
}
