//! The subject's terrain. Chunks it has loaded right now are live, in memory. Every chunk it has ever
//! loaded goes to the world archive (`spectators-archive`), so spectators can fly anywhere it has
//! been: live chunks always win, archived ones fill in the rest, read off the feed's path.
//!
//! A chunk is the server's own `level_chunk_with_light` packet (framed and compressed once) plus the
//! block, block-entity and light updates that arrived after it, at most one per block.

use crate::protocol::codec::{block_pos, packet, Reader, WireWrite};
use crate::protocol::ids::{play as P, PROTOCOL};
use crate::protocol::{Packet, Pkt};
use bytes::{BufMut, Bytes, BytesMut};
use spectators_archive::{Archive, Dimension as Store};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Arc;

const LEGACY_MAGIC: &[u8; 8] = b"MCSPTRN1";
/// Updates kept per chunk on top of its base. Each block keeps only its latest state, so this
/// only bites if most of a chunk gets rebuilt; then the oldest go.
const MAX_PATCHES: usize = 4096;
/// Light updates kept per chunk (the client relights from block updates anyway).
const MAX_LIGHT: usize = 16;

/// What the map indexer hears about. Sending never blocks the feed.
pub enum Ingest {
    /// A chunk was stored (again): its framed packet and its updates, as archived.
    Chunk { world: Arc<str>, dimension: Arc<str>, x: i32, z: i32, frame: Bytes, patches: Bytes, seen: u32 },
    /// What a dimension is like, from the server's registries; sent whenever the subject enters one.
    Dimension { world: Arc<str>, dimension: Arc<str>, info: spectators_atlas::DimInfo, biomes: Vec<String> },
    /// The subject still had this chunk loaded at `seen`; nothing else changed.
    Seen { world: Arc<str>, dimension: Arc<str>, x: i32, z: i32, seen: u32 },
}

pub fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

pub struct Chunk {
    /// The level_chunk_with_light packet, already framed and compressed.
    pub frame: Bytes,
    /// Updates that arrived after the base, in order, at most one per block.
    pub patches: Vec<Pkt>,
    /// Updates arrived since the chunk was last written to the archive.
    dirty: bool,
}

/// What an update changes: a newer one with the same key replaces it.
#[derive(Clone, Copy, PartialEq)]
enum Key {
    Block(i64),
    BlockEntity(i64),
    Light,
    Other,
}

fn key(p: &Pkt) -> Key {
    let pos = Reader::new(p.body()).i64();
    match (p.id(), pos) {
        (P::BLOCK_UPDATE, Ok(pos)) => Key::Block(pos),
        (P::BLOCK_ENTITY_DATA, Ok(pos)) => Key::BlockEntity(pos),
        (P::LIGHT_UPDATE, _) => Key::Light,
        _ => Key::Other,
    }
}

/// A section update as single block updates, so each block keeps only its latest state.
fn split_section(p: &Pkt) -> Option<Vec<Pkt>> {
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
    fn add(&mut self, p: &Pkt) {
        if p.id() == P::SECTION_BLOCKS_UPDATE {
            split_section(p).unwrap_or_default().iter().for_each(|b| self.add(b));
            return;
        }
        let k = key(p);
        match k {
            Key::Block(pos) => {
                // a block's entity data has to come after the block itself
                let data = self.take(Key::BlockEntity(pos));
                self.take(k);
                self.patches.push(p.clone());
                self.patches.extend(data);
            }
            Key::BlockEntity(_) => {
                self.take(k);
                self.patches.push(p.clone());
            }
            Key::Light => {
                if self.patches.iter().filter(|q| key(q) == Key::Light).count() >= MAX_LIGHT {
                    self.take(Key::Light);
                }
                self.patches.push(p.clone());
            }
            Key::Other => self.patches.push(p.clone()),
        }
        if self.patches.len() > MAX_PATCHES {
            self.patches.remove(0);
        }
    }
    fn take(&mut self, k: Key) -> Option<Pkt> {
        let i = self.patches.iter().position(|q| key(q) == k)?;
        Some(self.patches.remove(i))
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
pub fn stored_near(store: &Store, (cx, cz): (i32, i32), radius: i32, skip: &HashSet<(i32, i32)>, limit: usize) -> Vec<Stored> {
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
    wanted
        .into_iter()
        .take(limit)
        .filter_map(|pos| {
            let c = store.get(pos.0, pos.1).ok()??;
            Some(Stored { pos, frame: c.base, patches: decode_patches(&c.patches), seen: c.seen })
        })
        .collect()
}



#[derive(Default)]
struct Dimension {
    name: Arc<str>,
    /// What the subject has loaded right now.
    live: HashMap<(i32, i32), Chunk>,
    store: Option<Arc<Store>>,
}

pub struct Terrain {
    archive: Option<Arc<Archive>>,
    /// Where the terrain cache lived before the archive; imported once.
    legacy: PathBuf,
    world: Option<Arc<str>>,
    dims: HashMap<String, Dimension>,
    index: Option<Sender<Ingest>>,
}

impl Terrain {
    pub fn new(data_dir: &Path, archive: Option<Arc<Archive>>, index: Option<Sender<Ingest>>) -> Self {
        Terrain { archive, legacy: data_dir.join("terrain"), world: None, dims: HashMap::new(), index }
    }

    /// Switch to a world (identified by its hashed seed).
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
            let d = Dimension { name: name.into(), live: HashMap::new(), store };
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
        let seen = now();
        let d = self.dim(dim);
        d.live.insert((x, z), Chunk { frame: frame.clone(), patches: Vec::new(), dirty: false });
        let Some(store) = d.store.clone() else { return };
        store.put(x, z, frame.clone(), Bytes::new(), seen, PROTOCOL as u16);
        let d = &self.dims[dim];
        if let Some((world, dimension)) = self.ids(d) {
            self.tell(Ingest::Chunk { world, dimension, x, z, frame, patches: Bytes::new(), seen });
        }
    }
    /// Returns whether the chunk is live (and so the patch was kept).
    pub fn patch(&mut self, dim: &str, x: i32, z: i32, p: &Pkt) -> bool {
        let Some(c) = self.dim(dim).live.get_mut(&(x, z)) else { return false };
        c.add(p);
        c.dirty = true;
        true
    }
    pub fn is_live(&mut self, dim: &str, x: i32, z: i32) -> bool {
        self.dim(dim).live.contains_key(&(x, z))
    }
    pub fn get(&mut self, dim: &str, x: i32, z: i32) -> Option<&Chunk> {
        self.dim(dim).live.get(&(x, z))
    }
    /// The archive behind a dimension, for reading stored chunks off the lock.
    pub fn store(&mut self, dim: &str) -> Option<Arc<Store>> {
        self.dim(dim).store.clone()
    }
    /// The subject unloaded a chunk: it leaves memory and stays in the archive.
    pub fn forget(&mut self, dim: &str, x: i32, z: i32) {
        if let Some(c) = self.dim(dim).live.remove(&(x, z)) {
            self.settle(dim, x, z, &c, true);
        }
    }
    /// Archive a chunk's updates if it has new ones; `left` also records that it was still loaded now.
    fn settle(&self, dim: &str, x: i32, z: i32, c: &Chunk, left: bool) {
        let d = &self.dims[dim];
        let (Some(store), Some((world, dimension))) = (&d.store, self.ids(d)) else { return };
        let seen = now();
        if c.dirty {
            let patches = encode_patches(&c.patches);
            store.put_patches(x, z, patches.clone(), seen);
            self.tell(Ingest::Chunk { world, dimension, x, z, frame: c.frame.clone(), patches, seen });
        } else if left {
            store.put_patches(x, z, encode_patches(&c.patches), seen);
            self.tell(Ingest::Seen { world, dimension, x, z, seen });
        }
    }
    /// The subject's client dropped everything it had loaded (it left, respawned elsewhere or reconfigured).
    pub fn unload_all(&mut self) {
        let dims: Vec<String> = self.dims.keys().cloned().collect();
        for dim in dims {
            let live = std::mem::take(&mut self.dims.get_mut(&dim).expect("key from the map").live);
            for ((x, z), c) in &live {
                self.settle(&dim, *x, *z, c, true);
            }
        }
    }
    /// Queue the updates of chunks that changed since the last checkpoint. Never blocks.
    pub fn checkpoint(&mut self) {
        let dims: Vec<String> = self.dims.keys().cloned().collect();
        for dim in dims {
            let dirty: Vec<(i32, i32)> = self.dims[&dim].live.iter().filter(|(_, c)| c.dirty).map(|(k, _)| *k).collect();
            for (x, z) in dirty {
                self.settle(&dim, x, z, &self.dims[&dim].live[&(x, z)], false);
                self.dims.get_mut(&dim).expect("key from the map").live.get_mut(&(x, z)).expect("just listed").dirty = false;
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
        let live = &self.dim(dim).live;
        let mut nearby: Vec<_> =
            live.iter().filter(|&(&(x, z), _)| (x - cx).abs() <= radius && (z - cz).abs() <= radius && !loaded.contains(&(x, z))).collect();
        nearby.sort_by_key(|&(&(x, z), _)| (x - cx).pow(2) + (z - cz).pow(2));
        nearby
            .into_iter()
            .take(limit)
            .map(|(&pos, chunk)| {
                loaded.insert(pos);
                (pos, chunk.frame.clone(), chunk.patches.clone())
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
        let path = self.legacy.join(&**world).join(format!("{}.bin", d.name.replace([':', '/'], "_")));
        let Ok(chunks) = load_legacy(&path) else { return };
        let seen = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let seen = seen.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or_else(now, |t| t.as_secs() as u32);
        let count = chunks.len();
        for ((x, z), c) in chunks {
            let patches = encode_patches(&c.patches);
            store.put(x, z, c.frame.clone(), patches.clone(), seen, PROTOCOL as u16);
            self.tell(Ingest::Chunk { world: world.clone(), dimension: d.name.clone(), x, z, frame: c.frame, patches, seen });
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
        let mut chunk = Chunk { frame, patches: Vec::new(), dirty: false };
        for _ in 0..n {
            let len = u32::from_be_bytes(take(4)?[..].try_into().unwrap()) as usize;
            chunk.add(&Packet::new(take(len)?));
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
        let mut c = Chunk { frame: Bytes::new(), patches: Vec::new(), dirty: false };
        for stage in 0..8 {
            c.add(&block(1, 64, 1, 100 + stage)); // a crop growing
        }
        c.add(&block(2, 64, 2, 50));
        c.add(&data(2, 64, 2));
        c.add(&block(2, 64, 2, 51)); // the block changes again: its data follows it
        let raws: Vec<_> = c.patches.iter().map(|p| p.raw.clone()).collect();
        let want: Vec<_> = [block(1, 64, 1, 107), block(2, 64, 2, 51), data(2, 64, 2)].iter().map(|p| p.raw.clone()).collect();
        assert_eq!(raws, want);
    }
}
