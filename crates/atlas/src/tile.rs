use crate::summary::{Columns, FLOOR};

pub const TILE: usize = 512;
pub const UNKNOWN: u16 = u16::MAX;
const AREA: usize = TILE * TILE;
const GRID: usize = TILE / 16;
/// Magic, the layout's version, and the tile's side.
const HEADER: &[u8; 16] = b"SPT1\x02\0\0\x02\0\0\0\0\0\0\0\0";
/// The size of an encoded tile.
pub const BYTES: usize = HEADER.len() + AREA * 7 + GRID * GRID * 4;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tile {
    pub block: Box<[u16]>,
    pub height: Box<[i16]>,
    pub depth: Box<[u8]>,
    pub biome: Box<[u8]>,
    /// See `Columns::light`.
    pub light: Box<[u8]>,
    pub seen: Box<[u32]>,
}

impl Default for Tile {
    fn default() -> Self {
        Self::new()
    }
}
impl Tile {
    pub fn new() -> Self {
        Self {
            block: vec![UNKNOWN; AREA].into(),
            height: vec![0; AREA].into(),
            depth: vec![0; AREA].into(),
            biome: vec![0; AREA].into(),
            light: vec![0; AREA].into(),
            seen: vec![0; GRID * GRID].into(),
        }
    }
    pub fn set_chunk(&mut self, cx: usize, cz: usize, c: &Columns, seen: u32) {
        assert!(cx < GRID && cz < GRID);
        self.seen[cz * GRID + cx] = seen;
        for z in 0..16 {
            let start = (cz * 16 + z) * TILE + cx * 16;
            let src = z * 16..z * 16 + 16;
            self.block[start..start + 16].copy_from_slice(&c.block[src.clone()]);
            self.height[start..start + 16].copy_from_slice(&c.height[src.clone()]);
            self.depth[start..start + 16].copy_from_slice(&c.depth[src.clone()]);
            self.biome[start..start + 16].copy_from_slice(&c.biome[src.clone()]);
            self.light[start..start + 16].copy_from_slice(&c.light[src]);
        }
    }
    pub fn clear_chunk(&mut self, cx: usize, cz: usize) {
        assert!(cx < GRID && cz < GRID);
        self.seen[cz * GRID + cx] = 0;
        self.clear(cx * 16, cz * 16, 16);
    }
    fn clear(&mut self, x: usize, z: usize, size: usize) {
        for row in z..z + size {
            let start = row * TILE + x;
            let r = start..start + size;
            self.block[r.clone()].fill(UNKNOWN);
            self.height[r.clone()].fill(0);
            self.depth[r.clone()].fill(0);
            self.biome[r.clone()].fill(0);
            self.light[r].fill(0);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.seen.iter().all(|&s| s == 0) && self.block.iter().all(|&b| b == UNKNOWN)
    }

    pub fn set_quadrant(&mut self, qx: usize, qz: usize, child: Option<&Tile>) {
        assert!(qx < 2 && qz < 2);
        let half = TILE / 2;
        if let Some(c) = child {
            for z in 0..half {
                for x in 0..half {
                    let i = (qz * half + z) * TILE + qx * half + x;
                    // The first known column of each 2x2: a narrow explored route must stay visible
                    // however far the map is zoomed out, so unknown never wins over known.
                    let j = 2 * (z * TILE + x);
                    let four = [j, j + 1, j + TILE, j + TILE + 1];
                    let j = four.into_iter().find(|&j| c.block[j] != UNKNOWN).unwrap_or(j);
                    self.block[i] = c.block[j];
                    self.height[i] = c.height[j];
                    self.depth[i] = c.depth[j];
                    self.biome[i] = c.biome[j];
                    // Light keeps the darkest place a monster could spawn, if there is one: a
                    // single unlit block has to stay visible however far the map is zoomed out.
                    let darkest =
                        four.into_iter().filter(|&j| c.block[j] != UNKNOWN && c.light[j] & FLOOR != 0).min_by_key(|&j| c.light[j]);
                    self.light[i] = c.light[darkest.unwrap_or(j)];
                }
            }
        } else {
            self.clear(qx * half, qz * half, half);
        }
        for z in 0..GRID / 2 {
            for x in 0..GRID / 2 {
                let j = 2 * (z * GRID + x);
                self.seen[(qz * GRID / 2 + z) * GRID + qx * GRID / 2 + x] =
                    child.map_or(0, |c| c.seen[j].max(c.seen[j + 1]).max(c.seen[j + GRID]).max(c.seen[j + GRID + 1]));
            }
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(BYTES);
        bytes.extend_from_slice(HEADER);
        for b in &self.block {
            bytes.extend_from_slice(&b.to_le_bytes());
        }
        for h in &self.height {
            bytes.extend_from_slice(&h.to_le_bytes());
        }
        bytes.extend_from_slice(&self.depth);
        bytes.extend_from_slice(&self.biome);
        bytes.extend_from_slice(&self.light);
        for s in &self.seen {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        bytes
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != BYTES || bytes[..8] != HEADER[..8] {
            return None;
        }
        let mut data = &bytes[16..];
        Some(Self {
            block: data.split_off(..2 * AREA)?.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect(),
            height: data.split_off(..2 * AREA)?.as_chunks::<2>().0.iter().copied().map(i16::from_le_bytes).collect(),
            depth: data.split_off(..AREA)?.into(),
            biome: data.split_off(..AREA)?.into(),
            light: data.split_off(..AREA)?.into(),
            seen: data.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect(),
        })
    }
}
