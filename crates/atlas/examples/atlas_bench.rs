#[path = "../tests/support/mod.rs"]
mod support;

use spectators_atlas::{poi::scan, registry::vanilla_dimension, summary::summarize, ChunkData};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};
use support::*;

fn noise(x: u32, z: u32) -> u32 {
    let h = x.wrapping_mul(0x9e3779b1) ^ z.wrapping_mul(0x85ebca77);
    (h ^ (h >> 16)).wrapping_mul(0x27d4eb2d) >> 16
}

fn terrain() -> Vec<u8> {
    let mut data = Vec::new();
    let mut palette = vec![0, state("water"), state("stone"), state("dirt"), state("rail")];
    palette.extend(
        [
            "granite",
            "diorite",
            "andesite",
            "gravel",
            "sand",
            "clay",
            "grass_block",
            "podzol",
            "coarse_dirt",
            "rooted_dirt",
            "moss_block",
            "calcite",
            "tuff",
            "dripstone_block",
            "coal_ore",
            "iron_ore",
            "copper_ore",
            "gold_ore",
            "redstone_ore",
            "lapis_ore",
            "emerald_ore",
            "diamond_ore",
            "oak_log",
            "spruce_log",
            "birch_log",
            "oak_leaves",
            "spruce_leaves",
            "birch_leaves",
            "short_grass",
            "fern",
            "snow",
            "ice",
            "sandstone",
            "mud",
            "mossy_cobblestone",
        ]
        .map(state),
    );
    let biome = single(5);
    for s in 0..24 {
        let bottom = s * 16 - 64;
        if !(48..96).contains(&bottom) {
            let id = if bottom < 0 {
                state("deepslate")
            } else if bottom < 48 {
                state("stone")
            } else {
                0
            };
            section(&mut data, if id == 0 { 0 } else { 4096 }, 0, &single(id), &biome);
        } else {
            let mut cells = vec![0; 4096];
            for (i, p) in cells.iter_mut().enumerate() {
                let (x, z) = ((i % 16) as u32, ((i / 16) % 16) as u32);
                let top = 56 + (noise(x / 4, z / 4) % 28) as i32 + (noise(x, z) % 5) as i32;
                let y = bottom + (i / 256) as i32;
                let n = noise(x + (y as u32) * 16, z);
                *p = if y > top {
                    u32::from(y <= 62)
                } else if n.is_multiple_of(997) {
                    4
                } else if n.is_multiple_of(17) {
                    5 + n % 35
                } else if y >= top - 2 {
                    3
                } else {
                    2
                };
            }
            section(
                &mut data,
                cells.iter().filter(|&&v| v != 0).count() as u16,
                cells.iter().filter(|&&v| v == 1).count() as u16,
                &packed(6, 6, &palette, &cells),
                &biome,
            );
        }
    }
    packet(&data, &[0])
}

fn main() {
    const N: u32 = 10_000;
    let body = terrain();
    let dim = vanilla_dimension("overworld").unwrap();
    let mut elapsed = [Duration::ZERO; 3];
    for i in 0..=N {
        let a = Instant::now();
        let chunk = ChunkData::parse(black_box(&body), dim).unwrap();
        let b = Instant::now();
        black_box(summarize(&chunk, None));
        let c = Instant::now();
        black_box(scan(&chunk, None));
        let d = Instant::now();
        if i != 0 {
            elapsed[0] += b - a;
            elapsed[1] += c - b;
            elapsed[2] += d - c;
        }
    }
    for (name, total) in ["parse", "summarize", "scan"].into_iter().zip(elapsed) {
        println!("{name}: {:.2} µs/chunk", total.as_secs_f64() * 1e6 / f64::from(N));
    }
}
