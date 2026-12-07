//! Place blocks in world coordinates. Only touched sections need a voxel buffer.

use crate::protocol::{ids::block::AIR, packets, Pkt};
use std::collections::HashMap;
use std::ops::RangeInclusive;

type Pos = (i32, i32, i32);

pub struct Structure {
    min_y: i32,
    sections: HashMap<Pos, Box<[u32; 4096]>>,
}

impl Structure {
    pub fn new(min_y: i32) -> Self {
        Self { min_y, sections: HashMap::new() }
    }
    pub fn place(&mut self, (x, y, z): Pos, block: u32) {
        let y = y - self.min_y;
        let section = self.sections.entry((x >> 4, y >> 4, z >> 4)).or_insert_with(|| Box::new([AIR; 4096]));
        section[(((y & 15) * 16 + (z & 15)) * 16 + (x & 15)) as usize] = block;
    }
    /// The block at a spot (air where nothing was placed).
    #[cfg(test)]
    pub fn get(&self, (x, y, z): Pos) -> u32 {
        let y = y - self.min_y;
        self.sections.get(&(x >> 4, y >> 4, z >> 4)).map_or(AIR, |s| s[(((y & 15) * 16 + (z & 15)) * 16 + (x & 15)) as usize])
    }
    /// Evenly spaced decorations around a center. The starting angle is in radians.
    pub fn ring(&mut self, (x, y, z): Pos, radius: f64, count: u32, start: f64, block: u32) {
        for step in 0..count {
            let angle = start + f64::from(step) * (std::f64::consts::TAU / f64::from(count));
            self.place((x + (radius * angle.cos()).floor() as i32, y, z + (radius * angle.sin()).floor() as i32), block);
        }
    }
    /// Inclusive corners, in world coordinates.
    pub fn fill(&mut self, (x0, y0, z0): Pos, (x1, y1, z1): Pos, block: u32) {
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    self.place((x, y, z), block);
                }
            }
        }
    }
    pub fn chunks(&self, area: RangeInclusive<i32>, height: usize, biome: i32) -> Vec<Pkt> {
        let mut out = Vec::new();
        for x in area.clone() {
            for z in area.clone() {
                let sections = (0..height).map(|y| self.sections.get(&(x, y as i32, z)).map(|s| &s[..]));
                out.push(packets::chunk(x, z, sections, biome));
            }
        }
        out
    }
}
