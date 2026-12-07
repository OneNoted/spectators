//! The subject's terrain. Chunks it has loaded right now are live, in memory. Every chunk it has ever
//! loaded goes to the world archive (`spectators-archive`), so spectators can fly anywhere it has
//! been: live chunks always win, archived ones fill in the rest, read off the feed's path.
//!
//! A chunk is the server's own `level_chunk_with_light` packet (framed and compressed once) plus the
//! block, block-entity and light updates that arrived after it: at most one per block, and the
//! light as one update holding the latest of every layer the server has resent.

use crate::protocol::codec::{block_pos, packet, Reader, WireWrite};
use crate::protocol::ids::{play as P, PROTOCOL};
use crate::protocol::{Packet, Pkt};
use bytes::{BufMut, Bytes, BytesMut};
use spectators_archive::{Archive, Dimension as Store};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

const LEGACY_MAGIC: &[u8; 8] = b"MCSPTRN1";

/// What the map indexer hears about. Sending never blocks the feed.
pub enum Ingest {
    /// A chunk was stored (again): its framed packet and its updates, as archived.
    Chunk { world: Arc<str>, dimension: Arc<str>, x: i32, z: i32, frame: Bytes, patches: Bytes, seen: u32 },
    /// What a dimension is like, from the server's registries; sent whenever the subject enters one.
    Dimension { world: Arc<str>, dimension: Arc<str>, info: spectators_atlas::DimInfo, biomes: Vec<String> },
    /// The subject still had this chunk loaded at `seen`; nothing else changed.
    Seen { world: Arc<str>, dimension: Arc<str>, x: i32, z: i32, seen: u32 },
}

/// A world's name in the archive and on the map: the hashed seed the server sends, as 16 hex
/// digits, after the configured `[archive] world_id` if there is one.
pub fn world_key(id: Option<&str>, hashed_seed: i64) -> String {
    let seed = format!("{:016x}", hashed_seed as u64);
    id.map_or(seed.clone(), |id| format!("{id}-{seed}"))
}
/// The hashed-seed part of a world's name.
pub fn hashed_seed(world: &str) -> &str {
    world.rsplit('-').next().unwrap_or(world)
}

pub(crate) fn unix_millis() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
fn seconds(millis: u64) -> u32 {
    u32::try_from(millis / 1000).unwrap_or(u32::MAX)
}
pub fn now() -> u32 {
    seconds(unix_millis())
}

pub struct Chunk {
    /// The level_chunk_with_light packet, already framed and compressed.
    pub frame: Bytes,
    /// Updates that arrived after the base: the latest per block and per block entity, by arrival.
    updates: HashMap<Key, Update>,
    /// The light the server has resent since the base.
    light: Relit,
    clock: u64,
    base_time: u64,
    seen: u32,
    readers: usize,
    /// Updates arrived since the chunk was last written to the archive.
    dirty: bool,
    /// Updates arrived since the map was last told what the chunk looks like.
    untold: bool,
}

struct Update {
    order: u64,
    time: u64,
    packet: Pkt,
}

/// A chunk's light updates as one: the latest of every 16-block layer the server has resent since
/// the base. A light update only carries the layers that changed, so the last few packets don't
/// add up to the chunk's light; this does, in bounded memory, and it is what the archive keeps.
#[derive(Default)]
struct Relit {
    /// By (block light rather than sky light, layer): when it was sent, and its 2048 bytes
    /// (`None`: all dark).
    layers: BTreeMap<(bool, usize), (u64, Option<Bytes>)>,
    chunk: (i32, i32),
    /// Where the update goes among the chunk's other updates.
    order: u64,
    packet: OnceLock<Pkt>,
}

impl Relit {
    /// Take in a `light_update`. False if it can't be read or nothing in it is news.
    fn add(&mut self, p: &Pkt, time: u64, order: u64) -> bool {
        let read = || {
            let mut r = Reader::new(p.body());
            let chunk = (r.varint().ok()?, r.varint().ok()?);
            // four bit sets: the layers that follow as data (sky, block), and the all-dark ones
            let masks = [r.byte_array().ok()?, r.byte_array().ok()?, r.byte_array().ok()?, r.byte_array().ok()?];
            let set = |mask: &[u8], i: usize| mask.get(i / 8).is_some_and(|b| (b >> (i % 8)) & 1 == 1);
            let mut layers = Vec::new();
            for block in [false, true] {
                let (lit, dark) = (masks[usize::from(block)], masks[2 + usize::from(block)]);
                r.varint().ok()?;
                for layer in 0..lit.len().max(dark.len()) * 8 {
                    if set(lit, layer) {
                        layers.push(((block, layer), Some(Bytes::copy_from_slice(r.byte_array().ok()?))));
                    } else if set(dark, layer) {
                        layers.push(((block, layer), None));
                    }
                }
            }
            Some((chunk, layers))
        };
        let Some((chunk, layers)) = read() else { return false };
        let mut news = false;
        for (key, data) in layers {
            if self.layers.get(&key).is_none_or(|(sent, _)| *sent <= time) {
                self.layers.insert(key, (time, data));
                news = true;
            }
        }
        if news {
            (self.chunk, self.order, self.packet) = (chunk, order, OnceLock::new());
        }
        news
    }
    /// Forget what a newer base already holds.
    fn keep_after(&mut self, time: u64) {
        self.layers.retain(|_, (sent, _)| *sent > time);
        self.packet = OnceLock::new();
    }
    /// The one `light_update` that brings the base up to date, and its place among the updates.
    fn update(&self) -> Option<(u64, &Pkt)> {
        if self.layers.is_empty() {
            return None;
        }
        let packet = self.packet.get_or_init(|| {
            let mut b = packet(P::LIGHT_UPDATE);
            b.put_varint(self.chunk.0);
            b.put_varint(self.chunk.1);
            for (block, lit) in [(false, true), (true, true), (false, false), (true, false)] {
                let mut mask = Vec::new();
                for (&(_, layer), _) in self.layers.iter().filter(|((b, _), (_, data))| *b == block && data.is_some() == lit) {
                    mask.resize(mask.len().max(layer / 8 + 1), 0u8);
                    mask[layer / 8] |= 1 << (layer % 8);
                }
                b.put_byte_array(&mask);
            }
            for block in [false, true] {
                let lit: Vec<_> = self.layers.iter().filter(|((b, _), _)| *b == block).filter_map(|(_, (_, data))| data.as_ref()).collect();
                b.put_varint(lit.len() as i32);
                lit.into_iter().for_each(|data| b.put_byte_array(data));
            }
            Packet::new(b.freeze())
        });
        Some((self.order, packet))
    }
}

/// What an update changes: a newer one with the same key replaces it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Block(i64),
    BlockEntity(i64),
}

/// A section update as single block updates, so each block keeps only its latest state.
pub(crate) fn split_section(p: &Pkt) -> Option<Vec<Pkt>> {
    let mut r = Reader::new(p.body());
    let s = r.i64().ok()?;
    let (sx, sy, sz) = ((s >> 42) as i32, ((s << 44) >> 44) as i32, ((s << 22) >> 42) as i32);
    (0..r.varint().ok()?)
        .map(|_| {
            let v = r.varlong().ok()?;
            let (x, z, y) = ((v >> 8) & 15, (v >> 4) & 15, v & 15);
            let mut b = packet(P::BLOCK_UPDATE);
            b.put_i64(block_pos(sx * 16 + x as i32, sy * 16 + y as i32, sz * 16 + z as i32));
            b.put_varint((v >> 12) as i32);
            Some(Packet::new(b.freeze()))
        })
        .collect()
}

impl Chunk {
    fn new(frame: Bytes) -> Self {
        Chunk {
            frame,
            updates: HashMap::new(),
            light: Relit::default(),
            clock: 0,
            base_time: 0,
            seen: 0,
            readers: 0,
            dirty: false,
            untold: false,
        }
    }
    /// Constant time per changed block, however much of the chunk has been rebuilt: this runs on
    /// the feed's path.
    fn add(&mut self, p: &Pkt, time: u64) {
        if time < self.base_time {
            return;
        }
        let id = p.id();
        if id == P::SECTION_BLOCKS_UPDATE {
            split_section(p).unwrap_or_default().iter().for_each(|b| self.add(b, time));
            return;
        }
        self.clock += 1;
        let update = Update { order: self.clock, time, packet: p.clone() };
        let pos = Reader::new(p.body()).i64();
        match (id, pos) {
            (P::BLOCK_UPDATE, Ok(pos)) => {
                if self.updates.get(&Key::Block(pos)).is_some_and(|u| u.time > time) {
                    return;
                }
                self.updates.insert(Key::Block(pos), update);
                // a block's entity data has to come after the block itself
                if let Some(data) = self.updates.get_mut(&Key::BlockEntity(pos)) {
                    self.clock += 1;
                    data.order = self.clock;
                }
            }
            (P::BLOCK_ENTITY_DATA, Ok(pos)) => {
                if self.updates.get(&Key::BlockEntity(pos)).is_some_and(|u| u.time > time) {
                    return;
                }
                self.updates.insert(Key::BlockEntity(pos), update);
            }
            (P::LIGHT_UPDATE, _) => {
                if !self.light.add(p, time, update.order) {
                    return;
                }
            }
            _ => return,
        }
        self.seen = self.seen.max(seconds(time));
        self.dirty = true;
        self.untold = true;
    }
    /// The updates in the order they should be replayed on top of the base.
    pub fn patches(&self) -> Vec<Pkt> {
        let mut updates: Vec<_> = self.updates.values().map(|u| (u.order, &u.packet)).chain(self.light.update()).collect();
        updates.sort_unstable_by_key(|(order, _)| *order);
        updates.into_iter().map(|(_, packet)| packet.clone()).collect()
    }
}

/// "3 days ago", for a time in unix seconds.
pub fn age(seen: u32) -> String {
    let secs = now().saturating_sub(seen);
    let (n, unit) = match secs {
        0..90 => return "just now".into(),
        90..5400 => (secs / 60, "minute"),
        5400..129_600 => (secs / 3600, "hour"),
        129_600..5_184_000 => (secs / 86_400, "day"),
        5_184_000..63_072_000 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Updates as the archive keeps them: `(len: u32, packet)*`.
pub fn encode_patches(patches: &[Pkt]) -> Bytes {
    let mut b = BytesMut::with_capacity(patches.iter().map(|p| p.raw.len() + 4).sum());
    for p in patches {
        b.put_u32(p.raw.len() as u32);
        b.put_slice(&p.raw);
    }
    b.freeze()
}
pub fn decode_patches(blob: &Bytes) -> Vec<Pkt> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(head) = blob.get(at..at + 4) {
        let len = u32::from_be_bytes(head.try_into().expect("four bytes")) as usize;
        let Some(raw) = blob.get(at + 4..at + 4 + len) else { break };
        out.push(Packet::new(blob.slice_ref(raw)));
        at += 4 + len;
    }
    out
}

/// A chunk read back from the archive for one spectator.
pub struct Stored {
    pub pos: (i32, i32),
    pub frame: Bytes,
    pub patches: Vec<Pkt>,
    /// When the subject last had it loaded (unix seconds).
    pub seen: u32,
}

/// Archived chunks around a spectator that they don't have yet, nearest first. Reads the disk: call
/// it off the async runtime and without the world lock. Costs O(radius²), whatever the world's size.
/// The flag says whether more are waiting beyond `limit`.
pub fn stored_near(store: &Store, (cx, cz): (i32, i32), radius: i32, skip: &HashSet<(i32, i32)>, limit: usize) -> (Vec<Stored>, bool) {
    let mut wanted: Vec<(i32, i32)> = Vec::new();
    for rz in (cz - radius) >> 5..=(cz + radius) >> 5 {
        for rx in (cx - radius) >> 5..=(cx + radius) >> 5 {
            let Ok(Some(region)) = store.region(rx, rz) else { continue };
            for (word, bits) in region.present.iter().enumerate() {
                let mut bits = *bits;
                while bits != 0 {
                    let slot = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let pos = ((rx << 5) + (slot & 31) as i32, (rz << 5) + (slot >> 5) as i32);
                    if (pos.0 - cx).abs() <= radius && (pos.1 - cz).abs() <= radius && !skip.contains(&pos) {
                        wanted.push(pos);
                    }
                }
            }
        }
    }
    wanted.sort_by_key(|&(x, z)| (x - cx).pow(2) + (z - cz).pow(2));
    // An unreadable chunk, or one from another protocol version, is passed over: it must not hold
    // up the chunks behind it, and a client of this version couldn't read it anyway.
    let mut out = Vec::new();
    let mut wanted = wanted.into_iter();
    for pos in wanted.by_ref() {
        if let Ok(Some(c)) = store.get(pos.0, pos.1) {
            if c.format == PROTOCOL as u16 {
                out.push(Stored { pos, frame: c.base, patches: decode_patches(&c.patches), seen: c.seen });
                if out.len() == limit {
                    break;
                }
            }
        }
    }
    (out, wanted.next().is_some())
}

type ChunkTable = Arc<Mutex<HashMap<(i32, i32), Chunk>>>;
type DimensionTables = HashMap<(Arc<str>, Arc<str>), ChunkTable>;
/// Each dimension has one canonical base and patch set per loaded chunk. The last
/// feeder to unload it releases the memory after its updates reach the archive.
#[derive(Clone, Default)]
pub struct SharedChunks(Arc<Mutex<DimensionTables>>);

#[derive(Default)]
struct Dimension {
    name: Arc<str>,
    live: HashSet<(i32, i32)>,
    /// Loaded chunks with updates the map hasn't been told of yet.
    changed: HashSet<(i32, i32)>,
    chunks: ChunkTable,
    store: Option<Arc<Store>>,
}

pub struct Terrain {
    archive: Option<Arc<Archive>>,
    /// Where the terrain cache lived before the archive; imported once.
    legacy: Option<PathBuf>,
    shared: SharedChunks,
    world: Option<Arc<str>>,
    /// `[archive] world_id`: tells worlds with the same seed apart.
    world_id: Option<String>,
    dims: HashMap<String, Dimension>,
    index: Option<Sender<Ingest>>,
    /// The tap's last word on when the subject received its packets (unix milliseconds), and when
    /// we heard it.
    clock: Option<(u64, std::time::Instant)>,
    /// The tap is replaying packets from before it connected: the archive may know better.
    replaying: bool,
}

impl Terrain {
    pub fn new(data_dir: &Path, archive: Option<Arc<Archive>>, index: Option<Sender<Ingest>>) -> Self {
        Terrain {
            archive,
            legacy: Some(data_dir.join("terrain")),
            shared: SharedChunks::default(),
            world: None,
            world_id: None,
            dims: HashMap::new(),
            index,
            clock: None,
            replaying: false,
        }
    }
    pub fn sharing(mut self, shared: SharedChunks, import_legacy: bool) -> Self {
        self.shared = shared;
        if !import_legacy {
            self.legacy = None;
        }
        self
    }
    pub fn with_world_id(mut self, id: Option<String>) -> Self {
        self.world_id = id;
        self
    }
    /// The subject joined a world with this hashed seed.
    pub fn enter(&mut self, hashed_seed: i64) {
        self.set_world(world_key(self.world_id.as_deref(), hashed_seed));
    }

    /// The tap says when the subject received the packets that follow. Live, our reading of its
    /// clock only moves forward: a message that took longer to reach us than the last one must not
    /// date an update before the chunk it changes.
    pub fn set_time(&mut self, unix: u64) {
        let unix = if self.replaying || self.clock.is_none() { unix } else { unix.max(self.stamp()) };
        self.clock = Some((unix, std::time::Instant::now()));
    }
    /// A feed session starts by replaying what the subject received before the tap connected.
    /// Until `end_replay`, nothing older than what the archive already holds is written.
    pub fn begin_replay(&mut self) {
        self.clock = None;
        self.replaying = true;
    }
    pub fn end_replay(&mut self) {
        self.replaying = false;
    }
    /// When the subject saw what is being applied: the tap's time if it sends one, else now. The
    /// tap's time runs on between its messages and is never later than our own clock, so a tap
    /// that goes quiet, or a fast clock over there, can't date things wrongly.
    /// What time it is for the subject (unix milliseconds): the tap's clock, or ours without one.
    pub fn now(&self) -> u64 {
        self.stamp()
    }
    fn stamp(&self) -> u64 {
        let now = unix_millis();
        self.clock.map_or(now, |(unix, heard)| {
            let elapsed = if self.replaying { 0 } else { heard.elapsed().as_millis() as u64 };
            unix.saturating_add(elapsed).min(now)
        })
    }
    /// Switch to a world, by its name (see `world_key`).
    pub fn set_world(&mut self, world: String) {
        if self.world.as_deref() == Some(world.as_str()) {
            return;
        }
        self.unload_all();
        self.dims.clear();
        self.world = Some(world.into());
    }
    pub fn world(&self) -> Option<&Arc<str>> {
        self.world.as_ref()
    }

    fn dim(&mut self, name: &str) -> &mut Dimension {
        if !self.dims.contains_key(name) {
            let store = self.world.as_ref().zip(self.archive.as_ref()).and_then(|(world, archive)| match archive.dimension(world, name) {
                Ok(store) => Some(store),
                Err(e) => {
                    tracing::warn!("opening the archive for {name}: {e}");
                    None
                }
            });
            let name: Arc<str> = name.into();
            let chunks = self
                .world
                .as_ref()
                .map(|w| self.shared.0.lock().unwrap().entry((w.clone(), name.clone())).or_default().clone())
                .unwrap_or_default();
            let d = Dimension { name: name.clone(), live: HashSet::new(), changed: HashSet::new(), chunks, store };
            if let Some(world) = self.world.clone() {
                self.import_legacy(&world, &d);
            }
            self.dims.insert(name.to_string(), d);
        }
        self.dims.get_mut(name).expect("just inserted")
    }
    fn tell(&self, e: Ingest) {
        if let Some(index) = &self.index {
            let _ = index.send(e);
        }
    }
    fn ids(&self, d: &Dimension) -> Option<(Arc<str>, Arc<str>)> {
        Some((self.world.clone()?, d.name.clone()))
    }

    pub fn describe(&mut self, dim: &str, info: spectators_atlas::DimInfo, biomes: Vec<String>) {
        let dimension = self.dim(dim).name.clone();
        if let Some(world) = self.world.clone() {
            self.tell(Ingest::Dimension { world, dimension, info, biomes });
        }
    }

    pub fn insert(&mut self, dim: &str, x: i32, z: i32, chunk: &Packet) {
        let frame = chunk.framed().clone();
        let seen = self.stamp();
        let index = self.index.clone();
        let replaying = self.replaying;
        let world = self.world.clone();
        let d = self.dim(dim);
        let new_reader = d.live.insert((x, z));
        let mut chunks = d.chunks.lock().unwrap();
        let c = chunks.entry((x, z)).or_insert_with(|| {
            let mut c = Chunk::new(frame.clone());
            // Only historical input can predate an on-disk snapshot. Hydrate its
            // patches so the first new change can't erase updates from another tap.
            if let Some(store) = d.store.as_ref().filter(|_| replaying) {
                if store.seen(x, z).ok().flatten().is_some_and(|t| t >= seconds(seen)) {
                    if let Some(old) = store.get(x, z).ok().flatten().filter(|c| c.format == PROTOCOL as u16) {
                        c.frame = old.base;
                        // The disk format dates a snapshot to the second. Prefer it to a
                        // replay from that same second when the order is unknowable.
                        c.base_time = u64::from(old.seen) * 1000 + 999;
                        c.seen = old.seen;
                        for patch in decode_patches(&old.patches) {
                            c.add(&patch, c.base_time);
                        }
                        c.dirty = false;
                    }
                }
            }
            c
        });
        c.readers += usize::from(new_reader);
        if seen < c.base_time {
            return;
        }
        c.base_time = seen;
        c.seen = c.seen.max(seconds(seen));
        c.frame = frame;
        c.updates.retain(|_, u| u.time > seen);
        c.light.keep_after(seen);
        c.dirty = false;
        if let (Some(store), Some(world)) = (&d.store, world) {
            let patches = encode_patches(&c.patches());
            store.put(x, z, c.frame.clone(), patches.clone(), c.seen, PROTOCOL as u16);
            let event = Ingest::Chunk { world, dimension: d.name.clone(), x, z, frame: c.frame.clone(), patches, seen: c.seen };
            // Publish under the same lock as the write, preserving archive order.
            if let Some(index) = &index {
                let _ = index.send(event);
            }
        }
    }
    pub fn patch(&mut self, dim: &str, x: i32, z: i32, p: &Pkt) -> bool {
        let seen = self.stamp();
        let d = self.dim(dim);
        if !d.live.contains(&(x, z)) {
            return false;
        }
        let mut chunks = d.chunks.lock().unwrap();
        let c = chunks.get_mut(&(x, z)).expect("loaded chunk");
        c.add(p, seen);
        if c.untold {
            d.changed.insert((x, z));
        }
        true
    }
    /// Tell the map what the chunks that changed since the last call look like now. The archive
    /// gets them at its own pace (`checkpoint`): this only keeps the map from lagging behind a
    /// subject who is digging or building. Cheap when nothing changed, so it can be called often.
    pub fn tell_changes(&mut self) {
        let (Some(index), Some(world)) = (self.index.clone(), self.world.clone()) else { return };
        if self.replaying {
            return;
        }
        for d in self.dims.values_mut().filter(|d| !d.changed.is_empty()) {
            let mut chunks = d.chunks.lock().unwrap();
            for (x, z) in d.changed.drain() {
                // another feed of this world may have told it already, or the subject let it go
                let Some(c) = chunks.get_mut(&(x, z)).filter(|c| c.untold) else { continue };
                c.untold = false;
                let patches = encode_patches(&c.patches());
                let _ = index.send(Ingest::Chunk {
                    world: world.clone(),
                    dimension: d.name.clone(),
                    x,
                    z,
                    frame: c.frame.clone(),
                    patches,
                    seen: c.seen,
                });
            }
        }
    }
    /// Whether the subject has this chunk loaded. Asking never opens a dimension it hasn't been to.
    pub fn has_live(&self, dim: &str, x: i32, z: i32) -> bool {
        self.dims.get(dim).is_some_and(|d| d.live.contains(&(x, z)))
    }
    pub fn get(&mut self, dim: &str, x: i32, z: i32) -> Option<(Bytes, Vec<Pkt>)> {
        let d = self.dim(dim);
        if !d.live.contains(&(x, z)) {
            return None;
        }
        d.chunks.lock().unwrap().get(&(x, z)).map(|c| (c.frame.clone(), c.patches()))
    }
    /// The archive behind a dimension, for reading stored chunks off the lock.
    pub fn store(&mut self, dim: &str) -> Option<Arc<Store>> {
        self.dim(dim).store.clone()
    }
    /// The subject unloaded a chunk: it leaves memory and stays in the archive.
    pub fn forget(&mut self, dim: &str, x: i32, z: i32) {
        if !self.dim(dim).live.remove(&(x, z)) {
            return;
        }
        let d = &self.dims[dim];
        let mut chunks = d.chunks.lock().unwrap();
        let c = chunks.get_mut(&(x, z)).expect("loaded chunk");
        self.settle(d, x, z, c, true);
        c.readers -= 1;
        if c.readers == 0 {
            chunks.remove(&(x, z));
        }
    }
    fn settle(&self, d: &Dimension, x: i32, z: i32, c: &mut Chunk, touch: bool) {
        let (Some(store), Some((world, dimension))) = (&d.store, self.ids(d)) else { return };
        let stamp = seconds(self.stamp());
        if !c.dirty && (!touch || stamp < c.seen) {
            return;
        }
        let seen = c.seen.max(stamp);
        c.seen = seen;
        let patches = encode_patches(&c.patches());
        store.put_patches(x, z, patches.clone(), seen);
        if c.dirty {
            self.tell(Ingest::Chunk { world, dimension, x, z, frame: c.frame.clone(), patches, seen });
            c.dirty = false;
            c.untold = false;
        } else {
            self.tell(Ingest::Seen { world, dimension, x, z, seen });
        }
    }
    pub fn unload_all(&mut self) {
        for dim in self.dims.keys().cloned().collect::<Vec<_>>() {
            for (x, z) in self.dims[&dim].live.iter().copied().collect::<Vec<_>>() {
                self.forget(&dim, x, z);
            }
        }
    }
    pub fn still_seen(&self) {
        self.checkpoint_loaded(true);
    }
    pub fn checkpoint(&self) {
        self.checkpoint_loaded(false);
    }
    fn checkpoint_loaded(&self, touch: bool) {
        if self.replaying {
            return;
        }
        for d in self.dims.values() {
            let mut chunks = d.chunks.lock().unwrap();
            for &(x, z) in &d.live {
                self.settle(d, x, z, chunks.get_mut(&(x, z)).expect("loaded chunk"), touch);
            }
        }
    }

    /// Live chunks around a spectator that they don't have yet, nearest first.
    pub fn live_near(
        &mut self,
        dim: &str,
        (cx, cz): (i32, i32),
        radius: i32,
        loaded: &mut HashSet<(i32, i32)>,
        limit: usize,
    ) -> Vec<((i32, i32), Bytes, Vec<Pkt>)> {
        let d = self.dim(dim);
        let chunks = d.chunks.lock().unwrap();
        let live = &d.live;
        let mut nearby: Vec<_> =
            live.iter().filter(|&&(x, z)| (x - cx).abs() <= radius && (z - cz).abs() <= radius && !loaded.contains(&(x, z))).collect();
        nearby.sort_by_key(|&&(x, z)| (x - cx).pow(2) + (z - cz).pow(2));
        nearby
            .into_iter()
            .take(limit)
            .map(|&pos| {
                let chunk = &chunks[&pos];
                loaded.insert(pos);
                (pos, chunk.frame.clone(), chunk.patches())
            })
            .collect()
    }
    /// Chunks in memory: what the subject has loaded.
    pub fn live(&self) -> usize {
        self.dims.values().map(|d| d.live.len()).sum()
    }

    /// Move a terrain cache from before the archive (`terrain/<world>/<dimension>.bin`) into it.
    fn import_legacy(&self, world: &Arc<str>, d: &Dimension) {
        let Some(store) = &d.store else { return };
        let Some(legacy) = &self.legacy else { return };
        let path = legacy.join(hashed_seed(world)).join(format!("{}.bin", d.name.replace([':', '/'], "_")));
        let Ok(chunks) = load_legacy(&path) else { return };
        let seen = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let seen = seen.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or_else(now, |t| t.as_secs() as u32);
        let count = chunks.len();
        let active = d.chunks.lock().unwrap();
        for ((x, z), c) in chunks {
            if active.contains_key(&(x, z)) || store.seen(x, z).ok().flatten().is_some_and(|t| t >= seen) {
                continue;
            }
            let patches = encode_patches(&c.patches());
            store.put(x, z, c.frame.clone(), patches.clone(), seen, PROTOCOL as u16);
            self.tell(Ingest::Chunk { world: world.clone(), dimension: d.name.clone(), x, z, frame: c.frame, patches, seen });
        }
        // the old file is only retired once its chunks are safely in the archive
        if let Some(Err(e)) = self.archive.as_ref().map(|a| a.flush()) {
            tracing::warn!("importing {}: {e}; it will be tried again", path.display());
            return;
        }
        match std::fs::rename(&path, path.with_extension("bin.imported")) {
            Ok(()) => tracing::info!("moved {count} cached chunks of {} into the archive", d.name),
            Err(e) => tracing::warn!("couldn't retire {}: {e}", path.display()),
        }
    }
}

fn load_legacy(path: &Path) -> std::io::Result<HashMap<(i32, i32), Chunk>> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut data)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "corrupt terrain cache");
    if data.get(..8) != Some(LEGACY_MAGIC) {
        return Err(bad());
    }
    let data = Bytes::from(data);
    let mut p = 8;
    let mut take = |n: usize| -> std::io::Result<Bytes> {
        let s = data.get(p..p + n).ok_or_else(bad)?;
        let out = data.slice_ref(s);
        p += n;
        Ok(out)
    };
    let mut chunks = HashMap::new();
    loop {
        let Ok(head) = take(12) else { break };
        let x = i32::from_be_bytes(head[0..4].try_into().unwrap());
        let z = i32::from_be_bytes(head[4..8].try_into().unwrap());
        let frame = take(u32::from_be_bytes(head[8..12].try_into().unwrap()) as usize)?;
        let n = u16::from_be_bytes(take(2)?[..].try_into().unwrap());
        let mut chunk = Chunk::new(frame);
        for _ in 0..n {
            let len = u32::from_be_bytes(take(4)?[..].try_into().unwrap()) as usize;
            chunk.add(&Packet::new(take(len)?), 0);
        }
        chunks.insert((x, z), chunk);
    }
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(x: i32, y: i32, z: i32, state: i32) -> Pkt {
        let mut b = packet(P::BLOCK_UPDATE);
        b.put_i64(block_pos(x, y, z));
        b.put_varint(state);
        Packet::new(b.freeze())
    }
    fn data(x: i32, y: i32, z: i32) -> Pkt {
        let mut b = packet(P::BLOCK_ENTITY_DATA);
        b.put_i64(block_pos(x, y, z));
        b.put_varint(7);
        b.put_u8(0);
        Packet::new(b.freeze())
    }

    #[test]
    fn section_updates_split_into_blocks() {
        // section (-6, 4, -4); entries: torch at local (11, 4, 9), air at (0, 0, 15)
        let (sx, sy, sz) = (-6i64, 4i64, -4i64);
        let mut b = packet(P::SECTION_BLOCKS_UPDATE);
        b.put_i64(((sx & 0x3F_FFFF) << 42) | (sy & 0xF_FFFF) | ((sz & 0x3F_FFFF) << 20));
        b.put_varint(2);
        b.put_varlong((5000 << 12) | (11 << 8) | (9 << 4) | 4);
        b.put_varlong(15 << 4); // state 0 (air)
        let blocks = split_section(&Packet::new(b.freeze())).unwrap();
        assert_eq!(blocks[0].raw, block(-96 + 11, 64 + 4, -64 + 9, 5000).raw);
        assert_eq!(blocks[1].raw, block(-96, 64, -64 + 15, 0).raw);
    }

    #[test]
    fn each_block_keeps_its_latest_state() {
        let mut c = Chunk::new(Bytes::new());
        for stage in 0..8 {
            c.add(&block(1, 64, 1, 100 + stage), 0); // a crop growing
        }
        c.add(&block(2, 64, 2, 50), 0);
        c.add(&data(2, 64, 2), 0);
        c.add(&block(2, 64, 2, 51), 0); // the block changes again: its data follows it
        let raws: Vec<_> = c.patches().iter().map(|p| p.raw.clone()).collect();
        let want: Vec<_> = [block(1, 64, 1, 107), block(2, 64, 2, 51), data(2, 64, 2)].iter().map(|p| p.raw.clone()).collect();
        assert_eq!(raws, want);
    }

    /// A light update for one chunk: block light for some layers, each filled with one level, and
    /// layers sent as all dark.
    fn light(lit: &[(usize, u8)], dark: &[usize]) -> Pkt {
        let mask = |layers: Vec<usize>| {
            let mut mask = vec![0u8; layers.iter().max().map_or(0, |l| l / 8 + 1)];
            layers.iter().for_each(|l| mask[l / 8] |= 1 << (l % 8));
            mask
        };
        let mut b = packet(P::LIGHT_UPDATE);
        b.put_varint(3);
        b.put_varint(-2);
        b.put_byte_array(&[]); // sky light
        b.put_byte_array(&mask(lit.iter().map(|l| l.0).collect()));
        b.put_byte_array(&[]); // dark sky light
        b.put_byte_array(&mask(dark.to_vec()));
        b.put_varint(0);
        b.put_varint(lit.len() as i32);
        lit.iter().for_each(|(_, level)| b.put_byte_array(&[level * 17; 2048]));
        Packet::new(b.freeze())
    }

    #[test]
    fn light_updates_merge_into_the_latest_of_each_layer() {
        let mut c = Chunk::new(Bytes::new());
        c.add(&light(&[(4, 3), (9, 1)], &[]), 10); // torches at the surface
        c.add(&block(1, 64, 1, 5), 10);
        for _ in 0..40 {
            c.add(&light(&[(1, 7)], &[9]), 20); // then a lot of digging far below
        }
        c.add(&light(&[(1, 2)], &[]), 15); // late, and older than what we have
        c.add(&Packet::new(light(&[(4, 9)], &[]).raw.slice(..40)), 30); // cut short
        let patches = c.patches();
        assert_eq!(patches.len(), 2, "one block, and one update for all the light");
        assert_eq!(patches[1].raw, light(&[(1, 7), (4, 3)], &[9]).raw, "the surface layer is still there");

        // a newer base holds everything sent before it
        c.light.keep_after(15);
        assert_eq!(c.patches()[1].raw, light(&[(1, 7)], &[9]).raw);
        c.light.keep_after(20);
        assert_eq!(c.patches().len(), 1);
    }

    #[test]
    fn a_rebuilt_chunk_keeps_every_block() {
        // more changed blocks than any cap we used to have, each twice: nothing is dropped
        let mut c = Chunk::new(Bytes::new());
        for round in 0..2 {
            for i in 0..6000 {
                c.add(&block(i % 16, i / 256, (i / 16) % 16, 10 + round), 0);
            }
        }
        let patches = c.patches();
        assert_eq!(patches.len(), 6000);
        assert!(patches.iter().all(|p| p.raw.last() == Some(&11)));
    }

    fn chunk(x: i32, z: i32) -> Pkt {
        crate::protocol::packets::chunk(x, z, [None].into_iter(), 0)
    }
    fn archived() -> (tempfile::TempDir, Arc<Archive>, Terrain, std::sync::mpsc::Receiver<Ingest>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = Arc::new(Archive::open(&dir.path().join("world"), Default::default()).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let mut terrain = Terrain::new(dir.path(), Some(archive.clone()), Some(tx));
        terrain.set_world("00000000000000aa".into());
        (dir, archive, terrain, rx)
    }
    const DIM: &str = "minecraft:overworld";

    #[test]
    fn unloaded_chunks_leave_memory_and_stay_in_the_archive() {
        let (_dir, archive, mut t, rx) = archived();
        t.insert(DIM, -3, 7, &chunk(-3, 7));
        assert!(t.patch(DIM, -3, 7, &block(-40, 64, 120, 9)));
        assert!(!t.patch(DIM, 0, 0, &block(1, 64, 1, 9)), "updates for chunks the subject doesn't have are dropped");
        assert_eq!(t.live(), 1);
        t.forget(DIM, -3, 7);
        assert_eq!(t.live(), 0);
        assert!(!t.has_live(DIM, -3, 7));

        let store = t.store(DIM).unwrap();
        let (near, more) = stored_near(&store, (0, 0), 8, &HashSet::new(), 10);
        assert!(!more);
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].pos, (-3, 7));
        assert_eq!(near[0].frame, *chunk(-3, 7).framed());
        assert_eq!(near[0].patches.len(), 1);
        assert_eq!(near[0].patches[0].raw, block(-40, 64, 120, 9).raw);
        assert!(now() - near[0].seen < 5);

        // the same after a restart: nothing was only in memory
        drop(t);
        archive.flush().unwrap();
        drop(store);
        let events: Vec<Ingest> = rx.try_iter().collect();
        assert!(matches!(events[0], Ingest::Chunk { x: -3, z: 7, ref patches, .. } if patches.is_empty()));
        assert!(matches!(events[1], Ingest::Chunk { x: -3, z: 7, ref patches, .. } if !patches.is_empty()));
    }

    #[test]
    fn the_map_hears_of_a_change_at_once_and_the_archive_at_its_checkpoint() {
        let (_dir, archive, mut t, rx) = archived();
        t.insert(DIM, 2, 3, &chunk(2, 3));
        t.insert(DIM, 4, 3, &chunk(4, 3));
        rx.try_iter().count();
        t.tell_changes();
        assert_eq!(rx.try_iter().count(), 0, "nothing changed: nothing to tell");

        // a block breaks, and another in the same chunk: one telling, with both
        assert!(t.patch(DIM, 2, 3, &block(33, 64, 49, 0)));
        assert!(t.patch(DIM, 2, 3, &block(34, 64, 49, 0)));
        t.tell_changes();
        let told: Vec<_> = rx.try_iter().collect();
        let [Ingest::Chunk { x: 2, z: 3, patches, .. }] = &told[..] else { panic!("one chunk told, the one that changed") };
        assert_eq!(decode_patches(patches).len(), 2);
        t.tell_changes();
        assert_eq!(rx.try_iter().count(), 0, "told once");
        // the archive hasn't been written for it: that is the checkpoint's work
        archive.flush().unwrap();
        let store = archive.dimension("00000000000000aa", DIM).unwrap();
        assert!(store.get(2, 3).unwrap().unwrap().patches.is_empty());
        t.checkpoint();
        archive.flush().unwrap();
        assert_eq!(decode_patches(&store.get(2, 3).unwrap().unwrap().patches).len(), 2);
        assert_eq!(rx.try_iter().count(), 1, "the checkpoint tells the map what it archived");
        t.tell_changes();
        assert_eq!(rx.try_iter().count(), 0, "and that was the latest");

        // a replay of old packets is not news
        t.begin_replay();
        t.patch(DIM, 4, 3, &block(65, 64, 49, 0));
        t.tell_changes();
        assert_eq!(rx.try_iter().count(), 0);
    }

    #[test]
    fn checkpoints_archive_updates_of_loaded_chunks_once() {
        let (_dir, _archive, mut t, rx) = archived();
        t.insert(DIM, 1, 1, &chunk(1, 1));
        t.insert(DIM, 2, 1, &chunk(2, 1));
        t.patch(DIM, 1, 1, &block(17, 70, 17, 5));
        t.checkpoint();
        t.checkpoint();
        let store = t.store(DIM).unwrap();
        assert_eq!(decode_patches(&store.get(1, 1).unwrap().unwrap().patches).len(), 1);
        assert!(store.get(2, 1).unwrap().unwrap().patches.is_empty());
        assert_eq!(rx.try_iter().filter(|e| matches!(e, Ingest::Chunk { .. })).count(), 3, "two inserts and one update");
        // a new session: the client starts over, and what was loaded is marked as seen until now
        t.unload_all();
        assert_eq!(t.live(), 0);
        assert_eq!(rx.try_iter().filter(|e| matches!(e, Ingest::Seen { .. })).count(), 2);
    }

    #[test]
    fn a_replay_never_rolls_the_archive_back() {
        let (_dir, _archive, mut t, rx) = archived();
        let stored = |t: &mut Terrain| t.store(DIM).unwrap().get(5, 5).unwrap().unwrap();
        let start = now() - 3600;
        // live, an hour ago: the subject loads a chunk, changes a block and leaves
        t.set_time(u64::from(start) * 1000);
        t.insert(DIM, 5, 5, &chunk(5, 5));
        t.patch(DIM, 5, 5, &block(81, 64, 81, 9));
        t.set_time(u64::from(start + 60) * 1000);
        t.forget(DIM, 5, 5);
        assert_eq!((stored(&mut t).seen, decode_patches(&stored(&mut t).patches).len()), (start + 60, 1));
        let events = rx.try_iter().count();

        // the feed reconnects and replays the session from its start
        t.begin_replay();
        t.set_time(u64::from(start) * 1000);
        t.insert(DIM, 5, 5, &chunk(5, 5));
        assert!(t.has_live(DIM, 5, 5), "spectators still get the replayed chunk");
        assert_eq!(decode_patches(&stored(&mut t).patches).len(), 1, "the archived update survives the old base");
        t.checkpoint();
        t.still_seen();
        t.forget(DIM, 5, 5);
        assert_eq!(stored(&mut t).seen, start + 60);
        assert_eq!(rx.try_iter().count(), 0, "the map hears nothing about what it already has");

        // then reaches what the subject did while the feed was away
        t.set_time(u64::from(start + 120) * 1000);
        t.insert(DIM, 5, 5, &chunk(5, 5));
        assert_eq!((stored(&mut t).seen, stored(&mut t).patches.len()), (start + 120, 0));
        t.end_replay();
        t.patch(DIM, 5, 5, &block(81, 64, 81, 10));
        t.checkpoint();
        assert_eq!(decode_patches(&stored(&mut t).patches).len(), 1);
        assert!(events > 0 && rx.try_iter().count() == 2);
    }

    #[test]
    fn overlapping_feeds_merge_independent_changes_across_checkpoints_and_unloads() {
        let (dir, archive, mut a, events) = archived();
        let mut b = Terrain::new(dir.path(), Some(archive), None).sharing(a.shared.clone(), false);
        b.set_world(a.world().unwrap().to_string());
        let base = u64::from(now() - 60) * 1000;
        for t in [&mut a, &mut b] {
            t.begin_replay();
            t.set_time(base);
            t.insert(DIM, 0, 0, &chunk(0, 0));
        }
        let first = block(0, 0, 0, 1);
        let second = block(1, 0, 0, 2);
        b.set_time(base + 450);
        b.patch(DIM, 0, 0, &second);
        a.set_time(base + 400);
        a.patch(DIM, 0, 0, &block(1, 0, 0, 3));
        a.patch(DIM, 0, 0, &first);
        // An older full frame arriving late still gets the later changes overlaid.
        a.set_time(base + 300);
        a.insert(DIM, 0, 0, &chunk(0, 0));
        b.forget(DIM, 0, 0);
        let patches = a.get(DIM, 0, 0).unwrap().1;
        assert_eq!(patches.len(), 2);
        assert!(patches.iter().any(|p| p.raw == first.raw));
        assert!(patches.iter().any(|p| p.raw == second.raw));
        a.unload_all();
        let stored = a.store(DIM).unwrap().get(0, 0).unwrap().unwrap();
        assert_eq!(stored.patches, encode_patches(&patches));
        assert!(events.try_iter().any(|e| matches!(e, Ingest::Chunk { patches: p, .. } if p == stored.patches)));
        // A replay of this same second cannot clear either archived patch.
        b.set_time(base + 100);
        b.insert(DIM, 0, 0, &chunk(0, 0));
        assert_eq!(b.get(DIM, 0, 0).unwrap().1.len(), 2);
        b.set_world("other-00000000000000aa".into());
        assert!(b.store(DIM).unwrap().get(0, 0).unwrap().is_none());
    }

    #[test]
    fn the_taps_clock_dates_what_it_replays_and_ours_dates_the_rest() {
        let (_dir, _archive, mut t, _rx) = archived();
        t.begin_replay();
        t.insert(DIM, 1, 1, &chunk(1, 1));
        assert!(now() - t.store(DIM).unwrap().seen(1, 1).unwrap().unwrap() < 5, "a tap without a clock: when we heard it");
        t.set_time(u64::from(now() - 86_400) * 1000);
        t.insert(DIM, 2, 2, &chunk(2, 2));
        assert!(now() - t.store(DIM).unwrap().seen(2, 2).unwrap().unwrap() >= 86_400);
        t.set_time(u64::from(now() + 86_400) * 1000);
        t.insert(DIM, 3, 3, &chunk(3, 3));
        assert!(t.store(DIM).unwrap().seen(3, 3).unwrap().unwrap() <= now(), "nothing is seen in the future");
    }

    #[test]
    fn a_delayed_time_message_does_not_date_an_update_before_its_chunk() {
        let (_dir, _archive, mut t, _rx) = archived();
        let now = unix_millis();
        t.set_time(now - 10);
        t.insert(DIM, 0, 0, &chunk(0, 0));
        t.set_time(now - 50); // the next one spent longer on its way to us
        assert!(t.patch(DIM, 0, 0, &block(1, 64, 1, 9)));
        assert_eq!(t.get(DIM, 0, 0).unwrap().1.len(), 1, "the update is kept on top of the chunk");
    }

    #[test]
    fn stored_chunks_come_nearest_first_within_the_view() {
        let (_dir, _archive, mut t, _rx) = archived();
        for (x, z) in [(-40, -40), (-33, -31), (-32, -32), (-30, -32), (40, 40)] {
            t.insert(DIM, x, z, &chunk(x, z));
        }
        t.unload_all();
        let store = t.store(DIM).unwrap();
        let order = |skip: &[(i32, i32)], limit| -> Vec<(i32, i32)> {
            stored_near(&store, (-32, -32), 4, &skip.iter().copied().collect(), limit).0.iter().map(|c| c.pos).collect()
        };
        assert_eq!(order(&[], 10), [(-32, -32), (-33, -31), (-30, -32)]);
        assert_eq!(order(&[(-32, -32)], 1), [(-33, -31)]);
        assert!(stored_near(&store, (-32, -32), 4, &HashSet::new(), 2).1, "a third chunk is still waiting");
    }

    #[test]
    fn unreadable_chunks_do_not_hold_up_the_ones_behind_them() {
        let (_dir, _archive, mut t, _rx) = archived();
        let store = t.store(DIM).unwrap();
        // the two nearest are from another protocol version: a client of this one can't read them
        for x in 0..2 {
            store.put(x, 0, chunk(x, 0).framed().clone(), Bytes::new(), now(), PROTOCOL as u16 + 1);
        }
        for x in 2..5 {
            store.put(x, 0, chunk(x, 0).framed().clone(), Bytes::new(), now(), PROTOCOL as u16);
        }
        let (got, more) = stored_near(&store, (0, 0), 8, &HashSet::new(), 2);
        assert_eq!(got.iter().map(|c| c.pos).collect::<Vec<_>>(), [(2, 0), (3, 0)]);
        assert!(more);
        let (got, more) = stored_near(&store, (0, 0), 8, &[(2, 0), (3, 0)].into_iter().collect(), 2);
        assert_eq!(got.iter().map(|c| c.pos).collect::<Vec<_>>(), [(4, 0)]);
        assert!(!more, "only unreadable chunks are left: the stream ends");
    }

    #[test]
    fn a_cache_from_before_the_archive_is_imported_once() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("terrain/00000000000000aa");
        std::fs::create_dir_all(&old).unwrap();
        let frame = chunk(5, -6).framed().clone();
        let patch = block(81, 64, -95, 3);
        let mut file = LEGACY_MAGIC.to_vec();
        file.extend_from_slice(&5i32.to_be_bytes());
        file.extend_from_slice(&(-6i32).to_be_bytes());
        file.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        file.extend_from_slice(&frame);
        file.extend_from_slice(&1u16.to_be_bytes());
        file.extend_from_slice(&(patch.raw.len() as u32).to_be_bytes());
        file.extend_from_slice(&patch.raw);
        std::fs::write(old.join("minecraft_overworld.bin"), file).unwrap();

        let archive = Arc::new(Archive::open(&dir.path().join("world"), Default::default()).unwrap());
        let mut t = Terrain::new(dir.path(), Some(archive), None);
        t.set_world("00000000000000aa".into());
        let got = t.store(DIM).unwrap().get(5, -6).unwrap().unwrap();
        assert_eq!(got.base, frame);
        assert_eq!(decode_patches(&got.patches)[0].raw, patch.raw);
        assert_eq!(t.live(), 0, "imported chunks are archived, not loaded");
        assert!(old.join("minecraft_overworld.bin.imported").exists());
        assert!(!old.join("minecraft_overworld.bin").exists());
    }

    #[test]
    fn a_world_id_keeps_worlds_with_the_same_seed_apart() {
        assert_eq!(world_key(None, -2), "fffffffffffffffe");
        assert_eq!(world_key(Some("survival"), 0xaa), "survival-00000000000000aa");
        assert_eq!(hashed_seed("my-server-00000000000000aa"), "00000000000000aa");
        assert_eq!(hashed_seed("00000000000000aa"), "00000000000000aa");

        let dir = tempfile::tempdir().unwrap();
        let archive = Arc::new(Archive::open(&dir.path().join("world"), Default::default()).unwrap());
        let mut t = Terrain::new(dir.path(), Some(archive.clone()), None).with_world_id(Some("survival".into()));
        t.enter(0xaa);
        t.insert(DIM, 0, 0, &chunk(0, 0));
        assert_eq!(t.store(DIM).unwrap().world(), "survival-00000000000000aa");
        archive.flush().unwrap();
        assert!(dir.path().join("world/survival-00000000000000aa/minecraft_overworld").is_dir());
    }

    #[test]
    fn without_an_archive_only_loaded_chunks_exist() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = Terrain::new(dir.path(), None, None);
        t.set_world("00000000000000aa".into());
        t.insert(DIM, 0, 0, &chunk(0, 0));
        assert!(t.store(DIM).is_none());
        assert_eq!(t.live_near(DIM, (0, 0), 2, &mut HashSet::new(), 8).len(), 1);
        t.forget(DIM, 0, 0);
        assert_eq!(t.live(), 0);
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(age(now()), "just now");
        assert_eq!(age(now() - 3 * 86_400), "3 days ago");
        assert_eq!(age(now() - 3600 * 2), "2 hours ago");
        assert_eq!(age(now() - 61 * 86_400), "2 months ago");
    }
}
