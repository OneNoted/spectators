//! The subject's world as spectators need it: a cache of the exact packets the server sent, and the
//! rules for what is forwarded live. Server packets are never re-encoded; the only edits are the
//! 4-byte entity id in `login` and the position in cached `add_entity` packets.

use crate::protocol::codec::{split_id, Reader};
use crate::protocol::ids::{config as C, entity_type, game_event as GE, play as P};
use crate::protocol::packets::{self as pk, waypoint};
use crate::protocol::{Packet, Pkt};
use crate::session::Identity;
use crate::terrain::Terrain;
use bytes::{Bytes, BytesMut};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// The player being watched.
#[derive(Clone, Debug)]
pub struct Subject {
    pub username: String,
    pub uuid: u128,
    pub entity_id: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
}

impl Pose {
    pub fn sound(&self, sound: i32, volume: f32, pitch: f32) -> Pkt {
        pk::sound(sound, self.x, self.y, self.z, volume, pitch)
    }
    pub fn teleport(&self, id: i32) -> Pkt {
        pk::teleport_entity(id, self.x, self.y, self.z, self.yaw, self.pitch, self.on_ground)
    }
    pub fn block(&self) -> (i32, i32, i32) {
        (self.x.floor() as i32, self.y.floor() as i32, self.z.floor() as i32)
    }
    pub fn chunk(&self) -> (i32, i32) {
        ((self.x.floor() as i32) >> 4, (self.z.floor() as i32) >> 4)
    }
    /// Where a spectator lands: a few blocks behind and above, looking the same way.
    pub fn behind(&self) -> Pose {
        let r = f64::from(self.yaw).to_radians();
        Pose { x: self.x + r.sin() * 4.0, y: self.y + 2.6, z: self.z - r.cos() * 4.0, yaw: self.yaw, pitch: 25.0, on_ground: false }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub health: f32,
    pub food: i32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub dimension: String,
    pub held: Option<String>,
    pub held_id: Option<String>,
    pub ping: Option<i64>,
    /// What the subject is up to, in its tap's words: a short line for the lobby.
    pub doing: Option<String>,
}

/// Where the subject sees every entity right now.
#[derive(Clone, Debug, Default)]
pub struct Positions {
    pub subject: Option<Pose>,
    /// pose and head yaw
    pub entities: HashMap<i32, (Pose, f32)>,
    pub by_uuid: HashMap<u128, i32>,
}

/// Registry facts the waiting room needs, read from the configuration packets.
#[derive(Clone, Debug, Default)]
pub struct Registries {
    pub overworld: Option<i32>,
    pub min_y: i32,
    pub sections: Option<usize>,
    pub biome: i32,
    pub clocks: i32,
}

impl Registries {
    pub fn parse(config: &[Pkt]) -> Self {
        let mut info = Registries { min_y: -64, ..Default::default() };
        for p in config.iter().filter(|p| p.id() == C::REGISTRY_DATA) {
            let body = p.body();
            let mut r = Reader::new(body);
            let (Ok(registry), Ok(count)) = (r.string(), r.varint()) else { continue };
            for index in 0..count {
                let (Ok(id), Ok(has_data)) = (r.string(), r.bool()) else { break };
                let mut height = None;
                if has_data {
                    if registry == "minecraft:dimension_type" && id == "minecraft:overworld" {
                        height = dimension_height(&body[r.pos..]);
                    }
                    if r.skip_nbt().is_err() {
                        break;
                    }
                }
                match registry.as_str() {
                    "minecraft:dimension_type" if id == "minecraft:overworld" => {
                        info.overworld = Some(index);
                        // without data the client uses vanilla's built-in overworld
                        let (min_y, h) = height.unwrap_or(if has_data { (-64, 0) } else { (-64, 384) });
                        info.min_y = min_y;
                        info.sections = (h > 0 && h % 16 == 0).then_some((h / 16) as usize);
                    }
                    "minecraft:worldgen/biome" if id == "minecraft:the_void" => info.biome = index,
                    "minecraft:world_clock" => info.clocks = count,
                    _ => {}
                }
            }
        }
        info
    }
}

/// `(min_y, height)` from a dimension type's NBT compound.
fn dimension_height(nbt: &[u8]) -> Option<(i32, i32)> {
    let mut r = Reader::new(nbt);
    if r.u8().ok()? != 10 {
        return None;
    }
    let (mut min_y, mut height) = (None, None);
    loop {
        let tag = r.u8().ok()?;
        if tag == 0 {
            break;
        }
        let len = r.u16().ok()? as usize;
        match (tag, r.take(len).ok()?) {
            (3, b"min_y") => min_y = Some(r.i32().ok()?),
            (3, b"height") => height = Some(r.i32().ok()?),
            _ => r.skip_nbt_value(tag).ok()?,
        }
    }
    Some((min_y?, height?))
}

struct Entity {
    spawn: Pkt,
    extras: VecDeque<Pkt>,
    uuid: u128,
    kind: i32,
    /// Where it is now, followed through its move packets.
    at: [f64; 3],
}

impl Entity {
    fn new(spawn: Pkt) -> Option<(i32, Self)> {
        let mut r = Reader::new(spawn.body());
        let id = r.varint().ok()?;
        // a packet cut short still spawns for spectators; it just has no place on the map
        let rest = (|| Some((r.uuid().ok()?, r.varint().ok()?, [r.f64().ok()?, r.f64().ok()?, r.f64().ok()?])))();
        let (uuid, kind, at) = rest.unwrap_or((0, -1, [0.0; 3]));
        Some((id, Entity { spawn, extras: VecDeque::new(), uuid, kind, at }))
    }
}

/// Where an entity position sync (26.3) says the entity is. It comes as one place, or as a few
/// timed steps towards one; the last step is where it ends up.
fn synced_position(r: &mut Reader) -> Option<(i32, [f64; 3])> {
    let place = |r: &mut Reader| Some([r.f64().ok()?, r.f64().ok()?, r.f64().ok()?]);
    let entity = r.varint().ok()?;
    match r.varint().ok()? {
        0 => Some((entity, place(r)?)),
        1 => {
            let mut last = None;
            for _ in 0..r.varint().ok()?.clamp(0, 64) {
                last = Some(place(r)?);
                r.varint().ok()?; // the tick it is due
            }
            Some((entity, last?))
        }
        _ => None,
    }
}

/// How far an entity move (26.3) takes the entity, in blocks. After the entity comes a number
/// whose lowest bit says whether it is on the ground and whose other bits count timed steps. With
/// no steps the move is one delta; with steps, each has the ticks it takes and a delta from the
/// step before it. Deltas are in 1/4096ths of a block.
fn moved_by(r: &mut Reader) -> Option<(i32, [f64; 3])> {
    let entity = r.varint().ok()?;
    let steps = (r.varint().ok()? as u32) >> 1;
    let mut moved = [0.0; 3];
    for _ in 0..steps.clamp(1, 64) {
        if steps > 0 {
            r.varint().ok()?; // the ticks this step takes
        }
        for axis in &mut moved {
            *axis += f64::from(r.u16().ok()? as i16) / 4096.0;
        }
    }
    Some((entity, moved))
}

/// An entity the subject sees right now, for the map.
#[derive(Clone, Debug, PartialEq)]
pub struct Sighting {
    pub uuid: u128,
    /// Its entity type's protocol id.
    pub kind: i32,
    /// A player's name, from the tab list.
    pub name: Option<String>,
    pub at: [f64; 3],
}

/// What a live packet means for spectators.
pub enum Live {
    Drop,
    Forward(Pkt),
    /// a (new version of a) chunk is in the terrain cache
    Chunk(i32, i32),
    /// an update for a cached chunk
    Patch(i32, i32, Pkt),
    /// the subject unloaded a chunk: from now on it is only as fresh as the archive
    Forgot(i32, i32),
    /// the subject respawned: forward these, then re-place spectators
    Respawn {
        packets: Vec<Pkt>,
        dimension_changed: bool,
    },
    /// the server is reconfiguring the subject's connection; the world is gone for now
    Reconfigure,
}

const MAX_EXTRAS: usize = 256;
const MAX_HISTORY: usize = 50_000;
/// The subject's marker colour on the locator bar.
pub const MARKER_COLOR: u32 = 0x55FFFF;

pub struct World {
    pub subject: Option<Subject>,
    pub ready: bool,
    pub generation: u64,
    in_play: bool,
    pub config: Vec<Pkt>,
    login: Option<Bytes>,
    respawn: Option<Pkt>,
    pub dimension: String,
    /// The current dimension's height, for reading its chunks.
    pub dim_info: Option<spectators_atlas::DimInfo>,
    singles: BTreeMap<i32, Pkt>,
    weather: [Option<Pkt>; 3],
    border: Vec<Pkt>,
    tags: Vec<Pkt>,
    history: VecDeque<Pkt>,
    entities: HashMap<i32, Entity>,
    /// Names from the tab list, by profile id: a player entity only carries the id.
    players: HashMap<u128, String>,
    subject_extras: VecDeque<Pkt>,
    passengers: HashMap<i32, Pkt>,
    links: HashMap<i32, Pkt>,
    waypoints: HashMap<Vec<u8>, Pkt>,
    pub terrain: Terrain,
    pub pose: Option<Pose>,
    pub status: Option<Status>,
    pub equipment: Option<Vec<Bytes>>,
    pub inventory: Option<Vec<Bytes>>,
    pub in_bundle: bool,
    pub marker: Option<(i32, i32, i32)>,
}

impl World {
    pub fn new(terrain: Terrain) -> Self {
        World {
            subject: None,
            ready: false,
            generation: 0,
            in_play: false,
            config: Vec::new(),
            login: None,
            respawn: None,
            dimension: String::new(),
            dim_info: None,
            singles: BTreeMap::new(),
            weather: Default::default(),
            border: Vec::new(),
            tags: Vec::new(),
            history: VecDeque::new(),
            entities: HashMap::new(),
            players: HashMap::new(),
            subject_extras: VecDeque::new(),
            passengers: HashMap::new(),
            links: HashMap::new(),
            waypoints: HashMap::new(),
            terrain,
            pose: None,
            status: None,
            equipment: None,
            inventory: None,
            in_bundle: false,
            marker: None,
        }
    }
    pub fn subject_id(&self) -> i32 {
        self.subject.as_ref().map_or(-1, |s| s.entity_id)
    }
    /// Whether the subject is live in this world (see `terrain::world_key`) and dimension.
    pub fn is_in(&self, world: &str, dimension: &str) -> bool {
        self.ready && self.dimension == dimension && self.terrain.world().is_some_and(|w| &**w == world)
    }
    /// The world and dimension the subject is live in.
    pub fn whereabouts(&self) -> Option<(std::sync::Arc<str>, String)> {
        self.terrain.world().filter(|_| self.ready).map(|world| (world.clone(), self.dimension.clone()))
    }
    /// Whether the server shows this player on the subject's locator bar.
    pub fn tracks_waypoint(&self, uuid: u128) -> bool {
        let mut key = vec![1]; // identified by UUID
        key.extend_from_slice(&uuid.to_be_bytes());
        self.waypoints.contains_key(&key)
    }

    fn clear_play(&mut self) {
        self.generation += 1;
        self.login = None;
        self.respawn = None;
        self.singles.clear();
        self.weather = Default::default();
        self.border.clear();
        self.tags.clear();
        self.history.clear();
        self.players.clear();
        self.clear_entities();
        self.waypoints.clear();
        self.marker = None;
        self.in_bundle = false;
        self.in_play = false;
        self.terrain.unload_all(); // the subject's client starts over: nothing is loaded any more
    }
    fn clear_entities(&mut self) {
        self.entities.clear();
        self.passengers.clear();
        self.links.clear();
    }
    /// A new feed session: forget everything about the last one (terrain stays cached).
    pub fn reset(&mut self) {
        self.clear_play();
        self.terrain.begin_replay();
        self.subject_extras.clear();
        self.config.clear();
        self.ready = false;
        self.pose = None;
        self.status = None;
        self.equipment = None;
        self.inventory = None;
    }

    /// A configuration packet. Returns true if it means the play world just went away.
    pub fn apply_config(&mut self, raw: Bytes) -> bool {
        let gone = self.in_play || self.ready;
        if gone {
            self.clear_play();
            self.config.clear();
            self.ready = false;
        }
        let p = Packet::new(raw);
        let keep = matches!(
            p.id(),
            C::CUSTOM_PAYLOAD
                | C::RESET_CHAT
                | C::REGISTRY_DATA
                | C::UPDATE_ENABLED_FEATURES
                | C::UPDATE_TAGS
                | C::SELECT_KNOWN_PACKS
                | C::CUSTOM_REPORT_DETAILS
                | C::SERVER_LINKS
        );
        if keep {
            if p.id() == C::SELECT_KNOWN_PACKS {
                self.config.clear(); // a configuration phase starts here
            }
            self.config.push(p);
        }
        gone
    }

    fn keep_for_entity(&mut self, id: i32, p: &Pkt) {
        let is_subject = id == self.subject_id();
        let list = match self.entities.get_mut(&id) {
            Some(e) => &mut e.extras,
            None if is_subject => &mut self.subject_extras,
            None => return,
        };
        list.push_back(p.clone());
        if list.len() > MAX_EXTRAS {
            list.pop_front();
        }
    }
    fn remember(&mut self, p: &Pkt) {
        self.history.push_back(p.clone());
        if self.history.len() > MAX_HISTORY {
            self.history.pop_front();
        }
    }
    fn patch(&mut self, x: i32, z: i32, p: Pkt) -> Live {
        if self.terrain.patch(&self.dimension, x, z, &p) {
            Live::Patch(x, z, p)
        } else {
            Live::Drop
        }
    }

    /// A play packet: update the cache and decide what live spectators get.
    pub fn apply_play(&mut self, p: Pkt) -> Live {
        let Some((id, body)) = split_id(&p.raw) else { return Live::Drop };
        let mut r = Reader::new(body);
        match id {
            P::BUNDLE_DELIMITER => {
                self.in_bundle = !self.in_bundle;
                Live::Forward(p)
            }
            P::LOGIN => {
                self.clear_play();
                self.in_play = true;
                if let Some(info) = parse_login(body) {
                    self.dimension = info.dimension;
                    self.terrain.enter(info.seed);
                    self.describe_dimension(info.dimension_type);
                }
                self.login = Some(p.raw.clone());
                Live::Drop
            }
            P::RESPAWN => {
                let dimension_type = r.varint().unwrap_or(-1);
                let dim = r.string().unwrap_or_default();
                let dimension_changed = dim != self.dimension;
                self.terrain.unload_all(); // a respawn starts a new client level, in any dimension
                if dimension_changed {
                    self.clear_entities();
                    self.dimension = dim;
                }
                self.describe_dimension(dimension_type);
                self.respawn = Some(p.clone());
                Live::Respawn { packets: vec![p, pk::game_mode(3), pk::abilities(true)], dimension_changed }
            }
            P::START_CONFIGURATION => Live::Reconfigure,

            // ---- terrain: cached, and streamed to each spectator around them
            P::LEVEL_CHUNK_WITH_LIGHT => match (r.i32(), r.i32()) {
                (Ok(x), Ok(z)) => {
                    self.terrain.insert(&self.dimension, x, z, &p);
                    Live::Chunk(x, z)
                }
                _ => Live::Drop,
            },
            P::FORGET_LEVEL_CHUNK => match (r.i32(), r.i32()) {
                (Ok(z), Ok(x)) => {
                    self.terrain.forget(&self.dimension, x, z);
                    Live::Forgot(x, z)
                }
                _ => Live::Drop,
            },
            P::BLOCK_UPDATE | P::BLOCK_ENTITY_DATA => match r.i64() {
                Ok(v) => self.patch(((v >> 38) as i32) >> 4, (((v << 26) >> 38) as i32) >> 4, p),
                Err(_) => Live::Drop,
            },
            P::SECTION_BLOCKS_UPDATE => match r.i64() {
                Ok(v) => self.patch((v >> 42) as i32, ((v << 22) >> 42) as i32, p),
                Err(_) => Live::Drop,
            },
            P::LIGHT_UPDATE => match (r.varint(), r.varint()) {
                (Ok(x), Ok(z)) => self.patch(x, z, p),
                _ => Live::Drop,
            },
            P::SET_CHUNK_CACHE_CENTER | P::SET_CHUNK_CACHE_RADIUS => Live::Drop,

            // ---- entities
            P::ADD_ENTITY => {
                if let Some((id, entity)) = Entity::new(p.clone()) {
                    self.entities.insert(id, entity);
                }
                Live::Forward(p)
            }
            P::REMOVE_ENTITIES => {
                for _ in 0..r.varint().unwrap_or(0).max(0) {
                    let Ok(id) = r.varint() else { break };
                    self.entities.remove(&id);
                    self.passengers.remove(&id);
                    self.links.remove(&id);
                }
                Live::Forward(p)
            }
            P::SET_ENTITY_DATA | P::UPDATE_ATTRIBUTES | P::SET_EQUIPMENT | P::UPDATE_MOB_EFFECT | P::REMOVE_MOB_EFFECT => {
                if let Ok(id) = r.varint() {
                    self.keep_for_entity(id, &p);
                }
                Live::Forward(p)
            }
            P::SET_PASSENGERS => {
                if let Ok(id) = r.varint() {
                    self.passengers.insert(id, p.clone());
                }
                Live::Forward(p)
            }
            P::SET_ENTITY_LINK => {
                if let Ok(id) = r.i32() {
                    self.links.insert(id, p.clone());
                }
                Live::Forward(p)
            }
            P::MOVE_ENTITY_POS | P::MOVE_ENTITY_POS_ROT => {
                if let Some((id, moved)) = moved_by(&mut r) {
                    if let Some(e) = self.entities.get_mut(&id) {
                        for (at, d) in e.at.iter_mut().zip(moved) {
                            *at += d;
                        }
                    }
                }
                Live::Forward(p)
            }
            P::TELEPORT_ENTITY => {
                if let (Ok(entity), Ok(x), Ok(y), Ok(z)) = (r.varint(), r.f64(), r.f64(), r.f64()) {
                    // a teleport may be relative per axis: its flags follow the motion and the rotation
                    let relative = r.take(32).and_then(|_| r.i32()).unwrap_or(0);
                    if let Some(e) = self.entities.get_mut(&entity) {
                        for (axis, (at, to)) in e.at.iter_mut().zip([x, y, z]).enumerate() {
                            *at = if relative & (1 << axis) != 0 { *at + to } else { to };
                        }
                    }
                }
                Live::Forward(p)
            }
            P::ENTITY_POSITION_SYNC => {
                if let Some((entity, at)) = synced_position(&mut r) {
                    if let Some(e) = self.entities.get_mut(&entity) {
                        e.at = at;
                    }
                }
                Live::Forward(p)
            }
            P::MOVE_ENTITY_ROT | P::ROTATE_HEAD | P::SET_ENTITY_MOTION | P::MOVE_MINECART_ALONG_TRACK => Live::Forward(p),

            // ---- players, scoreboard, bars, maps: kept in order
            P::PLAYER_INFO_UPDATE => {
                if body.first() != Some(&0x10) {
                    self.remember(&p); // latency-only updates are periodic noise
                }
                self.players.extend(added_players(body));
                Live::Forward(p)
            }
            P::PLAYER_INFO_REMOVE => {
                for _ in 0..r.varint().unwrap_or(0).max(0) {
                    let Ok(uuid) = r.uuid() else { break };
                    self.players.remove(&uuid);
                }
                self.remember(&p);
                Live::Forward(p)
            }
            P::SET_OBJECTIVE
            | P::SET_DISPLAY_OBJECTIVE
            | P::SET_SCORE
            | P::RESET_SCORE
            | P::SET_PLAYER_TEAM
            | P::BOSS_EVENT
            | P::MAP_ITEM_DATA
            | P::CHUNKS_BIOMES => {
                self.remember(&p);
                Live::Forward(p)
            }

            // ---- world state: last one wins
            P::CHANGE_DIFFICULTY
            | P::SERVER_DATA
            | P::SET_SIMULATION_DISTANCE
            | P::TICKING_STATE
            | P::TICKING_STEP
            | P::SET_DEFAULT_SPAWN_POSITION
            | P::SET_TIME
            | P::GAME_RULE_VALUES => {
                self.singles.insert(id, p.clone());
                Live::Forward(p)
            }
            P::INITIALIZE_BORDER => {
                self.border = vec![p.clone()];
                Live::Forward(p)
            }
            P::SET_BORDER_CENTER
            | P::SET_BORDER_LERP_SIZE
            | P::SET_BORDER_SIZE
            | P::SET_BORDER_WARNING_DELAY
            | P::SET_BORDER_WARNING_DISTANCE => {
                self.border.push(p.clone());
                Live::Forward(p)
            }
            P::UPDATE_TAGS => {
                self.tags.push(p.clone());
                Live::Forward(p)
            }
            P::GAME_EVENT => {
                let slot = match body.first().copied() {
                    Some(GE::START_RAINING | GE::STOP_RAINING) => 0,
                    Some(GE::RAIN_LEVEL_CHANGE) => 1,
                    Some(GE::THUNDER_LEVEL_CHANGE) => 2,
                    _ => return Live::Drop, // game mode, credits, demo, elder guardian... are about the subject
                };
                self.weather[slot] = Some(p.clone());
                Live::Forward(p)
            }
            P::WAYPOINT => {
                self.track_waypoint(&p);
                Live::Forward(p)
            }

            // ---- effects: live only
            P::SYSTEM_CHAT if body.last() == Some(&1) => Live::Drop, // action bar text meant for the subject
            P::SYSTEM_CHAT
            | P::DISGUISED_CHAT
            | P::SOUND
            | P::SOUND_ENTITY
            | P::STOP_SOUND
            | P::LEVEL_PARTICLES
            | P::LEVEL_EVENT
            | P::EXPLODE
            | P::BLOCK_EVENT
            | P::BLOCK_DESTRUCTION
            | P::ANIMATE
            | P::SWING_ANIMATION
            | P::HURT_ANIMATION
            | P::DAMAGE_EVENT
            | P::ENTITY_EVENT
            | P::TAKE_ITEM_ENTITY
            | P::PROJECTILE_POWER
            | P::ADD_TRANSIENT_BLOCK => Live::Forward(p),

            // Everything else concerns the subject's own player, UI, inventory or connection.
            _ => Live::Drop,
        }
    }

    /// Tell the map what the current dimension looks like (its height, its biomes), from the
    /// registries the server sent.
    fn describe_dimension(&mut self, dimension_type: i32) {
        use spectators_atlas::registry;
        let bodies = || self.config.iter().filter(|p| p.id() == C::REGISTRY_DATA).map(|p| p.body());
        let biomes = bodies().find_map(registry::biomes).unwrap_or_default();
        let types = bodies().find_map(registry::dimension_types).unwrap_or_default();
        let info = usize::try_from(dimension_type)
            .ok()
            .and_then(|i| types.get(i))
            .and_then(|(name, info)| info.or_else(|| registry::vanilla_dimension(name)));
        let info = info.or_else(|| registry::vanilla_dimension(&self.dimension)).or_else(|| registry::vanilla_dimension("overworld"));
        self.dim_info = info;
        if let Some(info) = info {
            self.terrain.describe(&self.dimension, info, biomes);
        }
    }

    /// Keep the latest state of each locator-bar waypoint, stored as a TRACK (op is the first byte).
    fn track_waypoint(&mut self, p: &Pkt) {
        let body = p.body();
        let mut r = Reader::new(body);
        let Ok(op) = r.varint() else { return };
        let start = r.pos;
        let id_ok = match r.bool() {
            Ok(true) => r.uuid().is_ok(),
            Ok(false) => r.string().is_ok(),
            Err(_) => false,
        };
        if !id_ok {
            return;
        }
        let key = body[start..r.pos].to_vec();
        if op == waypoint::UNTRACK {
            self.waypoints.remove(&key);
        } else if body.first().is_some_and(|b| *b < 0x80) {
            let mut b = BytesMut::from(&p.raw[..]);
            b[p.raw.len() - body.len()] = waypoint::TRACK as u8;
            self.waypoints.insert(key, Packet::new(b.freeze()));
        }
    }

    /// Every entity the subject sees, where it is now. A rider is wherever its vehicle is: only
    /// the vehicle gets move packets.
    pub fn sightings(&self) -> Vec<Sighting> {
        let mut vehicles = HashMap::new();
        for (vehicle, p) in &self.passengers {
            let mut r = Reader::new(p.body());
            let riders = r.varint().and_then(|_| r.varint()).unwrap_or(0);
            for _ in 0..riders.max(0) {
                let Ok(rider) = r.varint() else { break };
                vehicles.insert(rider, *vehicle);
            }
        }
        let place = |id: &i32, e: &Entity| vehicles.get(id).and_then(|v| self.entities.get(v)).map_or(e.at, |v| v.at);
        self.entities
            .iter()
            .filter(|(_, e)| e.kind >= 0)
            .map(|(id, e)| Sighting { uuid: e.uuid, kind: e.kind, name: self.players.get(&e.uuid).cloned(), at: place(id, e) })
            .collect()
    }

    pub fn mark_ready(&mut self) -> bool {
        self.terrain.end_replay();
        self.ready = self.login.is_some() && self.subject.is_some();
        self.ready
    }

    /// Everything a spectator needs to see the world right now, except terrain (streamed to each
    /// spectator around them) and the welcome UI.
    pub fn snapshot(&self, who: &Identity, positions: Option<&Positions>, view_distance: i32) -> Vec<Pkt> {
        let subject = self.subject.as_ref().expect("a ready world has a subject");
        let mut out: Vec<Pkt> = Vec::with_capacity(self.entities.len() * 4 + 256);

        // the server's own login, with the spectator's entity id (the first field)
        let login = self.login.as_ref().expect("a ready world has a login");
        let off = login.len() - split_id(login).expect("cached login has a packet id").1.len();
        let mut b = BytesMut::from(&login[..]);
        b[off..off + 4].copy_from_slice(&who.entity_id.to_be_bytes());
        out.push(Packet::new(b.freeze()));
        out.extend(self.respawn.iter().cloned());
        out.push(who.tab_entry(3));
        out.push(pk::game_mode(3));
        out.push(pk::abilities(true));
        out.push(pk::chunk_cache_radius(view_distance));
        out.extend(self.singles.values().cloned());
        out.extend(self.border.iter().cloned());
        out.extend(self.weather.iter().flatten().cloned());
        out.extend(self.tags.iter().cloned());
        out.extend(self.history.iter().cloned());

        let pose = positions.and_then(|p| p.subject).or(self.pose).unwrap_or_default();
        let cam = pose.behind();
        out.push(pk::player_position(1, cam.x, cam.y, cam.z, cam.yaw, cam.pitch));

        // entities where the subject sees them now
        for (id, e) in &self.entities {
            let now = positions.and_then(|p| p.entities.get(id));
            if positions.is_some() && now.is_none() {
                continue; // the subject no longer tracks it
            }
            out.push(now.map_or_else(|| e.spawn.clone(), |(pose, _)| spawn_at(&e.spawn, pose)));
            out.extend(e.extras.iter().cloned());
            if let Some((p, head)) = now {
                out.push(pk::teleport_entity(*id, p.x, p.y, p.z, p.yaw, p.pitch, p.on_ground));
                out.push(pk::rotate_head(*id, *head));
            }
        }
        out.extend(self.passengers.values().cloned());
        out.extend(self.links.values().cloned());

        out.extend(self.subject_entity(pose, subject));
        out.extend(self.waypoints.values().cloned());
        out.push(pk::waypoint(waypoint::TRACK, subject.uuid, Some(MARKER_COLOR), Some(pose.block())));
        out.push(pk::chunks_load_start());
        out
    }

    /// Packets that (re)create the subject as a player entity.
    pub fn subject_entity(&self, pose: Pose, s: &Subject) -> Vec<Pkt> {
        let mut v = vec![pk::add_entity(s.entity_id, s.uuid, entity_type::PLAYER, pose.x, pose.y, pose.z, pose.pitch, pose.yaw)];
        v.extend(self.subject_extras.iter().cloned());
        v.extend(self.subject_equipment());
        v.push(pk::teleport_entity(s.entity_id, pose.x, pose.y, pose.z, pose.yaw, pose.pitch, pose.on_ground));
        v.push(pk::rotate_head(s.entity_id, pose.yaw));
        v
    }
    pub fn subject_equipment(&self) -> Option<Pkt> {
        let slots: Vec<(u8, Bytes)> = self.equipment.as_ref()?.iter().enumerate().map(|(i, b)| (i as u8, b.clone())).collect();
        pk::set_equipment(self.subject_id(), &slots)
    }
}

/// The players a `player_info_update` adds to the tab list: profile id and name.
fn added_players(body: &[u8]) -> Vec<(u128, String)> {
    let mut r = Reader::new(body);
    let mut out = Vec::new();
    let (Ok(actions), Ok(count)) = (r.u8(), r.varint()) else { return out };
    if actions & 0x01 == 0 {
        return out;
    }
    // Each entry holds the fields of every action in the packet, in the actions' order.
    let entry = |r: &mut Reader| -> Result<(u128, String), crate::protocol::codec::Truncated> {
        let (uuid, name) = (r.uuid()?, r.string()?);
        for _ in 0..r.varint()? {
            r.string()?; // a profile property
            r.string()?; // and its value
            if r.bool()? {
                r.string()?; // its signature
            }
        }
        if actions & 0x02 != 0 && r.bool()? {
            r.take(16 + 8)?; // chat session id, key expiry
            r.byte_array()?; // public key
            r.byte_array()?; // and its signature
        }
        if actions & 0x04 != 0 {
            r.varint()?; // game mode
        }
        if actions & 0x08 != 0 {
            r.bool()?; // listed
        }
        if actions & 0x10 != 0 {
            r.varint()?; // latency
        }
        if actions & 0x20 != 0 && r.bool()? {
            r.skip_nbt()?; // display name
        }
        if actions & 0x40 != 0 {
            r.varint()?; // list order
        }
        if actions & 0x80 != 0 {
            r.bool()?; // hat
        }
        Ok((uuid, name))
    };
    for _ in 0..count.max(0) {
        match entry(&mut r) {
            Ok(player) => out.push(player),
            Err(_) => break,
        }
    }
    out
}

struct LoginInfo {
    dimension_type: i32,
    dimension: String,
    seed: i64,
}

fn parse_login(body: &[u8]) -> Option<LoginInfo> {
    let mut r = Reader::new(body);
    r.i32().ok()?; // entity id
    r.bool().ok()?; // hardcore
    for _ in 0..r.varint().ok()? {
        r.string().ok()?; // levels
    }
    for _ in 0..3 {
        r.varint().ok()?; // max players, view distance, simulation distance
    }
    r.take(3).ok()?; // reduced debug info, death screen, limited crafting
    let dimension_type = r.varint().ok()?;
    let dimension = r.string().ok()?;
    let seed = r.i64().ok()?;
    Some(LoginInfo { dimension_type, dimension, seed })
}

/// Copy an add_entity packet with its position replaced, so the entity appears where it is now.
fn spawn_at(spawn: &Pkt, pose: &Pose) -> Pkt {
    let mut r = Reader::new(&spawn.raw);
    let parsed = r.varint().and(r.varint()).and(r.uuid().map(|_| 0)).and(r.varint());
    let off = r.pos;
    if parsed.is_err() || spawn.raw.len() < off + 24 {
        return spawn.clone();
    }
    let mut b = BytesMut::from(&spawn.raw[..]);
    for (i, v) in [pose.x, pose.y, pose.z].iter().enumerate() {
        b[off + i * 8..off + i * 8 + 8].copy_from_slice(&v.to_be_bytes());
    }
    Packet::new(b.freeze())
}

/// The subject's boss bar is their name; the bar is their health.
pub fn health_bar(health: f32) -> (f32, pk::BossColor) {
    let hp = if health > 0.0 { health.clamp(0.0, 20.0) } else { 20.0 };
    let color = match hp {
        h if h > 12.0 => pk::BossColor::Green,
        h if h > 6.0 => pk::BossColor::Yellow,
        _ => pk::BossColor::Red,
    };
    (hp / 20.0, color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::codec::{packet, WireWrite};
    use crate::protocol::crypto::Property;
    use crate::protocol::Text;
    use bytes::BufMut;

    fn world() -> World {
        World::new(Terrain::new(std::path::Path::new("."), None, None))
    }
    fn at(w: &World, uuid: u128) -> Option<[f64; 3]> {
        w.sightings().into_iter().find(|s| s.uuid == uuid).map(|s| s.at)
    }

    #[test]
    fn entities_are_followed_through_their_moves() {
        let mut w = world();
        w.apply_play(pk::add_entity(7, 70, entity_type::PLAYER, 10.0, 64.0, -4.0, 0.0, 0.0));
        w.apply_play(pk::add_entity(8, 80, entity_type::ITEM_DISPLAY, 0.0, 70.0, 0.0, 0.0, 0.0));
        // a move in one go: on the ground (bit 0), no steps
        let mut step = packet(P::MOVE_ENTITY_POS);
        step.put_varint(7);
        step.put_varint(1);
        [6144, 0, -1024].into_iter().for_each(|d| step.put_i16(d)); // in 1/4096ths: +1.5, 0, -0.25
        w.apply_play(Packet::new(step.freeze()));
        assert_eq!(at(&w, 70), Some([11.5, 64.0, -4.25]));
        // a move in two timed steps, each from where the one before ends, with a rotation after
        let mut steps = packet(P::MOVE_ENTITY_POS_ROT);
        steps.put_varint(7);
        steps.put_varint(2 << 1);
        for (ticks, delta) in [(1, [4096, 2048, 0]), (2, [-2048, 0, 1024])] {
            steps.put_varint(ticks);
            delta.into_iter().for_each(|d| steps.put_i16(d));
        }
        steps.put_slice(&[64, 0]);
        w.apply_play(Packet::new(steps.freeze()));
        assert_eq!(at(&w, 70), Some([12.0, 64.5, -4.0]));
        w.apply_play(pk::teleport_entity(7, 11.5, 64.0, -4.25, 0.0, 0.0, true));
        w.apply_play(pk::teleport_entity(8, 100.0, 65.0, 200.0, 0.0, 0.0, true));
        assert_eq!(at(&w, 80), Some([100.0, 65.0, 200.0]));

        // a position sync comes as timed steps, and the last is where the entity ends up
        let sync = |entity: i32, kind: i32, steps: &[[f64; 3]]| {
            let mut b = packet(P::ENTITY_POSITION_SYNC);
            b.put_varint(entity);
            b.put_varint(kind);
            if kind == 1 {
                b.put_varint(steps.len() as i32);
            }
            for (i, s) in steps.iter().enumerate() {
                s.iter().for_each(|v| b.put_f64(*v));
                if kind == 1 {
                    b.put_varint(i as i32 + 1);
                }
            }
            b.put_f32(90.0);
            b.put_f32(0.0);
            b.put_bool(true);
            Packet::new(b.freeze())
        };
        w.apply_play(sync(7, 1, &[[20.25, 64.0, -8.0], [21.5, 64.5, -9.75]]));
        assert_eq!(at(&w, 70), Some([21.5, 64.5, -9.75]));
        w.apply_play(sync(7, 0, &[[11.5, 64.0, -4.25]]));
        assert_eq!(at(&w, 70), Some([11.5, 64.0, -4.25]));
        w.apply_play(sync(7, 1, &[]));
        w.apply_play(sync(7, 9, &[[1.0, 2.0, 3.0]]));
        assert_eq!(at(&w, 70), Some([11.5, 64.0, -4.25]), "a sync that says nowhere moves nothing");

        // a rider gets no moves of its own: it is where its vehicle is
        let mut ride = packet(P::SET_PASSENGERS);
        [8, 1, 7].into_iter().for_each(|v| ride.put_varint(v));
        w.apply_play(Packet::new(ride.freeze()));
        assert_eq!(at(&w, 70), Some([100.0, 65.0, 200.0]));
        w.apply_play(pk::remove_entities(&[8]));
        assert_eq!((at(&w, 70), at(&w, 80)), (Some([11.5, 64.0, -4.25]), None));
    }

    #[test]
    fn players_are_named_from_the_tab_list() {
        let mut w = world();
        let name = |w: &World| w.sightings().first().and_then(|s| s.name.clone());
        w.apply_play(pk::add_entity(7, 70, entity_type::PLAYER, 0.0, 64.0, 0.0, 0.0, 0.0));
        assert_eq!(name(&w), None);
        // two entries, each with every field an entry can have before the next one starts
        let skin = Property { name: "textures".into(), value: "e30=".into(), signature: Some("c2ln".into()) };
        let mut b = packet(P::PLAYER_INFO_UPDATE);
        b.put_u8(0xff);
        b.put_varint(2);
        for (uuid, player) in [(60, "someone"), (70, "visitor")] {
            b.put_uuid(uuid);
            b.put_string(player);
            b.put_varint(1);
            b.put_string(&skin.name);
            b.put_string(&skin.value);
            b.put_bool(true);
            b.put_string(skin.signature.as_deref().unwrap());
            b.put_bool(true); // a chat session
            b.put_uuid(1);
            b.put_i64(0);
            b.put_byte_array(&[1, 2, 3]);
            b.put_byte_array(&[4, 5]);
            b.put_varint(0);
            b.put_bool(true);
            b.put_varint(42);
            b.put_bool(true);
            Text::new(player).color("gold").write(&mut b);
            b.put_varint(0);
            b.put_bool(true);
        }
        w.apply_play(Packet::new(b.freeze()));
        assert_eq!(name(&w).as_deref(), Some("visitor"));
        // the packet spectators themselves are listed with
        w.apply_play(pk::player_info_add(70, "renamed", &[skin], 0, &Text::new("renamed")));
        assert_eq!(name(&w).as_deref(), Some("renamed"));
        w.apply_play(pk::player_info_remove(&[70]));
        assert_eq!(name(&w), None);
    }
}
