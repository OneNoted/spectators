//! The lobby island: a pinwheel plaza floating in a sunset sky, with bounce pads, a parkour spiral
//! up to a lookout, a portal back to the subject, and a rocky underside. Built once as real chunks.

use super::structure::Structure;
use crate::protocol::ids::block::*;
use crate::protocol::Pkt;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

/// The plaza's top layer; players stand one block above.
pub const FLOOR: i32 = 100;
/// Below this, you've fallen off the island.
pub const VOID: f64 = 86.0;
/// The portal home stands on the west rim, facing the middle: its sheet fills
/// x = PORTAL_X, z in -1..=0, y in FLOOR+1..=FLOOR+3.
pub const PORTAL_X: i32 = -8;

/// Whether someone standing at this spot is in the portal sheet.
pub fn in_portal(x: f64, y: f64, z: f64) -> bool {
    let (px, floor) = (f64::from(PORTAL_X), f64::from(FLOOR));
    (px + 0.1..px + 0.9).contains(&x) && (-1.0..1.0).contains(&z) && (floor + 0.5..floor + 4.0).contains(&y)
}

pub fn chunks(min_y: i32, sections: usize, biome: i32) -> Vec<Pkt> {
    let mut b = Structure::new(min_y);
    for x in -10..=10 {
        for z in -10..=10 {
            let (fx, fz) = (x as f64 + 0.5, z as f64 + 0.5);
            let r = fx.hypot(fz);
            if r >= 9.5 {
                continue;
            }
            let sector = (((fz.atan2(fx) + PI) / TAU) * 8.0) as i32;
            let top = match r {
                r if r < 2.2 => SEA_LANTERN,
                r if r < 3.2 => AMETHYST_BLOCK,
                r if r >= 8.5 => PURPUR_BLOCK,
                r if (5.6..6.4).contains(&r) => LIGHT_BLUE_CONCRETE,
                _ if sector % 2 == 0 => WHITE_CONCRETE,
                _ => PINK_CONCRETE,
            };
            b.place((x, FLOOR, z), top);
            // a rough cone of rock underneath
            let depth = ((9.5 - r) * 1.1) as i32 + 1;
            for d in 1..=depth.min(10) {
                let rock = match d {
                    1 => MOSS_BLOCK,
                    _ if (x * 7 + z * 13 + d * 3).rem_euclid(5) == 0 => TUFF,
                    d if d > 5 => ANDESITE,
                    _ => STONE,
                };
                b.place((x, FLOOR - d, z), rock);
            }
        }
    }
    b.ring((0, FLOOR, 0), 6.6, 4, FRAC_PI_4, SLIME_BLOCK);
    b.ring((0, FLOOR + 1, 0), 8.9, 8, PI / 8.0, END_ROD);
    // a parkour spiral climbing one block per step to a lookout
    let steps = 15;
    let mut last = (0, 0, 0);
    for k in 0..steps {
        let a = -FRAC_PI_2 + k as f64 * 0.28;
        let pos = ((10.5 * a.cos()).floor() as i32, FLOOR + 1 + k, (10.5 * a.sin()).floor() as i32);
        b.place(pos, if k % 3 == 2 { PEARLESCENT_FROGLIGHT } else { PURPUR_PILLAR });
        last = pos;
    }
    let (x, y, z) = last;
    b.fill((x - 1, y, z - 1), (x + 1, y, z + 1), CALCITE);
    b.place((x, y + 1, z), END_ROD);
    // the portal: an obsidian frame with crying corners around a 2x3 sheet
    let px = PORTAL_X;
    b.fill((px, FLOOR, -2), (px, FLOOR + 4, 1), OBSIDIAN);
    for (y, z) in [(FLOOR, -2), (FLOOR, 1), (FLOOR + 4, -2), (FLOOR + 4, 1)] {
        b.place((px, y, z), CRYING_OBSIDIAN);
    }
    b.fill((px, FLOOR + 1, -1), (px, FLOOR + 3, 0), NETHER_PORTAL_Z);
    b.chunks(-2..=1, sections, biome)
}

#[test]
fn island_chunks() {
    // All sixteen uncompressed packets, including empty chunks and the full lighting arrays.
    // Update the digest deliberately whenever the island changes.
    let bytes: Vec<_> = chunks(-64, 24, 7).iter().flat_map(|p| p.raw.iter().copied()).collect();
    assert_eq!(format!("{:x}", md5::compute(bytes)), "bb6d5db854126f248b2e6ed350540a84");
}
