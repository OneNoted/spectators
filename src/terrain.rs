//! Every chunk the subject has seen, kept (compressed) after it unloads and saved to disk, so
//! spectators can roam anywhere the subject has been.
//!
//! On disk: `<data>/terrain/<world>/<dimension>.bin`, a flat list of chunks:
//! `x: i32, z: i32, frame_len: u32, frame, patch_count: u16, (len: u32, patch)*`.

use crate::protocol::codec::{block_pos, packet, Reader, WireWrite};
use crate::protocol::ids::play as P;
use crate::protocol::{Packet, Pkt};
use bytes::{BufMut, Bytes};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"MCSPTRN1";
/// Updates kept per chunk on top of its base. Each block keeps only its latest state, so this
/// only bites if most of a chunk gets rebuilt; then the oldest go.
const MAX_PATCHES: usize = 4096;
/// Light updates kept per chunk (the client relights from block updates anyway).
const MAX_LIGHT: usize = 16;

pub struct Chunk {
    /// The level_chunk_with_light packet, already framed and compressed.
    pub frame: Bytes,
    /// Updates that arrived after the base, in order, at most one per block.
    pub patches: Vec<Pkt>,
    seen: u64,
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

#[derive(Default)]
struct Dimension {
    chunks: HashMap<(i32, i32), Chunk>,
    dirty: bool,
}

pub struct Terrain {
    dir: PathBuf,
    persist: bool,
    keep: bool,
    max_chunks: usize,
    world: Option<String>,
    dims: HashMap<String, Dimension>,
    clock: u64,
}

impl Terrain {
    pub fn new(data_dir: &Path, cfg: &crate::config::TerrainConfig) -> Self {
        Terrain {
            dir: data_dir.join("terrain"),
            persist: cfg.persist,
            keep: cfg.keep,
            max_chunks: cfg.max_chunks.max(256),
            world: None,
            dims: HashMap::new(),
            clock: 0,
        }
    }

    /// Switch to a world (identified by its hashed seed). Saves the previous one.
    pub fn set_world(&mut self, world: String) {
        if self.world.as_ref() == Some(&world) {
            return;
        }
        self.save();
        self.dims.clear();
        self.world = Some(world);
    }

    fn dim(&mut self, name: &str) -> &mut Dimension {
        if !self.dims.contains_key(name) {
            let loaded = self.path(name).and_then(|p| load(&p).ok()).unwrap_or_default();
            if !loaded.chunks.is_empty() {
                tracing::info!("loaded {} cached chunks of {name}", loaded.chunks.len());
            }
            self.dims.insert(name.to_string(), loaded);
        }
        self.dims.get_mut(name).expect("just inserted")
    }
    fn path(&self, dim: &str) -> Option<PathBuf> {
        let world = self.world.as_ref()?;
        Some(self.dir.join(world).join(format!("{}.bin", dim.replace([':', '/'], "_"))))
    }

    pub fn insert(&mut self, dim: &str, x: i32, z: i32, chunk: &Packet) {
        self.clock += 1;
        let seen = self.clock;
        let max = self.max_chunks;
        let d = self.dim(dim);
        d.chunks.insert((x, z), Chunk { frame: chunk.framed().clone(), patches: Vec::new(), seen });
        d.dirty = true;
        if d.chunks.len() > max {
            evict(d, max);
        }
    }
    /// Returns whether the chunk is cached (and so the patch was kept).
    pub fn patch(&mut self, dim: &str, x: i32, z: i32, p: &Pkt) -> bool {
        let d = self.dim(dim);
        let Some(c) = d.chunks.get_mut(&(x, z)) else { return false };
        c.add(p);
        d.dirty = true;
        true
    }
    pub fn has(&mut self, dim: &str, x: i32, z: i32) -> bool {
        self.dim(dim).chunks.contains_key(&(x, z))
    }
    /// The subject unloaded a chunk.
    pub fn forget(&mut self, dim: &str, x: i32, z: i32) {
        if !self.keep {
            self.dim(dim).chunks.remove(&(x, z));
        }
    }
    pub fn get(&mut self, dim: &str, x: i32, z: i32) -> Option<&Chunk> {
        self.dim(dim).chunks.get(&(x, z))
    }
    /// Snapshot a batch in distance order while holding the world lock. Socket writes happen later.
    pub fn next_chunks(
        &mut self,
        dim: &str,
        (cx, cz): (i32, i32),
        radius: i32,
        loaded: &mut HashSet<(i32, i32)>,
        limit: usize,
    ) -> Vec<((i32, i32), Bytes, Vec<Pkt>)> {
        let chunks = &self.dim(dim).chunks;
        let mut nearby: Vec<_> = chunks
            .iter()
            .filter(|&(&(x, z), _)| (x - cx).abs() <= radius && (z - cz).abs() <= radius && !loaded.contains(&(x, z)))
            .collect();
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
    pub fn len(&self) -> usize {
        self.dims.values().map(|d| d.chunks.len()).sum()
    }

    /// Write dirty dimensions to disk.
    pub fn save(&mut self) {
        if !self.persist {
            return;
        }
        let paths: Vec<(String, PathBuf)> = self.dims.keys().filter_map(|k| Some((k.clone(), self.path(k)?))).collect();
        for (name, path) in paths {
            let d = self.dims.get_mut(&name).expect("key from the map");
            if !d.dirty {
                continue;
            }
            match save(&path, d) {
                Ok(()) => d.dirty = false,
                Err(e) => tracing::warn!("saving terrain to {}: {e}", path.display()),
            }
        }
    }
}

fn evict(d: &mut Dimension, max: usize) {
    let mut by_age: Vec<((i32, i32), u64)> = d.chunks.iter().map(|(k, c)| (*k, c.seen)).collect();
    by_age.sort_by_key(|(_, seen)| *seen);
    for (k, _) in by_age.into_iter().take(d.chunks.len().saturating_sub(max * 9 / 10)) {
        d.chunks.remove(&k);
    }
}

fn save(path: &Path, d: &Dimension) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("terrain paths have a parent"))?;
    let tmp = path.with_extension("tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    f.write_all(MAGIC)?;
    for ((x, z), c) in &d.chunks {
        f.write_all(&x.to_be_bytes())?;
        f.write_all(&z.to_be_bytes())?;
        f.write_all(&(c.frame.len() as u32).to_be_bytes())?;
        f.write_all(&c.frame)?;
        f.write_all(&(c.patches.len() as u16).to_be_bytes())?;
        for p in &c.patches {
            f.write_all(&(p.raw.len() as u32).to_be_bytes())?;
            f.write_all(&p.raw)?;
        }
    }
    f.into_inner()?.sync_all()?;
    std::fs::rename(tmp, path)
}

fn load(path: &Path) -> std::io::Result<Dimension> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut data)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "corrupt terrain cache");
    if data.get(..8) != Some(MAGIC) {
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
    let mut d = Dimension::default();
    loop {
        let Ok(head) = take(12) else { break };
        let x = i32::from_be_bytes(head[0..4].try_into().unwrap());
        let z = i32::from_be_bytes(head[4..8].try_into().unwrap());
        let frame = take(u32::from_be_bytes(head[8..12].try_into().unwrap()) as usize)?;
        let n = u16::from_be_bytes(take(2)?[..].try_into().unwrap());
        // re-added one by one, so caches from before compaction shrink too
        let mut chunk = Chunk { frame, patches: Vec::new(), seen: 0 };
        for _ in 0..n {
            let len = u32::from_be_bytes(take(4)?[..].try_into().unwrap()) as usize;
            chunk.add(&Packet::new(take(len)?));
        }
        d.chunks.insert((x, z), chunk);
    }
    Ok(d)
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
        let mut c = Chunk { frame: Bytes::new(), patches: Vec::new(), seen: 0 };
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
