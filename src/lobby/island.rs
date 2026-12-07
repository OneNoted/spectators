//! The hub island: a pinwheel plaza floating in a sunset sky, ringed by one gate per feed, with
//! bounce pads, stepping stones up to a lookout, and a rocky underside. Built as real chunks, from
//! the positions in [`super::layout`].

use super::layout::{self, Gate, FLOOR, RADIUS};
use super::structure::Structure;
use crate::protocol::ids::block::*;
use crate::protocol::Pkt;
use std::f64::consts::{FRAC_PI_4, PI, TAU};

/// The block that fills a gate's sheet: a portal turned the gate's way while its feed is live.
pub fn sheet_block(gate: &Gate, live: bool) -> u32 {
    match (live, gate.along_x) {
        (false, _) => AIR,
        (true, true) => NETHER_PORTAL_X,
        (true, false) => NETHER_PORTAL_Z,
    }
}

/// The plaza's top block at a spot `r` from the centre.
fn floor(fx: f64, fz: f64, r: f64, gates: &[Gate]) -> u32 {
    let sector = (((fz.atan2(fx) + PI) / TAU) * 8.0) as i32;
    // a path from the inner ring to each gate
    let on_path = |g: &Gate| {
        let (ahead, aside) = g.approach(fx, fz);
        (0.0..6.0).contains(&ahead) && aside < 1.0
    };
    match r {
        r if r < 2.2 => SEA_LANTERN,
        r if r < 3.2 => AMETHYST_BLOCK,
        r if r >= RADIUS - 1.0 => PURPUR_BLOCK,
        r if (5.6..6.4).contains(&r) || (10.4..11.2).contains(&r) => LIGHT_BLUE_CONCRETE,
        r if r >= 11.2 && gates.iter().any(on_path) => LIGHT_BLUE_CONCRETE,
        r if r >= 11.2 => SMOOTH_QUARTZ,
        _ if sector % 2 == 0 => WHITE_CONCRETE,
        _ => PINK_CONCRETE,
    }
}

/// The island for these gates; `live[slot]` says whether a gate's portal is lit.
pub fn build(min_y: i32, live: &[bool]) -> Structure {
    let gates = layout::gates(live.len());
    let mut b = Structure::new(min_y);
    let reach = RADIUS.ceil() as i32;
    for x in -reach..reach {
        for z in -reach..reach {
            let (fx, fz) = (f64::from(x) + 0.5, f64::from(z) + 0.5);
            let r = fx.hypot(fz);
            if r >= RADIUS {
                continue;
            }
            b.place((x, FLOOR, z), floor(fx, fz, r, &gates));
            // a rough cone of rock underneath
            let depth = ((RADIUS - r) * 1.1) as i32 + 1;
            for d in 1..=depth.min(12) {
                let rock = match d {
                    1 => MOSS_BLOCK,
                    _ if (x * 7 + z * 13 + d * 3).rem_euclid(5) == 0 => TUFF,
                    d if d > 6 => ANDESITE,
                    _ => STONE,
                };
                b.place((x, FLOOR - d, z), rock);
            }
        }
    }
    b.ring((0, FLOOR, 0), 6.6, 4, FRAC_PI_4, SLIME_BLOCK);
    b.ring((0, FLOOR + 1, 0), RADIUS - 1.2, 16, PI / 16.0, END_ROD);
    // stepping stones climbing one block per step to the lookout
    let (steps, (x, y, z)) = layout::stair();
    for (k, &pos) in steps.iter().enumerate() {
        b.place(pos, if k % 3 == 2 { PEARLESCENT_FROGLIGHT } else { PURPUR_PILLAR });
    }
    b.fill((x - 1, y, z - 1), (x + 1, y, z + 1), CALCITE);
    b.place((x, y + 1, z), END_ROD);
    // the gates: obsidian frames with crying corners, lit or dark
    for gate in &gates {
        for (pos, corner) in gate.frame() {
            b.place(pos, if corner { CRYING_OBSIDIAN } else { OBSIDIAN });
        }
        for pos in gate.sheet() {
            b.place(pos, sheet_block(gate, live[gate.slot]));
        }
        // the board its maps hang on
        for pos in gate.board() {
            b.place(pos, POLISHED_BLACKSTONE);
        }
    }
    b
}

pub fn chunks(min_y: i32, sections: usize, biome: i32, live: &[bool]) -> Vec<Pkt> {
    build(min_y, live).chunks(-2..=1, sections, biome)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hub from above, north up: one character per block column, its highest block.
    fn sketch(live: &[bool]) -> String {
        let island = build(-64, live);
        let glyph = |x: i32, z: i32| {
            let top = (FLOOR - 12..FLOOR + 20).rev().map(|y| island.get((x, y, z))).find(|b| *b != AIR);
            match top {
                None => ' ',
                Some(OBSIDIAN | CRYING_OBSIDIAN) => '#',
                Some(POLISHED_BLACKSTONE) => 'M',
                Some(SEA_LANTERN) => 'O',
                Some(AMETHYST_BLOCK) => 'o',
                Some(SLIME_BLOCK) => 'S',
                Some(END_ROD) => '!',
                Some(PURPUR_PILLAR | PEARLESCENT_FROGLIGHT) => '=',
                Some(CALCITE) => 'L',
                Some(PURPUR_BLOCK) => '%',
                Some(LIGHT_BLUE_CONCRETE) => '+',
                Some(SMOOTH_QUARTZ) => ',',
                Some(WHITE_CONCRETE) => '.',
                Some(PINK_CONCRETE) => ':',
                Some(_) => '?',
            }
        };
        let mut out = String::new();
        for z in -20..20 {
            let row: String = (-20..20).map(|x| glyph(x, z)).collect();
            out.push_str(row.trim_end());
            out.push('\n');
        }
        out
    }

    #[test]
    fn the_sketch_matches_the_island() {
        let drawn = sketch(&[true; 5]);
        let kept = include_str!("sketch.txt");
        let kept: String = kept.lines().filter(|l| !l.starts_with('|')).map(|l| format!("{l}\n")).collect();
        assert!(drawn == kept, "src/lobby/sketch.txt is out of date; the hub with five feeds is now:\n{drawn}");
    }

    /// `cargo test hub_sketches -- --ignored --nocapture` draws the hub for other numbers of feeds.
    #[test]
    #[ignore = "prints sketches for a reviewer"]
    fn hub_sketches() {
        for feeds in [1, 2, 12] {
            println!("{feeds} feeds:\n{}", sketch(&vec![true; feeds]));
        }
    }

    #[test]
    fn decorations_stand_on_something() {
        for feeds in [0, 1, 5, 12] {
            let island = build(-64, &vec![false; feeds]);
            for x in -20..20 {
                for z in -20..20 {
                    if island.get((x, FLOOR + 1, z)) == END_ROD {
                        assert_ne!(island.get((x, FLOOR, z)), AIR, "an end rod floats at {x}, {z}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_gate_is_lit_only_while_its_feed_is_live() {
        let island = build(-64, &[true, false, true]);
        for gate in layout::gates(3) {
            let lit = gate.slot != 1;
            for pos in gate.sheet() {
                assert_eq!(island.get(pos) != AIR, lit);
                assert_eq!(island.get(pos), sheet_block(&gate, lit));
            }
            assert!(gate.frame().all(|(pos, _)| matches!(island.get(pos), OBSIDIAN | CRYING_OBSIDIAN)));
        }
    }

    #[test]
    fn island_chunks() {
        // All sixteen uncompressed packets, including empty chunks and the full lighting arrays.
        // Update the digest deliberately whenever the island changes.
        let bytes: Vec<_> = chunks(-64, 24, 7, &[true]).iter().flat_map(|p| p.raw.iter().copied()).collect();
        assert_eq!(format!("{:x}", md5::compute(bytes)), "453b85d36502d2b278d2640477510ad6");
    }
}
