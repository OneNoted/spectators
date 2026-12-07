import io.netty.buffer.*;
import java.util.*;
import java.util.function.*;
import com.mojang.authlib.GameProfile;
import com.mojang.brigadier.builder.LiteralArgumentBuilder;
import com.mojang.brigadier.tree.*;
import com.mojang.serialization.Lifecycle;
import net.minecraft.ChatFormatting;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.network.*;
import net.minecraft.network.chat.*;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.*;
import net.minecraft.network.protocol.game.*;
import net.minecraft.network.protocol.common.*;
import net.minecraft.network.protocol.login.*;
import net.minecraft.network.protocol.configuration.*;
import net.minecraft.network.syncher.*;
import net.minecraft.resources.*;
import net.minecraft.server.level.ServerBossEvent;
import net.minecraft.sounds.*;
import net.minecraft.world.BossEvent;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.player.*;
import net.minecraft.world.item.*;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.dimension.DimensionType;
import net.minecraft.world.phys.Vec3;
import org.joml.*;

// Prints "name hex" lines: golden packet bytes (packet id + payload) from the real 26.3 encoders.
public class Golden {
  static ProtocolInfo<ClientGamePacketListener> play;
  static final List<String> out = new ArrayList<>();
  @SuppressWarnings({"unchecked","rawtypes"})
  static void emit(String name, Supplier<Object> s, ProtocolInfo info) {
    try {
      ByteBuf b = Unpooled.buffer();
      ((StreamCodec) info.codec()).encode(b, s.get());
      byte[] a = new byte[b.readableBytes()]; b.readBytes(a);
      System.out.println("GOLD " + name + " " + HexFormat.of().formatHex(a));
    } catch (Throwable t) { System.out.println("GOLDERR " + name + " " + t); }
  }
  static void raw(String name, Consumer<ByteBuf> w) {
    ByteBuf b = Unpooled.buffer(); w.accept(b);
    byte[] a = new byte[b.readableBytes()]; b.readBytes(a);
    System.out.println("GOLD " + name + " " + HexFormat.of().formatHex(a));
  }
  @SuppressWarnings("unchecked")
  static <T> EntityDataAccessor<T> acc(Class<?> c, String f) throws Exception {
    var fl = c.getDeclaredField(f); fl.setAccessible(true); return (EntityDataAccessor<T>) fl.get(null);
  }
  @SuppressWarnings({"unchecked","rawtypes"})
  public static void main(String[] a) throws Exception {
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    var f = sun.misc.Unsafe.class.getDeclaredField("theUnsafe"); f.setAccessible(true);
    var U = (sun.misc.Unsafe) f.get(null);
    MappedRegistry<DimensionType> reg = new MappedRegistry<>(Registries.DIMENSION_TYPE, Lifecycle.stable());
    reg.register(ResourceKey.create(Registries.DIMENSION_TYPE, Identifier.withDefaultNamespace("overworld")), (DimensionType) U.allocateInstance(DimensionType.class), RegistrationInfo.BUILT_IN);
    reg.freeze();
    BuiltInRegistries.ITEM.listElements().forEach(h -> h.bindComponents(net.minecraft.core.component.DataComponentMap.EMPTY));
    final RegistryAccess BUILTIN = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
    RegistryAccess access = new RegistryAccess() {
      public <E> Optional<Registry<E>> lookup(ResourceKey<? extends Registry<? extends E>> k) { return k.equals(Registries.DIMENSION_TYPE) ? Optional.of((Registry<E>) (Registry) reg) : BUILTIN.lookup(k); }
      public java.util.stream.Stream<RegistryAccess.RegistryEntry<?>> registries() { return java.util.stream.Stream.empty(); }
    };
    play = GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(access));
    ProtocolInfo lp = LoginProtocols.CLIENTBOUND;
    ProtocolInfo cp = ConfigurationProtocols.CLIENTBOUND;
    UUID u = UUID.fromString("ac8d728b-5531-4063-baa5-5a2c16249f08");
    var pmr = new PositionMoveRotation(new Vec3(1.5, 64.25, -3.75), Vec3.ZERO, 90f, 15f);

    emit("game_event_mode3", () -> new ClientboundGameEventPacket(ClientboundGameEventPacket.CHANGE_GAME_MODE, 3f), play);
    emit("game_event_chunks", () -> new ClientboundGameEventPacket(ClientboundGameEventPacket.LEVEL_CHUNKS_LOAD_START, 0f), play);
    emit("abilities", () -> { var ab = new Abilities(); ab.invulnerable = true; ab.flying = true; ab.mayfly = true; ab.setFlyingSpeed(0.05f); ab.setWalkingSpeed(0.1f); return new ClientboundPlayerAbilitiesPacket(ab); }, play);
    emit("player_position", () -> new ClientboundPlayerPositionPacket(7, pmr, Set.of()), play);
    emit("teleport_entity", () -> new ClientboundTeleportEntityPacket(1234, pmr, Set.of(), true), play);
    emit("add_entity_player", () -> new ClientboundAddEntityPacket(1234, u, 1.5, 64.25, -3.75, 15f, 90f, EntityTypes.PLAYER, 0, Vec3.ZERO, 90.0), play);
    emit("add_entity_text_display", () -> new ClientboundAddEntityPacket(2000000001, u, 0.5, 101.0, 0.5, 0f, 0f, EntityTypes.TEXT_DISPLAY, 0, Vec3.ZERO, 0.0), play);
    emit("add_entity_item_display", () -> new ClientboundAddEntityPacket(2000000002, u, 0.5, 101.0, 0.5, 0f, 0f, EntityTypes.ITEM_DISPLAY, 0, Vec3.ZERO, 0.0), play);
    emit("add_entity_block_display", () -> new ClientboundAddEntityPacket(2000000003, u, 0.5, 101.0, 0.5, 0f, 0f, EntityTypes.BLOCK_DISPLAY, 0, Vec3.ZERO, 0.0), play);
    Component rich = Component.literal("Hi ").withStyle(ChatFormatting.GOLD)
      .append(Component.literal("[Follow]").withStyle(s -> s.withColor(TextColor.fromRgb(0x55FF55)).withBold(true)
        .withClickEvent(new ClickEvent.RunCommand("/follow")).withHoverEvent(new HoverEvent.ShowText(Component.literal("tip")))));
    emit("system_chat_plain", () -> new ClientboundSystemChatPacket(Component.literal("hello"), false), play);
    emit("system_chat_rich", () -> new ClientboundSystemChatPacket(rich, false), play);
    emit("system_chat_actionbar", () -> new ClientboundSystemChatPacket(Component.literal("bar"), true), play);
    emit("title_text", () -> new ClientboundSetTitleTextPacket(Component.literal("T")), play);
    emit("subtitle_text", () -> new ClientboundSetSubtitleTextPacket(Component.literal("S")), play);
    emit("titles_animation", () -> new ClientboundSetTitlesAnimationPacket(10, 70, 20), play);
    emit("action_bar", () -> new ClientboundSetActionBarTextPacket(Component.literal("A")), play);
    emit("tab_list", () -> new ClientboundTabListPacket(Component.literal("H"), Component.literal("F")), play);
    var boss = new ServerBossEvent(u, Component.literal("Boss"), BossEvent.BossBarColor.YELLOW, BossEvent.BossBarOverlay.PROGRESS);
    boss.setProgress(0.5f);
    emit("boss_add", () -> ClientboundBossEventPacket.createAddPacket(boss), play);
    emit("boss_progress", () -> ClientboundBossEventPacket.createUpdateProgressPacket(boss), play);
    emit("boss_name", () -> ClientboundBossEventPacket.createUpdateNamePacket(boss), play);
    emit("boss_style", () -> ClientboundBossEventPacket.createUpdateStylePacket(boss), play);
    emit("boss_remove", () -> ClientboundBossEventPacket.createRemovePacket(u), play);
    emit("remove_entities", () -> new ClientboundRemoveEntitiesPacket(1, 300), play);
    emit("keep_alive", () -> new ClientboundKeepAlivePacket(123456789L), play);
    emit("chunk_cache_center", () -> new ClientboundSetChunkCacheCenterPacket(-3, 5), play);
    emit("disconnect_play", () -> new ClientboundDisconnectPacket(Component.literal("bye")), play);
    emit("set_time_empty", () -> new ClientboundSetTimePacket(1000L, Map.of()), play);
    emit("start_configuration", () -> ClientboundStartConfigurationPacket.INSTANCE, play);
    emit("block_update", () -> new ClientboundBlockUpdatePacket(new BlockPos(-30, -40, 100), Blocks.NETHER_PORTAL.defaultBlockState()), play);
    emit("block_destruction", () -> new ClientboundBlockDestructionPacket(1234, new BlockPos(-30, -40, 100), 5), play);
    emit("sound_levelup", () -> new ClientboundSoundPacket(BuiltInRegistries.SOUND_EVENT.wrapAsHolder(SoundEvents.PLAYER_LEVELUP), SoundSource.MASTER, 1.5, 64.25, -3.75, 1f, 1f, 0L), play);
    emit("sound_chime", () -> new ClientboundSoundPacket(SoundEvents.NOTE_BLOCK_CHIME, SoundSource.MASTER, 1.5, 64.25, -3.75, 1f, 1f, 0L), play);
    emit("commands", () -> {
      RootCommandNode<Object> root = new RootCommandNode<>();
      for (String n : new String[]{"follow", "free"}) root.addChild(LiteralArgumentBuilder.literal(n).executes(c -> 1).build());
      return new ClientboundCommandsPacket(root, new ClientboundCommandsPacket.NodeInspector<Object>() {
        public Identifier suggestionId(ArgumentCommandNode<Object, ?> n) { return null; }
        public boolean isExecutable(CommandNode<Object> n) { return n.getCommand() != null; }
        public boolean isRestricted(CommandNode<Object> n) { return false; }
      });
    }, play);
    Class<?> D = Display.class, TD = Display.TextDisplay.class, ID = Display.ItemDisplay.class, BD = Display.BlockDisplay.class;
    emit("entity_data_text", () -> { try { return new ClientboundSetEntityDataPacket(2000000001, List.of(
      SynchedEntityData.DataValue.create(acc(TD, "DATA_TEXT_ID"), Component.literal("Hi")),
      SynchedEntityData.DataValue.create(acc(TD, "DATA_BACKGROUND_COLOR_ID"), 0x40000000),
      SynchedEntityData.DataValue.create(acc(TD, "DATA_LINE_WIDTH_ID"), 400),
      SynchedEntityData.DataValue.create(acc(TD, "DATA_STYLE_FLAGS_ID"), (byte) 1),
      SynchedEntityData.DataValue.create(acc(D, "DATA_BILLBOARD_RENDER_CONSTRAINTS_ID"), (byte) 3),
      SynchedEntityData.DataValue.create(acc(D, "DATA_SCALE_ID"), (Vector3fc) new Vector3f(2f, 2f, 2f)),
      SynchedEntityData.DataValue.create(acc(D, "DATA_TRANSLATION_ID"), (Vector3fc) new Vector3f(0f, 0.5f, 0f)),
      SynchedEntityData.DataValue.create(acc(D, "DATA_BRIGHTNESS_OVERRIDE_ID"), (15 << 4) | (15 << 20)),
      SynchedEntityData.DataValue.create(acc(D, "DATA_VIEW_RANGE_ID"), 4f))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    emit("entity_data_item", () -> { try { return new ClientboundSetEntityDataPacket(2000000002, List.of(
      SynchedEntityData.DataValue.create(acc(ID, "DATA_ITEM_STACK_ID"), new ItemStack(Items.DIAMOND_PICKAXE)),
      SynchedEntityData.DataValue.create(acc(ID, "DATA_ITEM_DISPLAY_ID"), (byte) 8),
      SynchedEntityData.DataValue.create(acc(D, "DATA_LEFT_ROTATION_ID"), (Quaternionfc) new Quaternionf(0f, 0.7071f, 0f, 0.7071f)),
      SynchedEntityData.DataValue.create(acc(D, "DATA_TRANSFORMATION_INTERPOLATION_START_DELTA_TICKS_ID"), 0),
      SynchedEntityData.DataValue.create(acc(D, "DATA_TRANSFORMATION_INTERPOLATION_DURATION_ID"), 20),
      SynchedEntityData.DataValue.create(acc(D, "DATA_GLOW_COLOR_OVERRIDE_ID"), 0x55FFFF),
      SynchedEntityData.DataValue.create(acc(Entity.class, "DATA_SHARED_FLAGS_ID"), (byte) 0x40))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    emit("entity_data_block", () -> { try { return new ClientboundSetEntityDataPacket(2000000003, List.of(
      SynchedEntityData.DataValue.create(acc(BD, "DATA_BLOCK_STATE_ID"), Blocks.AMETHYST_BLOCK.defaultBlockState()))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    // the lobby's map wall: a filled map in a glow item frame, and the map's own data
    Class<?> IF = net.minecraft.world.entity.decoration.ItemFrame.class, HE = net.minecraft.world.entity.decoration.HangingEntity.class;
    var MAP7 = new net.minecraft.world.level.saveddata.maps.MapId(7);
    emit("add_entity_glow_item_frame", () -> new ClientboundAddEntityPacket(2000000004, u, 0.5, 101.0, 0.5, 0f, 0f, EntityTypes.GLOW_ITEM_FRAME, Direction.SOUTH.get3DDataValue(), Vec3.ZERO, 0.0), play);
    emit("entity_data_frame", () -> { try {
      var map = new ItemStack(Items.FILLED_MAP); map.set(net.minecraft.core.component.DataComponents.MAP_ID, MAP7);
      return new ClientboundSetEntityDataPacket(2000000004, List.of(
        SynchedEntityData.DataValue.create(acc(HE, "DATA_DIRECTION"), Direction.SOUTH),
        SynchedEntityData.DataValue.create(acc(IF, "DATA_ITEM"), map))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    emit("map_item_data", () -> new ClientboundMapItemDataPacket(MAP7, (byte) 0, true,
      Optional.of(List.of(new net.minecraft.world.level.saveddata.maps.MapDecoration(net.minecraft.world.level.saveddata.maps.MapDecorationTypes.PLAYER, (byte) -10, (byte) 20, (byte) 3, Optional.empty()))),
      Optional.of(new net.minecraft.world.level.saveddata.maps.MapItemSavedData.MapPatch(2, 1, 4, 3, new byte[]{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12}))), play);
    emit("map_item_data_marker_only", () -> new ClientboundMapItemDataPacket(MAP7, (byte) 0, true, Optional.of(List.of()), Optional.empty()), play);
    System.out.println("ACC HangingEntity.DATA_DIRECTION = " + acc(HE, "DATA_DIRECTION").id() + " ItemFrame.DATA_ITEM = " + acc(IF, "DATA_ITEM").id());
    System.out.println("ID entity glow_item_frame=" + BuiltInRegistries.ENTITY_TYPE.getId(EntityTypes.GLOW_ITEM_FRAME) + " item filled_map=" + BuiltInRegistries.ITEM.getId(Items.FILLED_MAP)
      + " serializer direction=" + EntityDataSerializers.getSerializedId(EntityDataSerializers.DIRECTION)
      + " component map_id=" + BuiltInRegistries.DATA_COMPONENT_TYPE.getId(net.minecraft.core.component.DataComponents.MAP_ID)
      + " south=" + Direction.SOUTH.get3DDataValue() + " north=" + Direction.NORTH.get3DDataValue() + " west=" + Direction.WEST.get3DDataValue() + " east=" + Direction.EAST.get3DDataValue());

    // ids of the accessors, for reference
    for (String[] p : new String[][]{{"Entity","DATA_SHARED_FLAGS_ID"},{"Display","DATA_TRANSFORMATION_INTERPOLATION_START_DELTA_TICKS_ID"},{"Display","DATA_SCALE_ID"},{"Display","DATA_LEFT_ROTATION_ID"},{"Display","DATA_BILLBOARD_RENDER_CONSTRAINTS_ID"},{"Display","DATA_BRIGHTNESS_OVERRIDE_ID"},{"Display","DATA_GLOW_COLOR_OVERRIDE_ID"},{"TextDisplay","DATA_TEXT_ID"},{"ItemDisplay","DATA_ITEM_STACK_ID"},{"BlockDisplay","DATA_BLOCK_STATE_ID"}}) {
      Class<?> c = switch (p[0]) { case "Entity" -> Entity.class; case "Display" -> D; case "TextDisplay" -> TD; case "ItemDisplay" -> ID; default -> BD; };
      System.out.println("ACC " + p[0] + "." + p[1] + " = " + acc(c, p[1]).id());
    }
    System.out.println("ID item diamond_pickaxe=" + BuiltInRegistries.ITEM.getId(Items.DIAMOND_PICKAXE) + " amethyst_state=" + net.minecraft.world.level.block.Block.BLOCK_STATE_REGISTRY.getId(Blocks.AMETHYST_BLOCK.defaultBlockState()));

    try {
      var icon = new net.minecraft.world.waypoints.Waypoint.Icon();
      var cf = net.minecraft.world.waypoints.Waypoint.Icon.class.getDeclaredField("color"); cf.setAccessible(true); cf.set(icon, Optional.of(0x55FFFF));
      emit("waypoint_track", () -> ClientboundTrackedWaypointPacket.addWaypointPosition(u, icon, new Vec3i(-69, 66, -71)), play);
      emit("waypoint_update", () -> ClientboundTrackedWaypointPacket.updateWaypointPosition(u, icon, new Vec3i(-69, 66, -71)), play);
      emit("waypoint_remove", () -> ClientboundTrackedWaypointPacket.removeWaypoint(u), play);
    } catch (Exception e) { System.out.println("GOLDERR waypoint " + e); }

    emit("open_screen", () -> new ClientboundOpenScreenPacket(1, net.minecraft.world.inventory.MenuType.GENERIC_9x5, Component.literal("Inv")), play);
    emit("container_content", () -> new net.minecraft.network.protocol.game.ClientboundContainerSetContentPacket(1, 5, net.minecraft.core.NonNullList.of(ItemStack.EMPTY, ItemStack.EMPTY, new ItemStack(Items.DIAMOND_PICKAXE)), ItemStack.EMPTY), play);
    System.out.println("ID menu generic_9x5=" + BuiltInRegistries.MENU.getId(net.minecraft.world.inventory.MenuType.GENERIC_9x5));

    try {
      var sb = new net.minecraft.world.scores.Scoreboard();
      var obj = new net.minecraft.world.scores.Objective(sb, "sc", net.minecraft.world.scores.criteria.ObjectiveCriteria.DUMMY, Component.literal("T"), net.minecraft.world.scores.criteria.ObjectiveCriteria.RenderType.INTEGER, false, net.minecraft.network.chat.numbers.BlankFormat.INSTANCE);
      emit("objective_add", () -> new ClientboundSetObjectivePacket(obj, 0), play);
      emit("objective_change", () -> new ClientboundSetObjectivePacket(obj, 2), play);
      emit("objective_remove", () -> new ClientboundSetObjectivePacket(obj, 1), play);
      emit("display_sidebar", () -> new ClientboundSetDisplayObjectivePacket(net.minecraft.world.scores.DisplaySlot.SIDEBAR, obj), play);
      emit("display_sidebar_clear", () -> new ClientboundSetDisplayObjectivePacket(net.minecraft.world.scores.DisplaySlot.SIDEBAR, null), play);
      emit("score_fixed", () -> new ClientboundSetScorePacket("a", "sc", 6, Optional.of(Component.literal("hp")), Optional.of(new net.minecraft.network.chat.numbers.FixedFormat(Component.literal("20")))), play);
    } catch (Exception e) { System.out.println("GOLDERR scoreboard " + e); }

    emit("hello_encrypt", () -> new net.minecraft.network.protocol.login.ClientboundHelloPacket("", new byte[]{1,2,3}, new byte[]{9,8,7,6}, true), lp);
    emit("icon_atlas", () -> new ClientboundSystemChatPacket(Component.object(new net.minecraft.network.chat.contents.objects.AtlasSprite(Identifier.withDefaultNamespace("gui"), Identifier.withDefaultNamespace("hud/heart/full"))), false), play);
    emit("icon_items", () -> new ClientboundSystemChatPacket(Component.object(new net.minecraft.network.chat.contents.objects.AtlasSprite(Identifier.withDefaultNamespace("items"), Identifier.withDefaultNamespace("item/ender_eye"))), false), play);
    emit("icon_player", () -> new ClientboundSystemChatPacket(Component.object(new net.minecraft.network.chat.contents.objects.PlayerSprite(net.minecraft.world.item.component.ResolvableProfile.createUnresolved(u), true)), false), play);
    emit("commands_arg", () -> {
      RootCommandNode<Object> root = new RootCommandNode<>();
      root.addChild(LiteralArgumentBuilder.literal("approve").then(com.mojang.brigadier.builder.RequiredArgumentBuilder.argument("player", com.mojang.brigadier.arguments.StringArgumentType.word()).executes(c -> 1)).build());
      return new ClientboundCommandsPacket(root, new ClientboundCommandsPacket.NodeInspector<Object>() {
        public Identifier suggestionId(ArgumentCommandNode<Object, ?> n) { return Identifier.withDefaultNamespace("ask_server"); }
        public boolean isExecutable(CommandNode<Object> n) { return n.getCommand() != null; }
        public boolean isRestricted(CommandNode<Object> n) { return false; }
      });
    }, play);
    emit("suggestions", () -> new ClientboundCommandSuggestionsPacket(7, 9, 3, List.of(new ClientboundCommandSuggestionsPacket.Entry("Steve", Optional.empty()))), play);
    emit("set_health", () -> new ClientboundSetHealthPacket(20f, 20, 5f), play);
    emit("hurt_animation", () -> new ClientboundHurtAnimationPacket(1234, 90f), play);
    emit("player_info_remove", () -> new ClientboundPlayerInfoRemovePacket(List.of(u)), play);

    emit("crouch", () -> { try { return new ClientboundSetEntityDataPacket(1234, List.of(
      SynchedEntityData.DataValue.create(acc(Entity.class, "DATA_SHARED_FLAGS_ID"), (byte) 0x02),
      SynchedEntityData.DataValue.create(acc(Entity.class, "DATA_POSE"), Pose.CROUCHING))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    emit("stand", () -> { try { return new ClientboundSetEntityDataPacket(1234, List.of(
      SynchedEntityData.DataValue.create(acc(Entity.class, "DATA_SHARED_FLAGS_ID"), (byte) 0),
      SynchedEntityData.DataValue.create(acc(Entity.class, "DATA_POSE"), Pose.STANDING))); } catch (Exception e) { throw new RuntimeException(e); } }, play);
    // login + configuration
    emit("login_compression", () -> new ClientboundLoginCompressionPacket(256), lp);
    emit("login_finished", () -> new ClientboundLoginFinishedPacket(new GameProfile(u, "SpecTest"), UUID.fromString("11111111-2222-3333-4444-555555555555")), lp);
    emit("login_disconnect", () -> new ClientboundLoginDisconnectPacket(Component.literal("nope")), lp);
    emit("config_finish", () -> ClientboundFinishConfigurationPacket.INSTANCE, cp);
    emit("config_disconnect", () -> new ClientboundDisconnectPacket(Component.literal("nope")), cp);
    emit("config_keep_alive", () -> new ClientboundKeepAlivePacket(5L), cp);
    raw("input_shift", b -> Input.STREAM_CODEC.encode(new FriendlyByteBuf(b), new Input(false, false, false, false, false, true, false)));
    raw("input_jump", b -> Input.STREAM_CODEC.encode(new FriendlyByteBuf(b), new Input(false, false, false, false, true, false, false)));
    System.exit(0);
  }
}
