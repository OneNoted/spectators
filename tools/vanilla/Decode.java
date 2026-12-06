import io.netty.buffer.*;
import java.nio.file.*;
import java.util.*;
import com.mojang.serialization.Lifecycle;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.network.*;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.*;
import net.minecraft.network.protocol.game.*;
import net.minecraft.network.protocol.configuration.*;
import net.minecraft.resources.*;

// Decode a raw client dump ("<state> <id> <hex>") with the real 26.3 codecs. Registries synced in the
// configuration phase are rebuilt (with placeholder values) from the dump's own registry_data packets.
public class Decode {
  @SuppressWarnings({"unchecked","rawtypes"})
  public static void main(String[] a) throws Exception {
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    BuiltInRegistries.ITEM.listElements().forEach(h -> h.bindComponents(net.minecraft.core.component.DataComponentMap.EMPTY));
    final RegistryAccess BUILTIN = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
    Map<ResourceKey<?>, Registry<?>> synced = new HashMap<>();
    RegistryAccess access = new RegistryAccess() {
      public <E> Optional<Registry<E>> lookup(ResourceKey<? extends Registry<? extends E>> k) {
        Registry r = synced.get(k);
        return r != null ? Optional.of((Registry<E>) r) : BUILTIN.lookup(k);
      }
      public java.util.stream.Stream<RegistryAccess.RegistryEntry<?>> registries() { return java.util.stream.Stream.empty(); }
    };
    ProtocolInfo cfg = ConfigurationProtocols.CLIENTBOUND;
    ProtocolInfo<ClientGamePacketListener> play = GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(access));
    Map<String, Integer> tally = new TreeMap<>();
    Map<String, Integer> shown = new HashMap<>();
    int ok = 0, bad = 0;
    List<String> lines = Files.readAllLines(Path.of(a[0]));
    boolean verbose = a.length > 1;
    for (String line : lines) {
      String[] p = line.split(" ", 3);
      if (p.length < 3 || p[0].equals("login")) continue;
      byte[] bytes = HexFormat.of().parseHex(p[2].trim());
      ProtocolInfo info = p[0].equals("play") ? play : cfg;
      String name = p[0] + ":" + p[1];
      try {
        ByteBuf in = Unpooled.wrappedBuffer(bytes);
        Object pk = info.codec().decode(in);
        name = p[0] + ":" + ((Packet<?>) pk).type().id().getPath();
        int left = in.readableBytes();
        if (pk instanceof ClientboundRegistryDataPacket rd) {
          ResourceKey regKey = rd.registry();
          MappedRegistry<Object> reg = new MappedRegistry<>(regKey, Lifecycle.stable());
          for (var e : rd.entries()) reg.register(ResourceKey.create(regKey, e.id()), new Object(), RegistrationInfo.BUILT_IN);
          synced.put(regKey, reg);
        }
        if (left == 0) { ok++; tally.merge(name + " ok", 1, Integer::sum); }
        else { bad++; tally.merge(name + " LEFTOVER", 1, Integer::sum); if (shown.merge(name, 1, Integer::sum) <= 3) System.out.println("LEFTOVER " + name + " " + left + " bytes: " + pk.toString().substring(0, Math.min(300, pk.toString().length()))); }
        if (verbose && (name.contains(a[1]))) { String s = pk.toString(); System.out.println("SHOW " + name + " " + s.substring(0, Math.min(600, s.length()))); }
      } catch (Throwable t) {
        Throwable r = t; while (r.getCause() != null) r = r.getCause();
        bad++; tally.merge(name + " FAIL", 1, Integer::sum);
        if (shown.merge("F" + name, 1, Integer::sum) <= 3) System.out.println("FAIL " + name + " (" + bytes.length + " bytes): " + r + "  hex=" + p[2].substring(0, Math.min(120, p[2].length())));
      }
    }
    System.out.println("TALLY " + tally);
    System.out.println("RESULT ok=" + ok + " bad=" + bad);
    System.exit(bad == 0 ? 0 : 1);
  }
}
