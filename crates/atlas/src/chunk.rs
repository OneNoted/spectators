pub use crate::wire::Malformed;
use crate::{
    blocks::Blocks,
    wire::{Reader, Result},
};
use std::{borrow::Cow, collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimInfo {
    pub min_y: i32,
    pub height: i32,
    pub has_ceiling: bool,
}

impl DimInfo {
    pub(crate) fn validate(self) -> Result<()> {
        let top = self.min_y.checked_add(self.height).ok_or(Malformed)?;
        if self.height <= 0
            || self.height % 16 != 0
            || self.min_y % 16 != 0
            || self.min_y < i32::from(i16::MIN)
            || top > i32::from(i16::MAX) + 1
        {
            return Err(Malformed);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BlockEntity<'a> {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub type_id: u32,
    pub nbt: &'a [u8],
}

#[derive(Debug)]
enum Palette<'a> {
    Single(u32),
    Packed { bits: usize, ids: Vec<u32>, words: &'a [u8] },
}

fn long(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

/// Compare all lanes in each word to the largest legal index, without unpacking the section.
/// Adding (lane_low_mask - max_low) produces a carry exactly when the low bits exceed max_low.
fn valid_indices(words: &[u8], bits: usize, count: usize, max: u32) -> bool {
    let mask = (1u64 << bits) - 1;
    if u64::from(max) >= mask {
        return true;
    }
    let per = 64 / bits;
    let ones = (u64::MAX >> (64 % bits)) / mask;
    let high = 1u64 << (bits - 1);
    let highs = ones * high;
    let lows = ones * (high - 1);
    let add = ones * ((high - 1) - (u64::from(max) & (high - 1)));
    words.chunks_exact(8).enumerate().all(|(i, bytes)| {
        let word = long(bytes);
        let carries = ((word & lows) + add) & highs;
        let upper = word & highs;
        let invalid = if u64::from(max) < high { upper | carries } else { upper & carries };
        let used = (count - i * per).min(per) * bits;
        invalid & (u64::MAX >> (64 - used)) == 0
    })
}

impl<'a> Palette<'a> {
    fn parse(r: &mut Reader<'a>, count: usize, block: bool) -> Result<Self> {
        let bits = usize::from(r.byte()?);
        let largest = if block { Blocks::get().state_count() as u32 - 1 } else { i32::MAX as u32 };
        let id = |r: &mut Reader| r.var().and_then(|v| if v <= largest { Ok(v) } else { Err(Malformed) });
        if bits == 0 {
            return Ok(Self::Single(id(r)?));
        }
        if bits > 32 {
            return Err(Malformed);
        }
        let bits = if block { bits.max(4) } else { bits };
        let mut ids = Vec::new();
        let indirect_limit = if block { 8 } else { 3 };
        let max = if bits <= indirect_limit {
            let n = r.var()?;
            if n == 0 || n > 1 << bits {
                return Err(Malformed);
            }
            for _ in 0..n {
                ids.push(id(r)?);
            }
            n - 1
        } else {
            largest
        };
        let words = r.take(count.div_ceil(64 / bits) * 8)?;
        if !valid_indices(words, bits, count, max) {
            return Err(Malformed);
        }
        Ok(Self::Packed { bits, ids, words })
    }

    fn at(&self, index: usize) -> u32 {
        match self {
            Self::Single(id) => *id,
            Self::Packed { bits, ids, words } => {
                let per = 64 / bits;
                let start = index / per * 8;
                let raw = (long(&words[start..start + 8]) >> (index % per * bits)) & ((1 << bits) - 1);
                if ids.is_empty() {
                    raw as u32
                } else {
                    ids[raw as usize]
                }
            }
        }
    }

    fn expand(&self) -> Vec<u32> {
        let Self::Packed { bits, ids, words } = self else { unreachable!() };
        let mut result = Vec::with_capacity(4096);
        let mask = (1 << bits) - 1;
        for bytes in words.chunks_exact(8) {
            let mut word = long(bytes);
            for _ in 0..(64 / bits).min(4096 - result.len()) {
                let raw = (word & mask) as u32;
                result.push(if ids.is_empty() { raw } else { ids[raw as usize] });
                word >>= bits;
            }
        }
        result
    }

    fn may_contain(&self, f: &mut impl FnMut(u32) -> bool) -> bool {
        match self {
            Self::Single(id) => f(*id),
            Self::Packed { ids, .. } => ids.is_empty() || ids.iter().copied().any(f),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Section<'a> {
    states: Palette<'a>,
    biomes: Palette<'a>,
    expanded: OnceLock<Vec<u32>>,
}

pub(crate) enum States<'a> {
    Single(u32),
    Many(Cow<'a, [u32]>),
}

impl Section<'_> {
    pub(crate) fn may_contain(&self, mut f: impl FnMut(u32) -> bool) -> bool {
        self.states.may_contain(&mut f)
    }
    pub(crate) fn states(&self, patches: Option<&Patches>) -> States<'_> {
        let mut values = match self.states {
            Palette::Single(id) if patches.is_none() => return States::Single(id),
            Palette::Single(id) => Cow::Owned(vec![id; 4096]),
            _ => Cow::Borrowed(self.expanded.get_or_init(|| self.states.expand()).as_slice()),
        };
        if let Some(patches) = patches {
            let out = values.to_mut();
            for (&i, &state) in patches {
                out[usize::from(i)] = state;
            }
        }
        States::Many(values)
    }
}

type Patches = HashMap<u16, u32>;
#[derive(Default, Debug)]
pub struct Overlay {
    sections: HashMap<(i32, i32, i32), Patches>,
}

impl Overlay {
    pub fn new(updates: impl IntoIterator<Item = (i32, i32, i32, u32)>) -> Self {
        updates.into_iter().collect()
    }
    fn section(&self, x: i32, y: i32, z: i32) -> Option<&Patches> {
        self.sections.get(&(x, y, z))
    }
    pub(crate) fn get(&self, x: i32, y: i32, z: i32) -> Option<u32> {
        self.section(x >> 4, y >> 4, z >> 4)?.get(&local(x, y, z)).copied()
    }
}
fn local(x: i32, y: i32, z: i32) -> u16 {
    (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as u16
}

impl FromIterator<(i32, i32, i32, u32)> for Overlay {
    fn from_iter<I: IntoIterator<Item = (i32, i32, i32, u32)>>(updates: I) -> Self {
        let mut overlay = Self::default();
        for (x, y, z, state) in updates {
            overlay.sections.entry((x >> 4, y >> 4, z >> 4)).or_default().insert(local(x, y, z), state);
        }
        overlay
    }
}

#[derive(Debug)]
pub struct ChunkData<'a> {
    pub x: i32,
    pub z: i32,
    pub dim: DimInfo,
    pub(crate) layers: Vec<Section<'a>>,
    entities: Vec<BlockEntity<'a>>,
}

impl<'a> ChunkData<'a> {
    /// Parse the packet body up to the light data. Packed section storage borrows the packet.
    pub fn parse(body: &'a [u8], dim: DimInfo) -> Result<Self> {
        dim.validate()?;
        let mut r = Reader(body);
        let (x, z) = (r.int()?, r.int()?);
        let (bx, bz) = (x.checked_mul(16).ok_or(Malformed)?, z.checked_mul(16).ok_or(Malformed)?);
        for _ in 0..r.var()? {
            r.var()?;
            let n = (r.var()? as usize).checked_mul(8).ok_or(Malformed)?;
            r.take(n)?;
        }
        let mut data = Reader(r.bytes()?);
        let count = (dim.height / 16) as usize;
        if count > data.0.len() / 8 {
            return Err(Malformed);
        }
        let mut layers = Vec::with_capacity(count);
        for _ in 0..count {
            for _ in 0..2 {
                if !(0..=4096).contains(&data.short()?) {
                    return Err(Malformed);
                }
            }
            layers.push(Section {
                states: Palette::parse(&mut data, 4096, true)?,
                biomes: Palette::parse(&mut data, 64, false)?,
                expanded: OnceLock::new(),
            });
        }
        if !data.0.is_empty() {
            return Err(Malformed);
        }
        let mut entities = Vec::new();
        for _ in 0..r.var()? {
            let xz = r.byte()?;
            entities.push(BlockEntity {
                x: bx + i32::from(xz >> 4),
                z: bz + i32::from(xz & 15),
                y: i32::from(r.short()?),
                type_id: r.var()?,
                nbt: r.nbt()?,
            });
        }
        Ok(Self { x, z, dim, layers, entities })
    }
    fn layer(&self, x: usize, y: i32, z: usize) -> Option<(&Section<'a>, usize)> {
        if x >= 16 || z >= 16 {
            return None;
        }
        let dy = usize::try_from(y.checked_sub(self.dim.min_y)?).ok()?;
        Some((self.layers.get(dy / 16)?, dy % 16))
    }
    pub fn state(&self, x: usize, y: i32, z: usize) -> u32 {
        self.layer(x, y, z).map_or(0, |(s, ly)| s.states.at(ly * 256 + z * 16 + x))
    }
    pub fn biome(&self, x: usize, y: i32, z: usize) -> u32 {
        self.layer(x, y, z).map_or(0, |(s, ly)| s.biomes.at((ly / 4) * 16 + (z / 4) * 4 + x / 4))
    }
    pub fn sections(&self) -> usize {
        self.layers.len()
    }
    pub fn block_entities(&self) -> impl Iterator<Item = BlockEntity<'a>> + '_ {
        self.entities.iter().copied()
    }
    /// A global palette conservatively matches any predicate.
    pub fn palette_contains(&self, mut f: impl FnMut(u32) -> bool) -> bool {
        self.layers.iter().any(|s| s.may_contain(&mut f))
    }
    pub(crate) fn patches<'o>(&self, overlay: Option<&'o Overlay>, section: usize) -> Option<&'o Patches> {
        overlay?.section(self.x, self.dim.min_y / 16 + section as i32, self.z)
    }
}
