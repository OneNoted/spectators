use crate::{
    blocks::Blocks,
    chunk::{ChunkData, Overlay, States},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Columns {
    pub block: [u16; 256],
    pub height: [i16; 256],
    pub depth: [u8; 256],
    pub biome: [u8; 256],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Above a ceiling dimension's roof (someone stood on top of the Nether).
    Sky,
    Roof,
    Open,
    Water,
    Bed,
    Done,
}

impl Columns {
    /// Consume a uniform vertical run. An air gap ends the depth measurement but the bed search continues.
    #[inline]
    fn run(&mut self, phase: &mut Phase, col: usize, y: i16, length: u8, state: u32, blocks: &Blocks) {
        match (blocks.surface(state), *phase) {
            (0, Phase::Sky) => {}
            (_, Phase::Sky) => *phase = Phase::Roof,
            (0, Phase::Roof) => *phase = Phase::Open,
            (0, Phase::Water) => *phase = Phase::Bed,
            (0, _) | (_, Phase::Roof) => {}
            (1, Phase::Open) => {
                self.height[col] = y;
                self.depth[col] = length;
                *phase = Phase::Water;
            }
            (1, Phase::Water) => self.depth[col] = self.depth[col].saturating_add(length),
            (1, Phase::Bed) => {}
            _ => {
                if *phase == Phase::Open {
                    self.height[col] = y;
                }
                self.block[col] = state as u16;
                *phase = Phase::Done;
            }
        }
    }
}

pub fn summarize(chunk: &ChunkData, overlay: Option<&Overlay>) -> Columns {
    let blocks = Blocks::get();
    let mut out = Columns { block: [0; 256], height: [chunk.dim.min_y as i16; 256], depth: [0; 256], biome: [0; 256] };
    let mut phases = [if chunk.dim.has_ceiling { Phase::Sky } else { Phase::Open }; 256];
    let mut remaining = 256;
    let mut skip_air = true;
    for (s, section) in chunk.layers.iter().enumerate().rev() {
        let base = chunk.dim.min_y + 16 * s as i32;
        let states = section.states(chunk.patches(overlay, s));
        let all_air = matches!(states, States::Single(id) if blocks.is_air(id));
        if all_air && skip_air {
            continue;
        }
        skip_air = all_air;
        for (col, phase) in phases.iter_mut().enumerate() {
            if *phase == Phase::Done {
                continue;
            }
            match &states {
                States::Single(state) => out.run(phase, col, (base + 15) as i16, 16, *state, blocks),
                States::Many(values) => {
                    for y in (0..16).rev() {
                        out.run(phase, col, (base + y as i32) as i16, 1, values[y * 256 + col], blocks);
                        if *phase == Phase::Done {
                            break;
                        }
                    }
                }
            }
            if *phase == Phase::Done {
                remaining -= 1;
            }
        }
        if remaining == 0 {
            break;
        }
    }
    for (i, biome) in out.biome.iter_mut().enumerate() {
        *biome = chunk.biome(i % 16, i32::from(out.height[i]), i / 16).min(255) as u8;
    }
    out
}
