//! Builders for every packet the cam writes itself. Each layout is pinned byte-for-byte to the real
//! 26.3 encoders by the golden tests at the bottom (bytes produced by the server jar's own codecs).

use super::codec::{block_pos, packet, Packet, Pkt, WireWrite};
use super::crypto::Property;
use super::ids::{self, config, data, game_event, login, play};
use super::text::Text;
use bytes::{BufMut, Bytes, BytesMut};

fn done(b: BytesMut) -> Pkt {
    Packet::new(b.freeze())
}

/// Fixed layouts list their writers in wire order. Conditional layouts use ordinary Rust.
macro_rules! fixed_packet {
    ($name:ident($($arg:ident: $ty:ty),*) = $id:path; $($write:ident($value:expr)),+) => {
        pub fn $name($($arg: $ty),*) -> Pkt {
            let mut body = packet($id);
            $(body.$write($value);)+
            done(body)
        }
    };
}

/// A packet with just a text body.
fn text_packet(id: i32, t: &Text) -> Pkt {
    let mut b = packet(id);
    t.write(&mut b);
    done(b)
}

// ------------------------------------------------------------------ login & status

pub fn status_response(json: &str) -> Bytes {
    let mut b = packet(0);
    b.put_string(json);
    b.freeze()
}
pub fn pong(v: i64) -> Bytes {
    let mut b = packet(1);
    b.put_i64(v);
    b.freeze()
}
pub fn login_disconnect(t: &Text) -> Bytes {
    let mut b = packet(login::DISCONNECT);
    b.put_string(&t.to_json().to_string());
    b.freeze()
}
pub fn encryption_request(public_key: &[u8], challenge: &[u8]) -> Bytes {
    let mut b = packet(login::HELLO);
    b.put_string("");
    b.put_byte_array(public_key);
    b.put_byte_array(challenge);
    b.put_bool(true);
    b.freeze()
}
pub fn login_compression(threshold: i32) -> Bytes {
    let mut b = packet(login::COMPRESSION);
    b.put_varint(threshold);
    b.freeze()
}
pub fn login_finished(uuid: u128, name: &str, properties: &[Property], session: u128) -> Bytes {
    let mut b = packet(login::FINISHED);
    b.put_uuid(uuid);
    b.put_string(name);
    put_properties(&mut b, properties);
    b.put_uuid(session);
    b.freeze()
}
fn put_properties(b: &mut BytesMut, props: &[Property]) {
    b.put_varint(props.len() as i32);
    for p in props {
        b.put_string(&p.name);
        b.put_string(&p.value);
        b.put_bool(p.signature.is_some());
        if let Some(s) = &p.signature {
            b.put_string(s);
        }
    }
}

// ------------------------------------------------------------------ configuration

pub fn finish_configuration() -> Pkt {
    done(packet(config::FINISH_CONFIGURATION))
}
pub fn disconnect_config(t: &Text) -> Pkt {
    text_packet(config::DISCONNECT, t)
}

// ------------------------------------------------------------------ connection & world

fixed_packet!(keep_alive(id: i64) = play::KEEP_ALIVE; put_i64(id));
pub fn disconnect(t: &Text) -> Pkt {
    text_packet(play::DISCONNECT, t)
}
pub fn start_configuration() -> Pkt {
    done(packet(play::START_CONFIGURATION))
}

/// The login packet for worlds the cam makes up itself (the waiting room).
pub fn login(entity_id: i32, dimension_type: i32, level: &str, view_distance: i32, game_mode: u8) -> Pkt {
    let mut b = packet(play::LOGIN);
    b.put_i32(entity_id);
    b.put_bool(false); // hardcore
    b.put_varint(1);
    b.put_string(level);
    b.put_varint(20); // max players
    b.put_varint(view_distance);
    b.put_varint(view_distance);
    b.put_bool(false); // reduced debug info
    b.put_bool(false); // death screen
    b.put_bool(false); // limited crafting
                       // CommonPlayerSpawnInfo
    b.put_varint(dimension_type);
    b.put_string(level);
    b.put_i64(0); // hashed seed
    b.put_u8(game_mode);
    b.put_bool(false); // previous game mode: Optional, absent
    b.put_bool(false); // debug world
    b.put_bool(false); // flat world
    b.put_bool(false); // last death location: absent
    b.put_varint(0); // portal cooldown
    b.put_varint(63); // sea level
    b.put_bool(false); // online mode
    b.put_bool(false); // enforces secure chat
    done(b)
}
fixed_packet!(game_event(event: u8, value: f32) = play::GAME_EVENT; put_u8(event), put_f32(value));
pub fn game_mode(mode: u8) -> Pkt {
    game_event(game_event::CHANGE_GAME_MODE, mode as f32)
}
pub fn chunks_load_start() -> Pkt {
    game_event(game_event::LEVEL_CHUNKS_LOAD_START, 0.0)
}
// Abilities: spectators fly and can't be hurt; adventurers just walk.
fixed_packet!(abilities(flying: bool) = play::PLAYER_ABILITIES; put_u8(if flying { 0x07 } else { 0x01 }), put_f32(0.05), put_f32(0.1));
fixed_packet!(set_health(health: f32, food: i32, saturation: f32) = play::SET_HEALTH; put_f32(health), put_varint(food), put_f32(saturation));
pub fn player_position(teleport_id: i32, x: f64, y: f64, z: f64, yaw: f32, pitch: f32) -> Pkt {
    let mut b = packet(play::PLAYER_POSITION);
    b.put_varint(teleport_id);
    for v in [x, y, z, 0.0, 0.0, 0.0] {
        b.put_f64(v);
    }
    b.put_f32(yaw);
    b.put_f32(pitch);
    b.put_i32(0); // all absolute
    done(b)
}
fixed_packet!(chunk_cache_center(x: i32, z: i32) = play::SET_CHUNK_CACHE_CENTER; put_varint(x), put_varint(z));
fixed_packet!(chunk_cache_radius(r: i32) = play::SET_CHUNK_CACHE_RADIUS; put_varint(r));
fixed_packet!(forget_chunk(x: i32, z: i32) = play::FORGET_LEVEL_CHUNK; put_i32(z), put_i32(x));
/// set_time with every world clock pinned at `ticks` and frozen.
pub fn set_time_frozen(clocks: i32, ticks: i64) -> Pkt {
    let mut b = packet(play::SET_TIME);
    b.put_i64(0);
    b.put_varint(clocks);
    for clock in 0..clocks {
        b.put_varint(clock);
        b.put_varlong(ticks);
        b.put_f32(0.0); // partial tick
        b.put_f32(0.0); // rate: frozen
    }
    done(b)
}
pub fn sound(id: i32, x: f64, y: f64, z: f64, volume: f32, pitch: f32) -> Pkt {
    let mut b = packet(play::SOUND);
    b.put_varint(id + 1); // registry holder
    b.put_varint(0); // master
    b.put_i32((x * 8.0) as i32);
    b.put_i32((y * 8.0) as i32);
    b.put_i32((z * 8.0) as i32);
    b.put_f32(volume);
    b.put_f32(pitch);
    b.put_i64(0);
    done(b)
}

// ------------------------------------------------------------------ entities

pub fn angle(deg: f32) -> u8 {
    (deg / 360.0 * 256.0).floor() as i32 as u8
}
#[allow(clippy::too_many_arguments)]
pub fn add_entity(id: i32, uuid: u128, kind: i32, x: f64, y: f64, z: f64, pitch: f32, yaw: f32) -> Pkt {
    add_entity_with(id, uuid, kind, x, y, z, pitch, yaw, 0)
}
/// `add_entity` with the entity's own extra number: for something that hangs on a wall, the way it faces.
#[allow(clippy::too_many_arguments)]
pub fn add_entity_with(id: i32, uuid: u128, kind: i32, x: f64, y: f64, z: f64, pitch: f32, yaw: f32, data: i32) -> Pkt {
    let mut b = packet(play::ADD_ENTITY);
    b.put_varint(id);
    b.put_uuid(uuid);
    b.put_varint(kind);
    b.put_f64(x);
    b.put_f64(y);
    b.put_f64(z);
    b.put_u8(0); // velocity (LpVec3 zero)
    b.put_u8(angle(pitch));
    b.put_u8(angle(yaw));
    b.put_u8(angle(yaw)); // head
    b.put_varint(data);
    done(b)
}
pub fn teleport_entity(id: i32, x: f64, y: f64, z: f64, yaw: f32, pitch: f32, on_ground: bool) -> Pkt {
    let mut b = packet(play::TELEPORT_ENTITY);
    b.put_varint(id);
    for v in [x, y, z, 0.0, 0.0, 0.0] {
        b.put_f64(v);
    }
    b.put_f32(yaw);
    b.put_f32(pitch);
    b.put_i32(0);
    b.put_bool(on_ground);
    done(b)
}
fixed_packet!(rotate_head(id: i32, yaw: f32) = play::ROTATE_HEAD; put_varint(id), put_u8(angle(yaw)));
pub fn remove_entities(ids: &[i32]) -> Pkt {
    let mut b = packet(play::REMOVE_ENTITIES);
    b.put_varint(ids.len() as i32);
    ids.iter().for_each(|i| b.put_varint(*i));
    done(b)
}
fixed_packet!(set_camera(id: i32) = play::SET_CAMERA; put_varint(id));
fixed_packet!(animate(id: i32, action: u8) = play::ANIMATE; put_varint(id), put_u8(action));
fixed_packet!(hurt_animation(id: i32, yaw: f32) = play::HURT_ANIMATION; put_varint(id), put_f32(yaw));
fixed_packet!(block_update(x: i32, y: i32, z: i32, state: u32) = play::BLOCK_UPDATE; put_i64(block_pos(x, y, z)), put_varint(state as i32));
fixed_packet!(block_destruction(breaker: i32, x: i32, y: i32, z: i32, stage: u8) = play::BLOCK_DESTRUCTION; put_varint(breaker), put_i64(block_pos(x, y, z)), put_u8(stage));

/// One entity-data value.
pub enum Data {
    Byte(i8),
    Int(i32),
    Float(f32),
    Text(Text),
    Item(Bytes),
    Pose(i32),
    Direction(i32),
    Vec3(f32, f32, f32),
    Quat(f32, f32, f32, f32),
}
pub fn entity_data(id: i32, values: &[(u8, Data)]) -> Pkt {
    let mut b = packet(play::SET_ENTITY_DATA);
    b.put_varint(id);
    for (index, v) in values {
        b.put_u8(*index);
        match v {
            Data::Byte(x) => {
                b.put_varint(data::SER_BYTE);
                b.put_i8(*x);
            }
            Data::Int(x) => {
                b.put_varint(data::SER_INT);
                b.put_varint(*x);
            }
            Data::Float(x) => {
                b.put_varint(data::SER_FLOAT);
                b.put_f32(*x);
            }
            Data::Text(t) => {
                b.put_varint(data::SER_COMPONENT);
                t.write(&mut b);
            }
            Data::Item(raw) => {
                b.put_varint(data::SER_ITEM);
                b.put_slice(raw);
            }
            Data::Pose(p) => {
                b.put_varint(data::SER_POSE);
                b.put_varint(*p);
            }
            Data::Direction(d) => {
                b.put_varint(data::SER_DIRECTION);
                b.put_varint(*d);
            }
            Data::Vec3(x, y, z) => {
                b.put_varint(data::SER_VECTOR3);
                [x, y, z].iter().for_each(|v| b.put_f32(**v));
            }
            Data::Quat(x, y, z, w) => {
                b.put_varint(data::SER_QUATERNION);
                [x, y, z, w].iter().for_each(|v| b.put_f32(**v));
            }
        }
    }
    b.put_u8(0xff);
    done(b)
}
/// A plain item stack: count + id, no component changes.
pub fn item_stack(item: i32, count: i32) -> Bytes {
    let mut b = BytesMut::new();
    b.put_varint(count);
    b.put_varint(item);
    b.put_varint(0);
    b.put_varint(0);
    b.freeze()
}
/// A filled map showing map `map`: the item with its one component, `map_id`.
pub fn map_stack(map: i32) -> Bytes {
    let mut b = BytesMut::new();
    b.put_varint(1);
    b.put_varint(ids::item::FILLED_MAP);
    b.put_varint(1); // components added
    b.put_varint(0); // components removed
    b.put_varint(ids::COMPONENT_MAP_ID);
    b.put_varint(map);
    b.freeze()
}
/// Part of a map's picture: `colors` fills `width` columns from `x`, row by row from `y`.
pub struct MapPatch<'a> {
    pub x: u8,
    pub y: u8,
    pub width: u8,
    pub colors: &'a [u8],
}
/// What a map shows. `marker` replaces the map's decorations with one player arrow (or none):
/// its place in half pixels from the middle, and its turn in sixteenths. `patch` redraws part
/// of the picture and leaves the rest as the client has it.
pub fn map_item_data(map: i32, marker: Option<(i8, i8, u8)>, patch: Option<MapPatch>) -> Pkt {
    let mut b = packet(play::MAP_ITEM_DATA);
    b.put_varint(map);
    b.put_u8(0); // scale: one pixel per block
    b.put_bool(true); // locked: nothing in the lobby could redraw it anyway
    b.put_bool(true); // decorations follow
    b.put_varint(i32::from(marker.is_some()));
    if let Some((x, y, turn)) = marker {
        b.put_varint(ids::MAP_DECORATION_PLAYER);
        b.put_i8(x);
        b.put_i8(y);
        b.put_u8(turn & 15);
        b.put_bool(false); // no name
    }
    match patch.filter(|p| p.width > 0 && !p.colors.is_empty()) {
        Some(p) => {
            b.put_u8(p.width);
            b.put_u8((p.colors.len() / usize::from(p.width)) as u8);
            b.put_u8(p.x);
            b.put_u8(p.y);
            b.put_byte_array(p.colors);
        }
        None => b.put_u8(0),
    }
    done(b)
}
/// set_equipment from raw item stacks (slots: 0 main hand, 1 off hand, 2 feet, 3 legs, 4 chest, 5 head).
pub fn set_equipment(id: i32, slots: &[(u8, Bytes)]) -> Option<Pkt> {
    if slots.is_empty() {
        return None;
    }
    let mut b = packet(play::SET_EQUIPMENT);
    b.put_varint(id);
    for (i, (slot, item)) in slots.iter().enumerate() {
        let more = i + 1 < slots.len();
        b.put_u8(slot | if more { 0x80 } else { 0 });
        b.put_slice(item);
    }
    Some(done(b))
}

// ------------------------------------------------------------------ players & HUD

pub fn player_info_add(uuid: u128, name: &str, properties: &[Property], game_mode: i32, display: &Text) -> Pkt {
    let mut b = packet(play::PLAYER_INFO_UPDATE);
    b.put_u8(0x01 | 0x04 | 0x08 | 0x20); // add player, game mode, listed, display name
    b.put_varint(1);
    b.put_uuid(uuid);
    b.put_string(name);
    put_properties(&mut b, properties);
    b.put_varint(game_mode);
    b.put_bool(true);
    b.put_bool(true);
    display.write(&mut b);
    done(b)
}
pub fn player_info_remove(uuids: &[u128]) -> Pkt {
    let mut b = packet(play::PLAYER_INFO_REMOVE);
    b.put_varint(uuids.len() as i32);
    uuids.iter().for_each(|u| b.put_uuid(*u));
    done(b)
}
pub fn system_chat(t: &Text) -> Pkt {
    let mut b = packet(play::SYSTEM_CHAT);
    t.write(&mut b);
    b.put_bool(false);
    done(b)
}
pub fn system_chat_json(json: &serde_json::Value, fallback: &str) -> Pkt {
    let mut b = packet(play::SYSTEM_CHAT);
    super::text::write_json_component(&mut b, json, fallback);
    b.put_bool(false);
    done(b)
}
pub fn action_bar(t: &Text) -> Pkt {
    text_packet(play::SET_ACTION_BAR_TEXT, t)
}
pub fn title(t: &Text) -> Pkt {
    text_packet(play::SET_TITLE_TEXT, t)
}
pub fn subtitle(t: &Text) -> Pkt {
    text_packet(play::SET_SUBTITLE_TEXT, t)
}
fixed_packet!(titles_animation(fade_in: i32, stay: i32, fade_out: i32) = play::SET_TITLES_ANIMATION; put_i32(fade_in), put_i32(stay), put_i32(fade_out));
pub fn tab_list(header: &Text, footer: &Text) -> Pkt {
    let mut b = packet(play::TAB_LIST);
    header.write(&mut b);
    footer.write(&mut b);
    done(b)
}

#[derive(Clone, Copy)]
pub enum BossColor {
    Red = 2,
    Green = 3,
    Yellow = 4,
}
pub fn boss_add(uuid: u128, name: &Text, progress: f32, color: BossColor) -> Pkt {
    let mut b = packet(play::BOSS_EVENT);
    b.put_uuid(uuid);
    b.put_varint(0);
    name.write(&mut b);
    b.put_f32(progress);
    b.put_varint(color as i32);
    b.put_varint(0); // no notches
    b.put_u8(0);
    done(b)
}
fixed_packet!(boss_remove(uuid: u128) = play::BOSS_EVENT; put_uuid(uuid), put_varint(1));
pub fn bundle_delimiter() -> Pkt {
    Packet::new(packet(play::BUNDLE_DELIMITER).freeze())
}
fixed_packet!(boss_progress(uuid: u128, progress: f32) = play::BOSS_EVENT; put_uuid(uuid), put_varint(2), put_f32(progress));
fixed_packet!(boss_style(uuid: u128, color: BossColor) = play::BOSS_EVENT; put_uuid(uuid), put_varint(4), put_varint(color as i32), put_varint(0));

/// The sidebar objective; its lines bring their own text, so numbers are hidden (blank format).
pub fn objective(name: &str, method: u8, title: &Text) -> Pkt {
    let mut b = packet(play::SET_OBJECTIVE);
    b.put_string(name);
    b.put_u8(method);
    if method != 1 {
        title.write(&mut b);
        b.put_varint(0); // integer
        b.put_bool(true);
        b.put_varint(0); // blank number format
    }
    done(b)
}
fixed_packet!(display_sidebar(objective: &str) = play::SET_DISPLAY_OBJECTIVE; put_varint(1), put_string(objective));
/// A sidebar line showing `line` (ordered by `order`, highest on top), with an optional right-aligned value.
pub fn score_line(owner: &str, objective: &str, order: i32, line: &Text, value: Option<&Text>) -> Pkt {
    let mut b = packet(play::SET_SCORE);
    b.put_string(owner);
    b.put_string(objective);
    b.put_varint(order);
    b.put_bool(true);
    line.write(&mut b);
    b.put_bool(value.is_some());
    if let Some(v) = value {
        b.put_varint(2); // fixed number format
        v.write(&mut b);
    }
    done(b)
}

/// A locator-bar waypoint for a player.
pub mod waypoint {
    pub const TRACK: i32 = 0;
    pub const UNTRACK: i32 = 1;
    pub const UPDATE: i32 = 2;
}
pub fn waypoint(op: i32, uuid: u128, color: Option<u32>, pos: Option<(i32, i32, i32)>) -> Pkt {
    let mut b = packet(play::WAYPOINT);
    b.put_varint(op);
    b.put_bool(true); // identified by UUID
    b.put_uuid(uuid);
    b.put_string("minecraft:default");
    b.put_bool(color.is_some());
    if let Some(c) = color {
        b.put_slice(&c.to_be_bytes()[1..]);
    }
    match pos {
        Some((x, y, z)) => {
            b.put_varint(1);
            [x, y, z].iter().for_each(|v| b.put_varint(*v));
        }
        None => b.put_varint(0),
    }
    done(b)
}

pub fn open_screen(window: i32, menu: i32, title: &Text) -> Pkt {
    let mut b = packet(play::OPEN_SCREEN);
    b.put_varint(window);
    b.put_varint(menu);
    title.write(&mut b);
    done(b)
}
/// Container contents from raw item stacks; the cursor holds nothing.
pub fn container_content(window: i32, state: i32, items: &[Bytes]) -> Pkt {
    let mut b = packet(play::CONTAINER_SET_CONTENT);
    b.put_varint(window);
    b.put_varint(state);
    b.put_varint(items.len() as i32);
    items.iter().for_each(|i| b.put_slice(i));
    b.put_u8(0);
    done(b)
}

/// A command that the client tab-completes and runs unsigned.
pub struct Command {
    pub name: &'static str,
    /// Takes one word argument, completed by asking us.
    pub argument: Option<&'static str>,
    pub executable: bool,
}
pub fn commands(list: &[Command]) -> Pkt {
    // node 0 is the root; then each literal, followed by its argument node if it has one
    let mut b = packet(play::COMMANDS);
    let node_count = 1 + list.len() + list.iter().filter(|c| c.argument.is_some()).count();
    b.put_varint(node_count as i32);
    b.put_u8(0);
    b.put_varint(list.len() as i32);
    let literals = list.iter().scan(1, |next, c| {
        let index = *next;
        *next += 1 + i32::from(c.argument.is_some());
        Some(index)
    });
    for index in literals.clone() {
        b.put_varint(index);
    }
    for (c, index) in list.iter().zip(literals) {
        b.put_u8(if c.executable { 0x05 } else { 0x01 }); // literal, executable without a child
        b.put_varint(i32::from(c.argument.is_some()));
        if c.argument.is_some() {
            b.put_varint(index + 1);
        }
        b.put_string(c.name);
        if let Some(argument) = c.argument {
            b.put_u8(0x02 | 0x04 | 0x10); // executable argument with custom suggestions
            b.put_varint(0);
            b.put_string(argument);
            b.put_varint(ids::ARG_STRING);
            b.put_varint(0); // single word
            b.put_string("minecraft:ask_server");
        }
    }
    b.put_varint(0);
    done(b)
}
pub fn command_suggestions(id: i32, start: i32, length: i32, matches: &[String]) -> Pkt {
    let mut b = packet(play::COMMAND_SUGGESTIONS);
    b.put_varint(id);
    b.put_varint(start);
    b.put_varint(length);
    b.put_varint(matches.len() as i32);
    for m in matches {
        b.put_string(m);
        b.put_bool(false);
    }
    done(b)
}

// ------------------------------------------------------------------ chunks

/// A chunk built from block states (`blocks[section][y][z][x]`), fully sky-lit.
pub fn chunk<'a>(x: i32, z: i32, sections: impl ExactSizeIterator<Item = Option<&'a [u32]>>, biome: i32) -> Pkt {
    let mut data = BytesMut::new();
    let light_sections = sections.len() + 2;
    for section in sections {
        if let Some(states) = section {
            let non_air = states.iter().filter(|s| **s != ids::block::AIR).count();
            data.put_i16(non_air as i16);
            data.put_i16(0); // fluids
            put_paletted(&mut data, states);
        } else {
            data.put_i16(0); // non-air blocks
            data.put_i16(0); // fluids
            data.put_u8(0); // single-value palette
            data.put_varint(ids::block::AIR as i32);
        }
        data.put_u8(0); // biomes: one value
        data.put_varint(biome);
    }
    let mut b = packet(play::LEVEL_CHUNK_WITH_LIGHT);
    b.put_i32(x);
    b.put_i32(z);
    b.put_varint(0); // heightmaps
    b.put_byte_array(&data);
    b.put_varint(0); // block entities
                     // light: every light section (one below and one above the world too) gets full sky light
    let mut mask = vec![0xffu8; light_sections.div_ceil(8)];
    if !light_sections.is_multiple_of(8) {
        *mask.last_mut().unwrap() = (1u8 << (light_sections % 8)) - 1;
    }
    b.put_byte_array(&mask); // sky
    b.put_varint(0); // block
    b.put_varint(0); // empty sky
    b.put_varint(0); // empty block
    b.put_varint(light_sections as i32);
    for _ in 0..light_sections {
        b.put_varint(2048);
        b.put_bytes(0xff, 2048);
    }
    b.put_varint(0); // block light arrays
    done(b)
}

/// A paletted container of 4096 block states (single value, or an indirect palette).
fn put_paletted(b: &mut BytesMut, states: &[u32]) {
    let mut palette: Vec<u32> = Vec::new();
    for s in states {
        if !palette.contains(s) {
            palette.push(*s);
        }
    }
    if palette.len() == 1 {
        b.put_u8(0);
        b.put_varint(palette[0] as i32);
        return;
    }
    let bits = (usize::BITS - (palette.len() - 1).leading_zeros()).max(4) as usize;
    assert!(bits <= 8, "too many block states in one section");
    b.put_u8(bits as u8);
    b.put_varint(palette.len() as i32);
    palette.iter().for_each(|s| b.put_varint(*s as i32));
    let per_long = 64 / bits;
    for chunk in states.chunks(per_long) {
        let mut word = 0u64;
        for (i, s) in chunk.iter().enumerate() {
            let index = palette.iter().position(|p| p == s).unwrap() as u64;
            word |= index << (i * bits);
        }
        b.put_u64(word);
    }
}

#[cfg(test)]
mod golden {
    //! Bytes produced by the real 26.3 encoders (Gen.java in the dev harness).
    use super::*;
    use crate::protocol::codec::Reader;
    use crate::protocol::ids::{block, entity_type, sound};

    const U: u128 = 0xac8d728b55314063baa55a2c16249f08;
    fn hex(p: &[u8]) -> String {
        p.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn h(p: &Pkt) -> String {
        hex(&p.raw)
    }

    #[test]
    fn world_and_entities() {
        assert_eq!(h(&game_mode(3)), "270340400000");
        assert_eq!(h(&chunks_load_start()), "270d00000000");
        assert_eq!(h(&abilities(true)), "41073d4ccccd3dcccccd");
        assert_eq!(h(&set_health(20.0, 20, 5.0)), "6a41a000001440a00000");
        let pos = "3ff80000000000004050100000000000c00e000000000000000000000000000000000000000000000000000000000000";
        assert_eq!(h(&player_position(7, 1.5, 64.25, -3.75, 90.0, 15.0)), format!("4907{pos}42b400004170000000000000"));
        assert_eq!(h(&teleport_entity(1234, 1.5, 64.25, -3.75, 90.0, 15.0, true)), format!("8001d209{pos}42b40000417000000000000001"));
        assert_eq!(
            h(&add_entity(1234, U, entity_type::PLAYER, 1.5, 64.25, -3.75, 15.0, 90.0)),
            "01d209ac8d728b55314063baa55a2c16249f089f013ff80000000000004050100000000000c00e000000000000000a404000"
        );
        assert_eq!(h(&remove_entities(&[1, 300])), "4e0201ac02");
        assert_eq!(h(&keep_alive(123456789)), "2d00000000075bcd15");
        assert_eq!(h(&chunk_cache_center(-3, 5)), "60fdffffff0f05");
        assert_eq!(h(&start_configuration()), "78");
        assert_eq!(h(&block_destruction(1234, -30, -40, 100, 5)), "05d209fffff88000064fd805");
        assert_eq!(h(&block_update(-30, -40, 100, block::NETHER_PORTAL_X)), "08fffff88000064fd8ef43");
        assert_eq!(h(&hurt_animation(1234, 90.0)), "2bd20942b40000");
        assert_eq!(
            h(&sound(sound::LEVELUP, 1.5, 64.25, -3.75, 1.0, 1.0)),
            "77aa0a000000000c00000202ffffffe23f8000003f8000000000000000000000"
        );
        assert_eq!(h(&set_time_frozen(0, 0)), "73000000000000000000");
        assert_eq!(h(&player_info_remove(&[U])), "4601ac8d728b55314063baa55a2c16249f08");
        assert_eq!(h(&finish_configuration()), "03");
    }

    #[test]
    fn login_phase() {
        assert_eq!(hex(&login_compression(256)), "038002");
        assert_eq!(
            hex(&login_finished(U, "SpecTest", &[], 0x11111111222233334444555555555555)),
            "02ac8d728b55314063baa55a2c16249f080853706563546573740011111111222233334444555555555555"
        );
        assert_eq!(hex(&login_disconnect(&Text::new("nope"))), "0006226e6f706522");
        assert_eq!(hex(&encryption_request(&[1, 2, 3], &[9, 8, 7, 6])), "010003010203040908070601");
    }

    #[test]
    fn text_and_hud() {
        assert_eq!(h(&system_chat(&Text::new("hello"))), "7c08000568656c6c6f00");
        assert_eq!(h(&title(&Text::new("T"))), "7408000154");
        assert_eq!(h(&subtitle(&Text::new("S"))), "7208000153");
        assert_eq!(h(&titles_animation(10, 70, 20)), "750000000a0000004600000014");
        assert_eq!(h(&action_bar(&Text::new("A"))), "5908000141");
        assert_eq!(h(&tab_list(&Text::new("H"), &Text::new("F"))), "7d0800014808000146");
        assert_eq!(h(&disconnect(&Text::new("bye"))), "20080003627965");
        assert_eq!(h(&disconnect_config(&Text::new("nope"))), "020800046e6f7065");
        let rich = Text::new("Hi ")
            .color("gold")
            .then(Text::new("[Follow]").color("#55FF55").bold().on_click("/follow").on_hover(Text::new("tip")));
        let gold = "7c0a080005636f6c6f720004676f6c6409000565787472610a000000010a000b636c69636b5f6576656e74080006616374696f6e000b72756e5f636f6d6d616e64080007636f6d6d616e6400072f666f6c6c6f7700080005636f6c6f720007233535464635350800047465787400085b466f6c6c6f775d010004626f6c64010a000b686f7665725f6576656e74080006616374696f6e000973686f775f7465787408000576616c7565000374697000000800047465787400034869200000";
        assert_eq!(canon(&system_chat(&rich).raw[1..]), canon(&unhex(gold)[1..]));
    }

    #[test]
    fn icons() {
        let heart =
            "7c0a08000561746c6173000d6d696e6563726166743a67756908000673707269746500186d696e6563726166743a6875642f68656172742f66756c6c0000";
        assert_eq!(canon(&system_chat(&Text::gui("hud/heart/full")).raw[1..]), canon(&unhex(heart)[1..]));
        let eye = "7c0a08000561746c6173000f6d696e6563726166743a6974656d7308000673707269746500186d696e6563726166743a6974656d2f656e6465725f6579650000";
        assert_eq!(canon(&system_chat(&Text::item("ender_eye").unwrap()).raw[1..]), canon(&unhex(eye)[1..]));
        assert!(Text::item("not_a_real_item").is_none());
        assert_eq!(h(&system_chat(&Text::head(U))), "7c0a0a0006706c617965720b0002696400000004ac8d728b55314063baa55a2c16249f08000000");
    }

    #[test]
    fn boss_bar() {
        assert_eq!(
            h(&boss_add(U, &Text::new("Boss"), 0.5, BossColor::Yellow)),
            "09ac8d728b55314063baa55a2c16249f0800080004426f73733f000000040000"
        );
        assert_eq!(h(&boss_progress(U, 0.5)), "09ac8d728b55314063baa55a2c16249f08023f000000");
        assert_eq!(h(&boss_style(U, BossColor::Yellow)), "09ac8d728b55314063baa55a2c16249f08040400");
    }

    #[test]
    fn scoreboard() {
        assert_eq!(h(&objective("sc", 0, &Text::new("T"))), "6c0273630008000154000100");
        assert_eq!(h(&objective("sc", 1, &Text::new("T"))), "6c02736301");
        assert_eq!(h(&display_sidebar("sc")), "6401027363");
        assert_eq!(h(&display_sidebar("")), "640100");
        assert_eq!(h(&score_line("a", "sc", 6, &Text::new("hp"), Some(&Text::new("20")))), "7001610273630601080002687001020800023230");
    }

    #[test]
    fn commands_and_suggestions() {
        let follow = Command { name: "follow", argument: None, executable: true };
        let free = Command { name: "free", argument: None, executable: true };
        assert_eq!(h(&commands(&[follow, free])), "100300020102050006666f6c6c6f770500046672656500");
        let approve = Command { name: "approve", argument: Some("player"), executable: false };
        assert_eq!(
            h(&commands(&[approve])),
            "100300010101010207617070726f7665160006706c617965720500146d696e6563726166743a61736b5f73657276657200"
        );
        assert_eq!(h(&command_suggestions(7, 9, 3, &["Steve".into()])), "0f0709030105537465766500");
    }

    #[test]
    #[allow(clippy::approx_constant)] // 0.7071 is what the golden bytes were generated from
    fn entity_data_values() {
        use crate::protocol::ids::data::*;
        let p = entity_data(
            2000000001,
            &[
                (TEXT, Data::Text(Text::new("Hi"))),
                (BACKGROUND, Data::Int(0x40000000)),
                (LINE_WIDTH, Data::Int(400)),
                (STYLE_FLAGS, Data::Byte(1)),
                (BILLBOARD, Data::Byte(3)),
                (SCALE, Data::Vec3(2.0, 2.0, 2.0)),
                (TRANSLATION, Data::Vec3(0.0, 0.5, 0.0)),
                (BRIGHTNESS, Data::Int((15 << 4) | (15 << 20))),
                (17, Data::Float(4.0)),
            ],
        );
        assert_eq!(h(&p), "6581a8d6b9071705080002486919018080808004180190031b00010f00030c274000000040000000400000000b27000000003f000000000000001001f081c007110340800000ff");
        let p = entity_data(
            2000000002,
            &[
                (ITEM_STACK, Data::Item(item_stack(1052, 1))),
                (ITEM_DISPLAY_CONTEXT, Data::Byte(8)),
                (LEFT_ROTATION, Data::Quat(0.0, 0.7071, 0.0, 0.7071)),
                (INTERP_START, Data::Int(0)),
                (INTERP_DURATION, Data::Int(20)),
                (GLOW_COLOR, Data::Int(0x55FFFF)),
                (SHARED_FLAGS, Data::Byte(0x40)),
            ],
        );
        assert_eq!(h(&p), "6582a8d6b9071707019c0800001800080d28000000003f350481000000003f3504810801000901141601ffffd702000040ff");
        assert_eq!(h(&entity_data(1234, &[(SHARED_FLAGS, Data::Byte(2)), (POSE, Data::Pose(POSE_CROUCHING))])), "65d209000002061405ff");
    }

    #[test]
    fn maps_on_the_wall() {
        use crate::protocol::ids::{data::*, direction};
        assert_eq!(
            h(&add_entity_with(2000000004, U, entity_type::GLOW_ITEM_FRAME, 0.5, 101.0, 0.5, 0.0, 0.0, direction::SOUTH)),
            "0184a8d6b907ac8d728b55314063baa55a2c16249f083d3fe000000000000040594000000000003fe00000000000000000000003"
        );
        let frame = [(HANGING_DIRECTION, Data::Direction(direction::SOUTH)), (FRAME_ITEM, Data::Item(map_stack(7)))];
        assert_eq!(h(&entity_data(2000000004, &frame)), "6584a8d6b907080c03090701d60901003007ff");
        let colors: Vec<u8> = (1..=12).collect();
        let patch = MapPatch { x: 2, y: 1, width: 4, colors: &colors };
        assert_eq!(h(&map_item_data(7, Some((-10, 20, 3)), Some(patch))), "34070001010100f6140300040302010c0102030405060708090a0b0c");
        assert_eq!(h(&map_item_data(7, None, None)), "34070001010000");
    }

    #[test]
    fn waypoints_and_containers() {
        let pos = Some((-69, 66, -71));
        let tail = "116d696e6563726166743a64656661756c740155ffff01bbffffff0f42b9ffffff0f";
        assert_eq!(h(&waypoint(waypoint::TRACK, U, Some(0x55FFFF), pos)), format!("8d010001ac8d728b55314063baa55a2c16249f08{tail}"));
        assert_eq!(h(&waypoint(waypoint::UPDATE, U, Some(0x55FFFF), pos)), format!("8d010201ac8d728b55314063baa55a2c16249f08{tail}"));
        assert_eq!(
            h(&waypoint(waypoint::UNTRACK, U, None, None)),
            "8d010101ac8d728b55314063baa55a2c16249f08116d696e6563726166743a64656661756c740000"
        );
        assert_eq!(h(&open_screen(1, ids::MENU_GENERIC_9X5, &Text::new("Inv"))), "3c0104080003496e76");
        assert_eq!(h(&container_content(1, 5, &[Bytes::from_static(&[0]), item_stack(1052, 1)])), "1201050200019c08000000");
    }

    #[test]
    fn chunk_sections_have_the_right_size() {
        // one section with two block states: 4 bits per entry -> 256 longs
        let mut s = vec![block::AIR; 4096];
        s[0] = block::STONE;
        let p = chunk(0, 0, [Some(s.as_slice()), None].into_iter(), 0);
        let mut r = Reader::new(p.body());
        r.i32().unwrap();
        r.i32().unwrap();
        assert_eq!(r.varint().unwrap(), 0);
        let data = r.byte_array().unwrap();
        // section 1: counts(4) + bits(1) + palette len(1) + 2 ids + 256 longs + biome(2); section 2: 4 + 2 + 2
        assert_eq!(data.len(), 4 + 1 + 1 + 2 + 256 * 8 + 2 + 4 + 2 + 2);
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    /// Parse network NBT into a canonical string (compound key order doesn't matter on the wire).
    fn canon(b: &[u8]) -> String {
        fn val(r: &mut Reader, tag: u8) -> String {
            match tag {
                1 => format!("b{}", r.u8().unwrap()),
                3 => format!("i{}", r.i32().unwrap()),
                8 => {
                    let n = r.u16().unwrap() as usize;
                    format!("s{:?}", String::from_utf8_lossy(r.take(n).unwrap()))
                }
                9 => {
                    let inner = r.u8().unwrap();
                    let n = r.i32().unwrap();
                    format!("[{}]", (0..n).map(|_| val(r, inner)).collect::<Vec<_>>().join(","))
                }
                10 => {
                    let mut kv = vec![];
                    loop {
                        let inner = r.u8().unwrap();
                        if inner == 0 {
                            break;
                        }
                        let n = r.u16().unwrap() as usize;
                        let k = String::from_utf8_lossy(r.take(n).unwrap()).into_owned();
                        kv.push(format!("{k}={}", val(r, inner)));
                    }
                    kv.sort();
                    format!("{{{}}}", kv.join(","))
                }
                11 => {
                    let n = r.i32().unwrap();
                    format!("I{:?}", (0..n).map(|_| r.i32().unwrap()).collect::<Vec<_>>())
                }
                t => panic!("unexpected tag {t}"),
            }
        }
        let mut r = Reader::new(b);
        let tag = r.u8().unwrap();
        let v = val(&mut r, tag);
        format!("{v}|{}", hex(&b[r.pos..]))
    }
}
