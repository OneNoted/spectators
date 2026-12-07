//! Where everything in the hub stands. Every position the lobby uses is worked out here, so the
//! island's blocks, its floating labels and the session's "did they walk into a gate?" check can't
//! drift apart. `sketch.txt` next to this file is a top-down drawing of the result, held to the
//! code by a test.
//!
//! The hub is a round plaza centred on the block corner (0, 0), mirror-symmetric in x. North is
//! -z; bearings are degrees clockwise from north. Newcomers land south of the middle, facing
//! north, and every feed has a gate on the rim: one feed puts its gate due north, more fan out
//! to both sides in the order the feeds are configured, left to right as you arrive.

use crate::protocol::ids::direction;
use crate::world::Pose;

/// The plaza's top layer; players stand one block above.
pub const FLOOR: i32 = 100;
/// Below this, you've fallen off the island.
pub const VOID: f64 = 84.0;
/// The plaza covers every block whose middle is closer to the centre than this.
pub const RADIUS: f64 = 16.5;
/// How far the gates stand from the centre.
const GATE_RADIUS: f64 = 14.0;
/// Degrees between neighbouring gates: 7.3 blocks at `GATE_RADIUS`, for a frame four blocks wide.
const GATE_STEP: f64 = 30.0;
/// A full circle of gates, less the gap behind the landing spot. Feeds beyond this have no gate
/// and are reached from the feed list.
pub const MAX_GATES: usize = 12;

/// Where newcomers land: south of the centre, looking north across it. From here the title over
/// the centre is in view without looking up, and the northern gates show beneath the centrepiece.
pub const SPAWN: Pose = Pose { x: 0.0, y: FLOOR as f64 + 1.0, z: 8.5, yaw: 180.0, pitch: 0.0, on_ground: true };

/// The stepping stones to the lookout start beyond the south rim and climb east around the island.
const STAIR_RADIUS: f64 = 17.5;
const STAIR_STEPS: i32 = 15;
const STAIR_STEP: f64 = 9.5;

type Block = (i32, i32, i32);

/// A feed's portal: an upright frame around a sheet two blocks wide and three tall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate {
    /// Which feed it leads to (`Hub::feeds[slot]`).
    pub slot: usize,
    pub bearing: f64,
    /// The sheet runs east-west (the gate faces north or south); otherwise north-south.
    pub along_x: bool,
    /// The sheet's lowest block with the smallest coordinates.
    base: Block,
    /// One step from the sheet towards the middle of the plaza.
    inward: (i32, i32),
}

/// The block column a coordinate falls in, mirrored around zero like the island itself.
fn column(v: f64) -> i32 {
    if v >= 0.0 {
        v.floor() as i32
    } else {
        -1 - (-v).floor() as i32
    }
}

/// The gates for a cam with this many feeds.
pub fn gates(feeds: usize) -> Vec<Gate> {
    let n = feeds.min(MAX_GATES);
    (0..n)
        .map(|slot| {
            let bearing = (slot as f64 - (n as f64 - 1.0) / 2.0) * GATE_STEP;
            let (sin, cos) = bearing.to_radians().sin_cos();
            let (x, z) = (GATE_RADIUS * sin, -GATE_RADIUS * cos);
            // A frame is axis-aligned: it turns its face to whichever side is nearer the centre.
            let along_x = cos.abs() + 1e-9 >= sin.abs();
            let (base, inward) = if along_x {
                ((x.round() as i32 - 1, FLOOR + 1, column(z)), (0, if z < 0.0 { 1 } else { -1 }))
            } else {
                ((column(x), FLOOR + 1, z.round() as i32 - 1), (if x < 0.0 { 1 } else { -1 }, 0))
            };
            Gate { slot, bearing, along_x, base, inward }
        })
        .collect()
}

/// The gate someone standing here is in, if any.
pub fn gate_at(feeds: usize, at: &Pose) -> Option<Gate> {
    gates(feeds).into_iter().find(|g| g.contains(at.x, at.y, at.z))
}

impl Gate {
    /// A block of the gate's plane: `along` steps along the sheet, `up` blocks above its foot.
    fn block(&self, along: i32, up: i32) -> Block {
        let (x, y, z) = self.base;
        if self.along_x {
            (x + along, y + up, z)
        } else {
            (x, y + up, z + along)
        }
    }
    /// The six blocks that hold the portal while the feed is live.
    pub fn sheet(&self) -> impl Iterator<Item = Block> + '_ {
        (0..3).flat_map(move |up| (0..2).map(move |along| self.block(along, up)))
    }
    /// The frame around the sheet, with whether each block is a corner. Its bottom row is part of the floor.
    pub fn frame(&self) -> impl Iterator<Item = (Block, bool)> + '_ {
        (-1..=3).flat_map(move |up| {
            (-1..=2)
                .filter(move |along| up == -1 || up == 3 || *along == -1 || *along == 2)
                .map(move |along| (self.block(along, up), (up == -1 || up == 3) && (along == -1 || along == 2)))
        })
    }
    /// Whether feet at this spot are inside the sheet.
    pub fn contains(&self, x: f64, y: f64, z: f64) -> bool {
        let (bx, by, bz) = (f64::from(self.base.0), f64::from(self.base.1), f64::from(self.base.2));
        let (along, across) = if self.along_x { (x - bx, z - bz) } else { (z - bz, x - bx) };
        (0.0..2.0).contains(&along) && (0.1..0.9).contains(&across) && (by - 0.5..by + 3.0).contains(&y)
    }
    /// The middle of the sheet, at floor height.
    fn middle(&self) -> (f64, f64) {
        let (x, _, z) = self.base;
        if self.along_x {
            (f64::from(x) + 1.0, f64::from(z) + 0.5)
        } else {
            (f64::from(x) + 0.5, f64::from(z) + 1.0)
        }
    }
    /// Where the gate's label hangs: centred above the frame.
    pub fn label(&self) -> (f64, f64, f64) {
        let (x, z) = self.middle();
        (x, f64::from(FLOOR) + 5.35, z)
    }
    /// Standing in front of the gate, `distance` blocks into the plaza, with your back to it.
    pub fn front(&self, distance: f64) -> Pose {
        let (x, z) = self.middle();
        let (dx, dz) = (f64::from(self.inward.0), f64::from(self.inward.1));
        Pose {
            x: x + dx * distance,
            y: f64::from(FLOOR) + 1.0,
            z: z + dz * distance,
            yaw: (-dx).atan2(dz).to_degrees() as f32,
            pitch: 0.0,
            on_ground: true,
        }
    }
    /// The gate's map board: a wall two blocks wide and three tall beside the frame, on the side
    /// nearer the middle of the plaza (so that it never hangs over the rim).
    pub fn board(&self) -> impl Iterator<Item = Block> + '_ {
        let side = self.board_side();
        (0..3).flat_map(move |up| side.into_iter().map(move |along| self.block(along, up)))
    }
    /// The two steps along the gate's plane that the board takes up, next to a frame post.
    fn board_side(&self) -> [i32; 2] {
        let reach = |along: i32| {
            let (x, _, z) = self.block(along, 0);
            (f64::from(x) + 0.5).hypot(f64::from(z) + 0.5)
        };
        if reach(-3) < reach(4) - 1e-9 {
            [-3, -2]
        } else {
            [3, 4]
        }
    }
    /// Where the board's four maps hang, in reading order as you stand before them: the blocks
    /// just in front of its upper two rows. North is up on a map, so they are the north-west,
    /// north-east, south-west and south-east quarters of the picture.
    pub fn maps(&self) -> [Block; 4] {
        let [a, b] = self.board_side();
        // Facing the board you look against `inward`; your left is `inward` turned a quarter.
        let left_is_further_along = if self.along_x { -self.inward.1 } else { self.inward.0 } > 0;
        let (left, right) = if left_is_further_along { (b, a) } else { (a, b) };
        [(left, 2), (right, 2), (left, 1), (right, 1)].map(|(along, up)| {
            let (x, y, z) = self.block(along, up);
            (x + self.inward.0, y, z + self.inward.1)
        })
    }
    /// The way the gate and its maps face: towards the plaza.
    pub fn facing(&self) -> i32 {
        match self.inward {
            (0, 1) => direction::SOUTH,
            (0, _) => direction::NORTH,
            (1, _) => direction::EAST,
            _ => direction::WEST,
        }
    }
    /// A spot on the floor as the gate sees it: how far in front of the sheet (negative behind
    /// it), and how far to the side of its middle.
    pub fn approach(&self, x: f64, z: f64) -> (f64, f64) {
        let (mx, mz) = self.middle();
        let (dx, dz) = (f64::from(self.inward.0), f64::from(self.inward.1));
        let (rx, rz) = (x - mx, z - mz);
        (rx * dx + rz * dz, (rx * dz - rz * dx).abs())
    }
}

/// The stepping stones up to the lookout, lowest first, and the middle of the lookout itself.
pub fn stair() -> (Vec<Block>, Block) {
    let step = |k: i32| {
        let (sin, cos) = (180.0 - f64::from(k) * STAIR_STEP).to_radians().sin_cos();
        (column(STAIR_RADIUS * sin), FLOOR + 1 + k, column(-STAIR_RADIUS * cos))
    };
    ((0..STAIR_STEPS - 1).map(step).collect(), step(STAIR_STEPS - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn gates_never_touch_and_stand_on_the_plaza() {
        for feeds in 0..=MAX_GATES + 3 {
            let gates = gates(feeds);
            assert_eq!(gates.len(), feeds.min(MAX_GATES));
            let mut taken = HashSet::new();
            for g in &gates {
                for (x, y, z) in g.frame().map(|(b, _)| b).chain(g.sheet()).chain(g.board()).chain(g.maps()) {
                    assert!(taken.insert((x, y, z)), "{feeds} feeds: two gates share {x},{y},{z}");
                    assert!((f64::from(x) + 0.5).hypot(f64::from(z) + 0.5) < RADIUS - 0.5, "{feeds} feeds: a gate hangs over the rim");
                }
                // a block of floor behind every gate, so an unlit one is a doorway and not a drop
                let behind = g.front(-1.0);
                assert!(behind.x.hypot(behind.z) < RADIUS);
            }
            // room to walk between neighbours
            for pair in gates.windows(2) {
                let (a, b) = (pair[0].front(0.0), pair[1].front(0.0));
                assert!((a.x - b.x).hypot(a.z - b.z) > 6.5, "{feeds} feeds: gates {} and {} crowd each other", pair[0].slot, pair[1].slot);
            }
        }
    }

    #[test]
    fn the_fan_is_mirrored_left_to_right() {
        for feeds in 1..=MAX_GATES {
            let gates = gates(feeds);
            let blocks = |g: &Gate| g.sheet().collect::<HashSet<_>>();
            for (g, m) in gates.iter().zip(gates.iter().rev()) {
                let mirrored: HashSet<_> = blocks(m).into_iter().map(|(x, y, z)| (-1 - x, y, z)).collect();
                assert_eq!(blocks(g), mirrored, "{feeds} feeds, gate {}", g.slot);
            }
        }
        // one feed: straight ahead of the landing spot
        let only = gates(1)[0];
        assert_eq!(only.sheet().next(), Some((-1, FLOOR + 1, -15)));
        assert!(only.along_x);
    }

    #[test]
    fn a_gate_holds_its_own_sheet_and_nothing_else() {
        for feeds in 1..=MAX_GATES {
            for g in gates(feeds) {
                for (x, y, z) in g.sheet() {
                    let feet = Pose { x: f64::from(x) + 0.5, y: f64::from(y), z: f64::from(z) + 0.5, ..SPAWN };
                    assert_eq!(gate_at(feeds, &feet).map(|g| g.slot), Some(g.slot));
                }
                // where a gate sets people down, and where it sends back those it won't take
                for distance in [1.0, 2.5] {
                    let out = g.front(distance);
                    assert_eq!(gate_at(feeds, &out), None);
                    // looking at the middle of the plaza, give or take the gate's own slant
                    let yaw = f64::from(out.yaw).to_radians();
                    let (lx, lz) = (-yaw.sin(), yaw.cos());
                    assert!(lx * -out.x + lz * -out.z > 0.5 * out.x.hypot(out.z), "{feeds} feeds, gate {}: facing away", g.slot);
                }
            }
            assert_eq!(gate_at(feeds, &SPAWN), None);
        }
    }

    #[test]
    fn maps_hang_on_the_board_in_reading_order() {
        for feeds in 1..=MAX_GATES {
            for g in gates(feeds) {
                let board: HashSet<_> = g.board().collect();
                let [nw, ne, sw, se] = g.maps();
                for (x, y, z) in [nw, ne, sw, se] {
                    assert!(board.contains(&(x - g.inward.0, y, z - g.inward.1)), "a map with nothing behind it");
                }
                assert_eq!((nw.1, ne.1, sw.1, se.1), (FLOOR + 3, FLOOR + 3, FLOOR + 2, FLOOR + 2));
                // Someone in front of the board, looking at it, has the western maps on their left.
                let viewer = g.front(3.0);
                let look = (-f64::from(g.inward.0), -f64::from(g.inward.1));
                let side = |b: Block| (f64::from(b.0) + 0.5 - viewer.x) * look.1 - (f64::from(b.2) + 0.5 - viewer.z) * look.0;
                assert!(side(nw) > side(ne) && side(sw) > side(se), "{feeds} feeds, gate {}: the maps are mirrored", g.slot);
                assert_eq!((nw.0, nw.2), (sw.0, sw.2));
            }
        }
        // the gate due north faces south, and its maps read west to east
        let only = gates(1)[0];
        assert_eq!(only.facing(), direction::SOUTH);
        assert_eq!(only.maps(), [(2, FLOOR + 3, -14), (3, FLOOR + 3, -14), (2, FLOOR + 2, -14), (3, FLOOR + 2, -14)]);
    }

    #[test]
    fn the_stair_is_climbable() {
        let (steps, lookout) = stair();
        // the first stone is a short hop from the south rim
        assert_eq!(steps[0], (0, FLOOR + 1, 17));
        for pair in steps.iter().chain([&lookout]).collect::<Vec<_>>().windows(2) {
            let ((x0, y0, z0), (x1, y1, z1)) = (*pair[0], *pair[1]);
            assert_eq!(y1 - y0, 1);
            let gap = f64::from(x1 - x0).hypot(f64::from(z1 - z0));
            assert!((2.0..=3.7).contains(&gap), "a step of {gap} blocks");
        }
    }
}
