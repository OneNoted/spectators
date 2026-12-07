//! Shared state between the feed (the subject's packets) and every spectator session.

use crate::access::{Access, Standing};
use crate::config::Config;
use crate::containers::{Container, Containers};
use crate::lobby::Saved;
use crate::protocol::crypto::ServerKey;
use crate::protocol::ids::{PROTOCOL, VERSION_NAME};
use crate::protocol::packets::{self as pk, waypoint};
use crate::protocol::{codec::parse_uuid, Pkt, Text};
use crate::session::Identity;
use crate::space::{PlayerSpace, Players, Space};
use crate::terrain::{Ingest, Terrain};
use crate::world::{health_bar, Live, Pose, Positions, Status, Subject, World, MARKER_COLOR};
use anyhow::{bail, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use spectators_archive::Archive;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot};

pub const BOSS_BAR: u128 = 0x5bec7a70_0000_4000_8000_000000000001;

/// Live events for spectators in the subject's world.
#[derive(Clone)]
pub enum WorldEvent {
    Packet(Pkt),
    /// A packet about the subject's own player: where it stands, what it wears, its arm, the block
    /// it is breaking. Its spectators get it like any other; spectators of another subject in the
    /// same world show this one with it, while their own subject doesn't see it.
    Subject(Pkt),
    Chunk(i32, i32),
    Patch(i32, i32, Pkt),
    /// The subject unloaded this chunk; spectators keep it, as archived terrain.
    Forgot(i32, i32),
    Respawned {
        dimension_changed: bool,
    },
    /// the subject's new pose after a respawn: re-place spectators
    Relocate(Pose),
    Inventory,
    Status,
}

/// Events for every spectator.
#[derive(Clone)]
pub enum Notice {
    WorldReady(usize),
    WorldGone(usize),
    Chat(Pkt),
    AccessRequest { name: String },
    Decision { name: String, approved: bool },
    Kick { name: String, reason: String },
}

pub struct Join {
    pub snapshot: Vec<Pkt>,
    pub events: broadcast::Receiver<WorldEvent>,
    pub in_bundle: bool,
    pub subject: Subject,
}

enum Request {
    Join { who: Identity, generation: u64, reply: oneshot::Sender<Option<Join>> },
    Positions { reply: oneshot::Sender<Positions> },
}

pub struct Member {
    pub name: String,
    pub profile: u128,
    pub standing: Standing,
}

struct Dig {
    pos: (i32, i32, i32),
    start: Instant,
    millis: f64,
    stage: i32,
}

pub struct Settings {
    pub view_distance: i32,
    pub max_spectators: usize,
    pub online_mode: bool,
    hide_watcher_names: bool,
    public_subject_name: Option<String>,
    pub session_server: String,
}

/// How many connections may be logging in at once.
const ADMISSIONS: usize = 32;

pub struct Hub {
    pub settings: Settings,
    pub access: Access,
    key: OnceLock<ServerKey>,
    pub feeds: Vec<Arc<Feed>>,
    pub notice_tx: broadcast::Sender<Notice>,
    next_entity: AtomicI32,
    pub members: Mutex<BTreeMap<u64, Member>>,
    pub lobby: PlayerSpace,
    pub waiting: PlayerSpace,
    /// One permit per connection that is still logging in.
    pub admission: Arc<tokio::sync::Semaphore>,
    pub verifications: Arc<tokio::sync::Semaphore>,
    /// What the subjects found in the containers they opened.
    pub containers: Arc<Containers>,
    pub saved: Arc<Mutex<Option<Saved>>>,
    archive: Option<Arc<Archive>>,
    favicon: String,
}

pub struct Feed {
    pub id: usize,
    pub name: Option<String>,
    pub world: Space<World, WorldEvent>,
    pub watchers: PlayerSpace,
    notice_tx: broadcast::Sender<Notice>,
    feed_tx: Mutex<Option<mpsc::UnboundedSender<Bytes>>>,
    requests: Mutex<HashMap<u64, Request>>,
    next_request: AtomicU64,
    pub offline_since: Mutex<Instant>,
    /// The lobby's map of where the subject is (or was last seen).
    pub map: Mutex<Option<Arc<crate::lobby::maps::Picture>>>,
    dig: Mutex<Option<Dig>>,
    relocate: AtomicBool,
    view_distance: i32,
    saved: Arc<Mutex<Option<Saved>>>,
    data_dir: std::path::PathBuf,
    containers: Arc<Containers>,
}

impl Hub {
    /// `archive` keeps every chunk for good; `index` is the map's ear on what gets stored.
    pub fn new(cfg: &Config, archive: Option<Arc<Archive>>, index: Option<std::sync::mpsc::Sender<Ingest>>) -> Self {
        let saved = Arc::new(Mutex::new(Saved::load(&cfg.data_dir)));
        let notice_tx = broadcast::channel(256).0;
        let shared = crate::terrain::SharedChunks::default();
        let containers = Arc::new(Containers::load(&cfg.data_dir));
        let feeds = (0..cfg.feeds.len().max(1))
            .map(|id| {
                let config = cfg.feeds.get(id);
                let world_id = config.and_then(|f| f.world.clone()).or_else(|| cfg.archive.world_id.clone());
                let terrain =
                    Terrain::new(&cfg.data_dir, archive.clone(), index.clone()).with_world_id(world_id).sharing(shared.clone(), id == 0);
                Arc::new(Feed {
                    id,
                    name: config.map(|f| f.name.clone()),
                    view_distance: cfg.view_distance,
                    saved: saved.clone(),
                    data_dir: cfg.data_dir.clone(),
                    containers: containers.clone(),
                    notice_tx: notice_tx.clone(),
                    world: Space::new(World::new(terrain), 1 << 16),
                    feed_tx: Mutex::new(None),
                    requests: Mutex::new(HashMap::new()),
                    next_request: AtomicU64::new(1),
                    watchers: Space::new(Players::new(3), 4096),
                    offline_since: Mutex::new(Instant::now()),
                    map: Mutex::new(None),
                    dig: Mutex::new(None),
                    relocate: AtomicBool::new(false),
                })
            })
            .collect();
        Hub {
            settings: Settings {
                view_distance: cfg.view_distance,
                max_spectators: cfg.max_spectators,
                online_mode: cfg.online_mode,
                hide_watcher_names: cfg.hide_watcher_names,
                public_subject_name: cfg.public_subject_name.clone(),
                session_server: cfg.session_server.clone(),
            },
            access: Access::load(cfg.access.clone(), &cfg.data_dir),
            key: OnceLock::new(),
            feeds,
            notice_tx,
            next_entity: AtomicI32::new(2_000_000_000),
            members: Mutex::new(BTreeMap::new()),
            lobby: Space::new(Players::new(2), 4096),
            waiting: Space::new(Players::new(2), 4096),
            admission: Arc::new(tokio::sync::Semaphore::new(ADMISSIONS)),
            verifications: Arc::new(tokio::sync::Semaphore::new(4)),
            containers,
            saved,
            archive,
            favicon: format!("data:image/png;base64,{}", STANDARD.encode(include_bytes!("../assets/server-icon.png"))),
        }
    }

    pub fn server_key(&self) -> &ServerKey {
        self.key.get_or_init(|| ServerKey::generate().expect("RSA key generation"))
    }
    pub fn new_entity_id(&self) -> i32 {
        self.next_entity.fetch_add(1, Ordering::Relaxed)
    }
}

impl Feed {
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.subject_name())
    }
    pub fn world_ready(&self) -> bool {
        self.world.state().ready
    }
    /// Who's being watched (or was, last time).
    pub fn subject_name(&self) -> String {
        if let Some(s) = &self.world.state().subject {
            return s.username.clone();
        }
        self.saved.lock().unwrap().as_ref().map_or_else(|| "someone".into(), |s| s.subject.clone())
    }
    pub fn subject_uuid(&self) -> Option<u128> {
        self.world.state().subject.as_ref().map(|s| s.uuid).or_else(|| self.saved.lock().unwrap().as_ref().map(|s| s.subject_uuid))
    }

    fn send_feed(&self, kind: u8, payload: &[u8]) -> bool {
        let mut f = Vec::with_capacity(payload.len() + 5);
        f.extend_from_slice(&(payload.len() as u32 + 1).to_be_bytes());
        f.push(kind);
        f.extend_from_slice(payload);
        self.feed_tx.lock().unwrap().as_ref().is_some_and(|tx| tx.send(Bytes::from(f)).is_ok())
    }
    fn request(&self, r: Request) -> Option<u64> {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        self.requests.lock().unwrap().insert(id, r);
        if self.send_feed(crate::feed::REQUEST_POSITIONS, format!("{{\"req\":{id}}}").as_bytes()) {
            Some(id)
        } else {
            self.requests.lock().unwrap().remove(&id);
            None
        }
    }

    /// Join the subject's world. The snapshot is taken in feed order, together with the subject's own
    /// view of where every entity is, so nothing is missed or applied twice.
    pub async fn join_world(&self, who: Identity, generation: u64) -> Option<Join> {
        if !self.world_ready() {
            return None;
        }
        let (reply, rx) = oneshot::channel();
        if let Some(id) = self.request(Request::Join { who: who.clone(), generation, reply }) {
            if let Ok(Ok(join)) = tokio::time::timeout(Duration::from_secs(4), rx).await {
                return join;
            }
            self.requests.lock().unwrap().remove(&id);
        }
        self.join_snapshot(&who, generation, None)
    }
    fn join_snapshot(&self, who: &Identity, generation: u64, positions: Option<&Positions>) -> Option<Join> {
        // Snapshot and subscribe under the world lock: the feed broadcasts under the same lock,
        // so the hand-over has no gap and no overlap.
        let w = self.world.state();
        (w.ready && w.generation == generation).then(|| Join {
            snapshot: w.snapshot(who, positions, self.view_distance),
            events: self.world.events.subscribe(),
            in_bundle: w.in_bundle,
            subject: w.subject.clone().expect("ready implies a subject"),
        })
    }
    /// Where everything is right now, as the subject sees it.
    pub async fn positions(&self) -> Option<Positions> {
        let (reply, rx) = oneshot::channel();
        let id = self.request(Request::Positions { reply })?;
        match tokio::time::timeout(Duration::from_secs(3), rx).await {
            Ok(Ok(p)) => Some(p),
            _ => {
                self.requests.lock().unwrap().remove(&id);
                None
            }
        }
    }

    // ------------------------------------------------------------ feed

    pub fn on_feed_connected(&self, tx: mpsc::UnboundedSender<Bytes>) {
        *self.feed_tx.lock().unwrap() = Some(tx);
    }
    pub fn on_feed_lost(&self, reason: &str) {
        *self.feed_tx.lock().unwrap() = None;
        self.on_subject_offline(reason);
    }
    pub fn on_subject_offline(&self, reason: &str) {
        self.requests.lock().unwrap().clear();
        *self.dig.lock().unwrap() = None;
        let mut w = self.world.state();
        let was_ready = w.ready;
        w.reset();
        drop(w);
        if was_ready {
            self.world_gone(reason);
        }
    }
    fn world_gone(&self, reason: &str) {
        *self.offline_since.lock().unwrap() = Instant::now();
        tracing::info!("the subject went away: {reason}");
        let _ = self.notice_tx.send(Notice::WorldGone(self.id));
    }
    pub fn on_hello(&self, v: &serde_json::Value) {
        let mut w = self.world.state();
        let was_ready = w.ready;
        w.reset();
        w.subject = Some(Subject {
            username: v["username"].as_str().unwrap_or("someone").to_string(),
            uuid: v["uuid"].as_str().and_then(parse_uuid).unwrap_or(0),
            entity_id: v["entityId"].as_i64().unwrap_or(-1) as i32,
        });
        drop(w);
        if was_ready {
            self.world_gone("reconnected");
        }
    }
    pub fn on_config(&self, raw: Bytes) {
        if self.world.state().apply_config(raw) {
            self.world_gone("the server is reconfiguring it");
        }
    }
    pub fn on_play(&self, raw: Bytes) {
        let packet = crate::protocol::Packet::new(raw);
        // Chunk compression is paid once on the feed task, outside the snapshot lock.
        if packet.raw.first() == Some(&(crate::protocol::ids::play::LEVEL_CHUNK_WITH_LIGHT as u8)) && packet.raw.len() >= 9 {
            packet.framed();
        }
        let mut w = self.world.state();
        let ready = w.ready;
        let send = |e: WorldEvent| {
            if ready {
                let _ = self.world.events.send(e);
            }
        };
        match w.apply_play(packet) {
            Live::Drop => {}
            Live::Forward(p) if about_entity(&p, w.subject_id()) => send(WorldEvent::Subject(p)),
            Live::Forward(p) => send(WorldEvent::Packet(p)),
            Live::Chunk(x, z) => send(WorldEvent::Chunk(x, z)),
            Live::Patch(x, z, p) => {
                self.containers_changed(&w, &p);
                send(WorldEvent::Patch(x, z, p));
            }
            Live::Forgot(x, z) => send(WorldEvent::Forgot(x, z)),
            Live::Respawn { packets, dimension_changed } => {
                packets.into_iter().for_each(|p| send(WorldEvent::Packet(p)));
                send(WorldEvent::Respawned { dimension_changed });
                self.relocate.store(true, Ordering::Relaxed);
            }
            Live::Reconfigure => {
                w.ready = false;
                drop(w);
                if ready {
                    self.world_gone("the server is reconfiguring it");
                }
            }
        }
    }
    pub fn on_history_done(&self) {
        let mut w = self.world.state();
        if !w.mark_ready() {
            return;
        }
        let subject = w.subject.clone().expect("ready implies a subject");
        let saved = Saved {
            config: w.config.iter().map(|p| p.raw.clone()).collect(),
            subject: subject.username.clone(),
            subject_uuid: subject.uuid,
        };
        drop(w);
        let mut cache = self.saved.lock().unwrap();
        if let Err(e) = saved.save(&self.data_dir) {
            tracing::warn!("couldn't save the lobby's registries: {e}");
        }
        *cache = Some(saved);
        drop(cache);
        tracing::info!("watching {}", subject.username);
        let _ = self.notice_tx.send(Notice::WorldReady(self.id));
    }
    /// The packets that follow were received by the subject at this time (unix milliseconds).
    pub fn on_time(&self, millis: u64) {
        self.world.state().terrain.set_time(millis);
    }
    pub fn on_pose(&self, pose: Pose) {
        let mut w = self.world.state();
        w.pose = Some(pose);
        if !w.ready {
            return;
        }
        let Some(s) = w.subject.as_ref() else { return };
        let uuid = s.uuid;
        let send = |e: WorldEvent| drop(self.world.events.send(e));
        let relocated = self.relocate.swap(false, Ordering::Relaxed);
        if relocated {
            w.subject_entity(pose, s).into_iter().for_each(|p| send(WorldEvent::Subject(p)));
            send(WorldEvent::Relocate(pose));
        }
        send(WorldEvent::Subject(pose.teleport(s.entity_id)));
        send(WorldEvent::Subject(pk::rotate_head(s.entity_id, pose.yaw)));
        let block = pose.block();
        if relocated || w.marker != Some(block) {
            let op = if relocated || w.marker.is_none() { waypoint::TRACK } else { waypoint::UPDATE };
            w.marker = Some(block);
            send(WorldEvent::Packet(pk::waypoint(op, uuid, Some(MARKER_COLOR), Some(block))));
        }
    }
    pub fn on_status(&self, s: Status) {
        let mut w = self.world.state();
        let health_changed = w.status.as_ref().is_none_or(|o| (o.health * 2.0).round() != (s.health * 2.0).round());
        let health = s.health;
        // Older taps only resend POSE after movement. Their status still locates a
        // stationary subject when the spectator server reconnects.
        w.pose.get_or_insert_with(|| Pose { x: s.x, y: s.y, z: s.z, ..Default::default() });
        w.status = Some(s);
        if !w.ready {
            return;
        }
        let _ = self.world.events.send(WorldEvent::Status);
        if health_changed {
            let (progress, color) = health_bar(health);
            let _ = self.world.events.send(WorldEvent::Packet(pk::boss_progress(BOSS_BAR, progress)));
            let _ = self.world.events.send(WorldEvent::Packet(pk::boss_style(BOSS_BAR, color)));
        }
    }
    pub fn on_chat(&self, v: &serde_json::Value) {
        if self.world_ready() {
            let p = pk::system_chat_json(&v["json"], v["plain"].as_str().unwrap_or_default());
            let _ = self.world.events.send(WorldEvent::Packet(p));
        }
    }
    pub fn on_swing(&self) {
        let w = self.world.state();
        if w.ready {
            let _ = self.world.events.send(WorldEvent::Subject(pk::animate(w.subject_id(), 0)));
        }
    }
    pub fn on_dig(&self, v: &serde_json::Value) {
        let mut dig = self.dig.lock().unwrap();
        let w = self.world.state();
        if let Some(old) = dig.take().filter(|_| w.ready) {
            let (x, y, z) = old.pos;
            let _ = self.world.events.send(WorldEvent::Subject(pk::block_destruction(w.subject_id(), x, y, z, 10)));
        }
        if v.get("end").is_none() {
            let at = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
            *dig = Some(Dig {
                pos: (at("x"), at("y"), at("z")),
                start: Instant::now(),
                millis: v["ms"].as_f64().unwrap_or(1000.0).max(50.0),
                stage: -1,
            });
        }
    }
    pub fn on_equipment(&self, v: &serde_json::Value) {
        let Some(slots) = hex_list(&v["slots"]).filter(|s| s.len() == 6) else { return };
        let mut w = self.world.state();
        w.equipment = Some(slots);
        if let Some(p) = w.subject_equipment().filter(|_| w.ready) {
            let _ = self.world.events.send(WorldEvent::Subject(p));
        }
    }
    pub fn on_inventory(&self, v: &serde_json::Value) {
        let Some(slots) = hex_list(&v["slots"]) else { return };
        let mut w = self.world.state();
        w.inventory = Some(slots);
        if w.ready {
            let _ = self.world.events.send(WorldEvent::Inventory);
        }
    }
    /// The subject opened a container: the tap says which block it was and what is inside.
    pub fn on_container(&self, v: &serde_json::Value) {
        let label = self.label(); // takes the world lock itself
        let w = self.world.state();
        let (Some(world), Some(subject)) = (w.terrain.world(), w.subject.as_ref()) else { return };
        let dimension = spectators_archive::sanitize(&w.dimension);
        let Some(c) = Container::from_frame(v, world, &dimension, &label, &subject.username, crate::terrain::unix_millis()) else {
            tracing::debug!("a container frame that doesn't read: {v}");
            return;
        };
        drop(w);
        self.containers.record(c);
    }
    /// A container that is no longer where it was seen is forgotten.
    fn containers_changed(&self, w: &World, p: &Pkt) {
        use crate::protocol::ids::play as P;
        if !matches!(p.id(), P::BLOCK_UPDATE | P::SECTION_BLOCKS_UPDATE) || self.containers.is_empty() {
            return;
        }
        let Some(world) = w.terrain.world() else { return };
        let (dimension, time, blocks) =
            (spectators_archive::sanitize(&w.dimension), w.terrain.now(), spectators_atlas::blocks::Blocks::get());
        let one = |p: &Pkt| {
            let mut r = crate::protocol::codec::Reader::new(p.body());
            let (Ok(v), Ok(state)) = (r.i64(), r.varint()) else { return };
            let at = [(v >> 38) as i32, ((v << 52) >> 52) as i32, ((v << 26) >> 38) as i32];
            self.containers.block_changed(world, &dimension, at, blocks.name(blocks.block_of(state as u32)), time);
        };
        match p.id() {
            P::BLOCK_UPDATE => one(p),
            _ => crate::terrain::split_section(p).unwrap_or_default().iter().for_each(one),
        }
    }
    pub fn on_positions(&self, v: &serde_json::Value) {
        let id = v["req"].as_u64().unwrap_or(0);
        let Some(request) = self.requests.lock().unwrap().remove(&id) else { return };
        let positions = parse_positions(v);
        match request {
            Request::Positions { reply } => drop(reply.send(positions)),
            Request::Join { who, generation, reply } => drop(reply.send(self.join_snapshot(&who, generation, Some(&positions)))),
        }
    }

    /// Housekeeping: the subject's block-breaking animation (10x a second), telling the map of
    /// changed chunks (twice a second), and archiving the updates of loaded chunks (every minute).
    pub async fn ticker(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut n = 0u64;
        loop {
            tick.tick().await;
            n += 1;
            self.tick_dig();
            // twice a second the map hears of the chunks whose blocks changed
            if n.is_multiple_of(5) {
                self.world.state().terrain.tell_changes();
            }
            if n.is_multiple_of(600) {
                let w = self.world.state();
                w.terrain.checkpoint();
                if n.is_multiple_of(6000) {
                    w.terrain.still_seen();
                }
            }
        }
    }
    fn tick_dig(&self) {
        let mut dig = self.dig.lock().unwrap();
        let Some(d) = dig.as_mut() else { return };
        let stage = (d.start.elapsed().as_secs_f64() * 1000.0 / d.millis * 10.0).floor().clamp(0.0, 9.0) as i32;
        if stage == d.stage {
            return;
        }
        d.stage = stage;
        let w = self.world.state();
        if w.ready {
            let (x, y, z) = d.pos;
            let _ = self.world.events.send(WorldEvent::Subject(pk::block_destruction(w.subject_id(), x, y, z, stage as u8)));
        }
    }
    /// Chunks the subject has loaded right now.
    pub fn live_chunks(&self) -> usize {
        self.world.state().terrain.live()
    }
}

impl Hub {
    /// Shutting down: archive what's loaded and wait until everything queued is on disk.
    pub fn save_terrain(&self) {
        for feed in &self.feeds {
            // After a panic under a world's lock that world can't be trusted, and saving it must
            // not take the other feeds' terrain down with it. What it had loaded is in the
            // archive as of its last checkpoint, at most a minute old.
            match feed.world.saved() {
                Some(mut w) => w.terrain.unload_all(),
                None => tracing::error!(
                    "{}'s world was left broken: its last updates are not saved",
                    feed.name.as_deref().unwrap_or("the feed")
                ),
            }
        }
        self.containers.save();
        if let Some(Err(e)) = self.archive.as_ref().map(|a| a.flush()) {
            tracing::warn!("flushing the archive: {e}");
        }
    }
    pub fn archive(&self) -> Option<&Arc<Archive>> {
        self.archive.as_ref()
    }

    // ------------------------------------------------------------ members & access

    pub fn add_member(&self, sid: u64, name: &str, profile: u128, standing: Standing) -> bool {
        let mut members = self.members.lock().unwrap();
        if members.len() >= self.settings.max_spectators {
            return false;
        }
        members.insert(sid, Member { name: name.to_string(), profile, standing });
        true
    }
    pub fn remove_member(&self, sid: u64) {
        self.members.lock().unwrap().remove(&sid);
        self.lobby.leave(sid);
        self.waiting.leave(sid);
        for feed in &self.feeds {
            feed.watchers.leave(sid);
        }
    }
    pub fn watching(&self) -> Vec<String> {
        self.members.lock().unwrap().values().map(|m| m.name.clone()).collect()
    }
    /// Everyone who is logged in, with where they are. A restart drops all of them, wherever that is.
    pub fn connected(&self) -> Vec<String> {
        let members: Vec<_> = self.members.lock().unwrap().iter().map(|(&sid, m)| (sid, m.name.clone(), m.standing)).collect();
        members
            .into_iter()
            .map(|(sid, name, standing)| {
                let feed = self.feeds.iter().find(|f| f.watchers.has(sid));
                match (feed, standing) {
                    (Some(feed), _) => format!("{name} (watching {})", feed.label()),
                    (None, Standing::Pending) => format!("{name} (waiting for approval)"),
                    (None, _) => format!("{name} (in the lobby)"),
                }
            })
            .collect()
    }
    /// Connections that have not finished logging in yet, server-list pings included.
    pub fn connecting(&self) -> usize {
        ADMISSIONS - self.admission.available_permits()
    }
    pub fn pending(&self) -> Vec<String> {
        self.members.lock().unwrap().values().filter(|m| m.standing == Standing::Pending).map(|m| m.name.clone()).collect()
    }
    pub fn request_access(&self, name: &str) {
        tracing::info!("{name} is waiting for approval (`spectators ctl approve {name}`)");
        let _ = self.notice_tx.send(Notice::AccessRequest { name: name.to_string() });
    }
    /// Approve or deny someone (online or not). Returns a message for whoever asked.
    pub fn decide(&self, name: &str, approve: bool, by: &str) -> Result<String> {
        let mut members = self.members.lock().unwrap();
        let waiting = members.values_mut().find(|m| m.name.eq_ignore_ascii_case(name));
        let (name, profile) = match &waiting {
            Some(m) => (m.name.clone(), m.profile),
            None if approve => (name.to_string(), 0),
            None => bail!("{name} isn't waiting"),
        };
        if approve {
            self.access.approve(&name, profile, by)?;
            if let Some(m) = waiting {
                m.standing = Standing::Approved;
            }
        }
        drop(members);
        tracing::info!("{by} {} {name}", if approve { "approved" } else { "turned away" });
        let _ = self.notice_tx.send(Notice::Decision { name: name.clone(), approved: approve });
        Ok(if approve { format!("{name} can watch now") } else { format!("{name} was turned away") })
    }
    pub fn revoke(&self, name: &str) -> Result<String> {
        let was = self.access.revoke(name)?;
        self.kick(name, "Your access was revoked.");
        Ok(if was { format!("revoked {name}") } else { format!("{name} wasn't approved") })
    }
    pub fn kick(&self, name: &str, reason: &str) {
        let _ = self.notice_tx.send(Notice::Kick { name: name.to_string(), reason: reason.to_string() });
    }

    // ------------------------------------------------------------ server list

    pub fn status_json(&self) -> String {
        let live = self.feeds.iter().any(|f| f.world_ready());
        let name = self.settings.public_subject_name.clone().unwrap_or_else(|| {
            if self.feeds.len() == 1 {
                self.feeds[0].label()
            } else {
                format!("{} feeds", self.feeds.len())
            }
        });
        let members = self.members.lock().unwrap();
        let online = members.len();
        let count = if online == 0 { String::new() } else { format!("  ·  {online} watching") };
        let motd = Text::empty()
            .then(Text::new("◉ ").color("aqua"))
            .then(Text::new(name).color("white"))
            .then(if live { Text::new("  live").color("green") } else { Text::new("  offline").color("gray") })
            .then(Text::new(format!("\nspectator cam{count}")).color("dark_gray"));
        let sample: Vec<_> = members
            .values()
            .filter(|_| !self.settings.hide_watcher_names)
            .map(|m| &m.name)
            .map(|n| serde_json::json!({"name": n, "id": "00000000-0000-0000-0000-000000000000"}))
            .collect();
        serde_json::json!({
            "version": {"name": VERSION_NAME, "protocol": PROTOCOL},
            "players": {"max": self.settings.max_spectators, "online": online, "sample": sample},
            "description": motd.to_json(),
            "favicon": self.favicon,
            "enforcesSecureChat": false,
        })
        .to_string()
    }
}

/// Whether a packet the server sent describes this entity: the packets that say how a player
/// looks and what it is doing, which all start with the entity's id.
fn about_entity(p: &Pkt, entity: i32) -> bool {
    use crate::protocol::ids::play as P;
    matches!(
        p.id(),
        P::SET_ENTITY_DATA | P::UPDATE_ATTRIBUTES | P::UPDATE_MOB_EFFECT | P::REMOVE_MOB_EFFECT | P::ANIMATE | P::HURT_ANIMATION
    ) && crate::protocol::codec::Reader::new(p.body()).varint() == Ok(entity)
}

fn hex_list(v: &serde_json::Value) -> Option<Vec<Bytes>> {
    let decode = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>();
    v.as_array()?.iter().map(|h| h.as_str().and_then(decode).map(Bytes::from)).collect()
}

fn parse_positions(v: &serde_json::Value) -> Positions {
    let pose = |e: &serde_json::Value| Pose {
        x: e["x"].as_f64().unwrap_or(0.0),
        y: e["y"].as_f64().unwrap_or(0.0),
        z: e["z"].as_f64().unwrap_or(0.0),
        yaw: e["yaw"].as_f64().unwrap_or(0.0) as f32,
        pitch: e["pitch"].as_f64().unwrap_or(0.0) as f32,
        on_ground: e["onGround"].as_bool().unwrap_or(false),
    };
    let mut p = Positions { subject: v.get("bot").filter(|b| !b.is_null()).map(pose), ..Default::default() };
    for e in v["entities"].as_array().into_iter().flatten() {
        let id = e["id"].as_i64().unwrap_or(-1) as i32;
        p.entities.insert(id, (pose(e), e["headYaw"].as_f64().unwrap_or(0.0) as f32));
        if let Some(u) = e["uuid"].as_str().and_then(parse_uuid) {
            p.by_uuid.insert(u, id);
        }
    }
    p
}
