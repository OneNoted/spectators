//! The map beside each gate: what lies around the feed's subject right now, drawn the way the
//! game draws a map item and hung as four maps in glowing frames, with an arrow where the
//! subject stands.
//!
//! A [`Painter`] draws a feed's [`Picture`] from the chunks its subject has loaded; each session
//! keeps what its client is [`Shown`] and sends only the pixels that changed.

use super::layout::Gate;
use super::NAME;
use crate::hub::{Feed, Hub};
use crate::protocol::codec::{decompress, split_id, Reader};
use crate::protocol::ids::{data as D, entity_type, play};
use crate::protocol::packets::{self as pk, Data, MapPatch};
use crate::protocol::Pkt;
use crate::world::{Pose, World};
use bytes::Bytes;
use spectators_atlas::{blocks::Blocks, summary, ChunkData, DimInfo, Overlay};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// A picture is this many blocks across, a pixel for each: two maps by two.
pub const SIDE: usize = 256;
/// One map item.
const MAP: usize = 128;
/// A picture's middle sits on this grid, so that it holds still while the subject walks about.
const GRID: f64 = 64.0;
/// How far the subject may stray from the middle before the picture follows.
const SLACK: f64 = 48.0;
/// How often the pictures are redrawn while someone is there to look.
const EVERY: Duration = Duration::from_secs(2);
/// The game's map colour for water, which it shades by depth instead of by slope.
const WATER: u8 = 12;

/// A gate's four frames, and the maps in them, are numbered from here.
fn frame_id(gate: &Gate, quarter: usize) -> i32 {
    NAME.id + 200 + (gate.slot * 4 + quarter) as i32
}
fn map_id(gate: &Gate, quarter: usize) -> i32 {
    NAME.id + (gate.slot * 4 + quarter) as i32
}

/// The land around a subject from above, north up.
#[derive(Debug, PartialEq)]
pub struct Picture {
    pub dimension: String,
    /// The block in the middle.
    pub centre: (i32, i32),
    /// A map colour for every block, row by row from the north-west corner; 0 where nothing is known.
    pub pixels: Vec<u8>,
}

/// The subject's arrow: which of the four maps it is on, where (in half pixels from that map's
/// middle) and which way it points (in sixteenths of a turn).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    quarter: usize,
    x: i8,
    y: i8,
    turn: u8,
}

impl Picture {
    fn marker(&self, dimension: &str, pose: &Pose) -> Option<Marker> {
        let side = SIDE as f64;
        let (x, z) = (pose.x - f64::from(self.centre.0) + side / 2.0, pose.z - f64::from(self.centre.1) + side / 2.0);
        if dimension != self.dimension || !(0.0..side).contains(&x) || !(0.0..side).contains(&z) {
            return None;
        }
        let half = MAP as f64;
        let within = |v: f64| ((v % half - half / 2.0) * 2.0).clamp(-128.0, 127.0) as i8;
        let turn = ((f64::from(pose.yaw).rem_euclid(360.0) + 8.0) * 16.0 / 360.0) as u8 & 15;
        Some(Marker { quarter: usize::from(z >= half) * 2 + usize::from(x >= half), x: within(x), y: within(z), turn })
    }

    fn pixel(&self, quarter: usize, x: usize, y: usize) -> u8 {
        self.pixels[(quarter / 2 * MAP + y) * SIDE + quarter % 2 * MAP + x]
    }
}

/// The part of one map that differs between two pictures: its corner, its width and its colours.
fn difference(was: Option<&Picture>, now: Option<&Picture>, quarter: usize) -> Option<(u8, u8, u8, Vec<u8>)> {
    let pixel = |p: Option<&Picture>, x, y| p.map_or(0, |p| p.pixel(quarter, x, y));
    let (mut x0, mut y0, mut x1, mut y1) = (MAP, MAP, 0, 0);
    for y in 0..MAP {
        for x in 0..MAP {
            if pixel(was, x, y) != pixel(now, x, y) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    if x0 > x1 {
        return None;
    }
    let colors = (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| pixel(now, x, y))).collect();
    Some((x0 as u8, y0 as u8, (x1 - x0 + 1) as u8, colors))
}

/// What a client has on one gate's board.
pub struct Shown {
    picture: Option<Arc<Picture>>,
    marker: Option<Marker>,
}

/// A feed's picture as it stands, and where its subject is on it.
pub fn view(feed: &Feed) -> (Option<Arc<Picture>>, Option<Marker>) {
    let picture = feed.map.lock().unwrap().clone();
    let w = feed.world.state();
    let marker = match (&picture, &w.pose) {
        (Some(picture), Some(pose)) if w.ready => picture.marker(&w.dimension, pose),
        _ => None,
    };
    (picture, marker)
}

/// What a client needs to bring one gate's maps up to date: the frames if it has none yet, then
/// the pixels that changed and the arrow if it moved.
pub fn update(gate: &Gate, shown: &mut Option<Shown>, picture: Option<Arc<Picture>>, marker: Option<Marker>) -> Vec<Pkt> {
    let mut out = Vec::new();
    let first = shown.is_none();
    if first {
        for (quarter, (x, y, z)) in gate.maps().into_iter().enumerate() {
            let id = frame_id(gate, quarter);
            let uuid = 0x5bec7a70_0000_4000_8000_000000000000 | (id as u32 as u128) << 16;
            let (x, y, z) = (f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5);
            out.push(pk::add_entity_with(id, uuid, entity_type::GLOW_ITEM_FRAME, x, y, z, 0.0, 0.0, gate.facing()));
            let data =
                [(D::HANGING_DIRECTION, Data::Direction(gate.facing())), (D::FRAME_ITEM, Data::Item(pk::map_stack(map_id(gate, quarter))))];
            out.push(pk::entity_data(id, &data));
        }
    }
    let was = shown.get_or_insert(Shown { picture: None, marker: None });
    let same = match (&was.picture, &picture) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    for quarter in 0..4 {
        let mut patch = if same { None } else { difference(was.picture.as_deref(), picture.as_deref(), quarter) };
        if first && patch.is_none() {
            // A map shows in its frame only once the client has been told something about it.
            patch = Some((0, 0, 1, vec![picture.as_ref().map_or(0, |p| p.pixel(quarter, 0, 0))]));
        }
        let here = |m: Option<Marker>| m.filter(|m| m.quarter == quarter);
        if patch.is_none() && here(was.marker) == here(marker) {
            continue;
        }
        let patch = patch.as_ref().map(|(x, y, width, colors)| MapPatch { x: *x, y: *y, width: *width, colors });
        out.push(pk::map_item_data(map_id(gate, quarter), here(marker).map(|m| (m.x, m.y, m.turn)), patch));
    }
    *was = Shown { picture, marker };
    out
}

/// A chunk as the picture needs it: each column's colour, height and depth of water.
struct Land {
    color: [u8; 256],
    height: [i16; 256],
    depth: [u8; 256],
}

struct Tile {
    /// What the land was read from: the chunk's packet and how it has changed since.
    frame: Bytes,
    patched: (usize, usize),
    /// `None` for a chunk that can't be read.
    land: Option<Box<Land>>,
}

/// How a chunk's updates stand: they only ever grow or get a new last one.
fn patched(patches: &[Pkt]) -> (usize, usize) {
    (patches.len(), patches.last().map_or(0, |p| Arc::as_ptr(p) as usize))
}

fn read(frame: &Bytes, patches: &[Pkt], info: DimInfo) -> Option<Box<Land>> {
    let mut r = Reader::new(frame);
    let n = usize::try_from(r.varint().ok()?).ok()?;
    if n != frame.len() - r.pos {
        return None;
    }
    let raw = decompress(frame.slice(r.pos..)).ok()?;
    let (_, body) = split_id(&raw).filter(|(id, _)| *id == play::LEVEL_CHUNK_WITH_LIGHT)?;
    let chunk = ChunkData::parse(body, info).ok()?;
    let blocks = Blocks::get();
    let overlay: Overlay = patches
        .iter()
        .filter(|p| p.id() == play::BLOCK_UPDATE)
        .filter_map(|p| {
            let mut r = Reader::new(p.body());
            let pos = r.i64().ok()?;
            let state = u32::try_from(r.varint().ok()?).ok().filter(|s| (*s as usize) < blocks.state_count())?;
            Some(((pos >> 38) as i32, ((pos << 52) >> 52) as i32, ((pos << 26) >> 38) as i32, state))
        })
        .collect();
    let columns = summary::summarize(&chunk, Some(&overlay));
    let mut land = Box::new(Land { color: [0; 256], height: columns.height, depth: columns.depth });
    for i in 0..256 {
        if columns.depth[i] > 0 {
            land.color[i] = WATER;
            continue;
        }
        let (x, z) = (i % 16, i / 16);
        let state = |y: i32| overlay.get(chunk.x * 16 + x as i32, y, chunk.z * 16 + z as i32).unwrap_or_else(|| chunk.state(x, y, z));
        let mut y = i32::from(columns.height[i]);
        let mut color = blocks.map_color(u32::from(columns.block[i]));
        // Glass, a torch, a rail: a map shows what they stand on.
        while color == 0 && y > info.min_y {
            y -= 1;
            color = blocks.map_color(state(y));
        }
        land.color[i] = color;
        land.height[i] = y as i16;
    }
    Some(land)
}

/// Draws one feed's picture, remembering the chunks it has already read.
#[derive(Default)]
pub struct Painter {
    dimension: String,
    centre: Option<(i32, i32)>,
    tiles: HashMap<(i32, i32), Tile>,
}

impl Painter {
    /// Redraw the feed's map from the chunks its subject has loaded. An offline feed keeps the
    /// picture it had: where its subject was last seen.
    pub fn paint(&mut self, feed: &Feed) {
        let (dimension, info, centre, chunks) = {
            let mut w = feed.world.state();
            let World { terrain, dimension, dim_info, pose, ready, .. } = &mut *w;
            let (true, Some(info), Some(pose)) = (*ready, *dim_info, *pose) else {
                return self.tiles.clear();
            };
            let centre = self.centre_for(dimension, &pose);
            // the picture's sixteen chunks each way, and the row north of it that shades its top edge
            let chunks = terrain.live_near(dimension, (centre.0 >> 4, centre.1 >> 4), 9, &mut HashSet::new(), usize::MAX);
            (dimension.clone(), info, centre, chunks)
        };
        let picture = self.draw(dimension, info, centre, chunks);
        let mut map = feed.map.lock().unwrap();
        if map.as_deref() != Some(&picture) {
            *map = Some(Arc::new(picture));
        }
    }

    /// The picture stays where it is while the subject is well inside it.
    fn centre_for(&self, dimension: &str, pose: &Pose) -> (i32, i32) {
        let near = |c: i32, v: f64| (v - f64::from(c)).abs() <= SLACK;
        match self.centre {
            Some(c) if self.dimension == dimension && near(c.0, pose.x) && near(c.1, pose.z) => c,
            _ => (((pose.x / GRID).round() * GRID) as i32, ((pose.z / GRID).round() * GRID) as i32),
        }
    }

    fn draw(&mut self, dimension: String, info: DimInfo, centre: (i32, i32), chunks: Vec<((i32, i32), Bytes, Vec<Pkt>)>) -> Picture {
        if self.dimension != dimension {
            self.tiles.clear();
        }
        let live: HashSet<_> = chunks.iter().map(|(pos, ..)| *pos).collect();
        self.tiles.retain(|pos, _| live.contains(pos));
        for (pos, frame, patches) in chunks {
            let patched = patched(&patches);
            let known = self
                .tiles
                .get(&pos)
                .is_some_and(|t| t.patched == patched && t.frame.as_ptr() == frame.as_ptr() && t.frame.len() == frame.len());
            if !known {
                let land = read(&frame, &patches, info);
                self.tiles.insert(pos, Tile { frame, patched, land });
            }
        }
        let half = (SIDE / 2) as i32;
        let (west, north) = (centre.0 - half, centre.1 - half);
        let land = |x: i32, z: i32| self.tiles.get(&(x, z)).and_then(|t| t.land.as_deref());
        let mut pixels = vec![0; SIDE * SIDE];
        for cz in 0..SIDE / 16 {
            for cx in 0..SIDE / 16 {
                let (chunk_x, chunk_z) = ((west >> 4) + cx as i32, (north >> 4) + cz as i32);
                let Some(here) = land(chunk_x, chunk_z) else { continue };
                let above = land(chunk_x, chunk_z - 1);
                for i in 0..256 {
                    let (x, z) = (i % 16, i / 16);
                    let color = here.color[i];
                    if color == 0 {
                        continue;
                    }
                    // the game's three shades: 0 dark, 1 plain, 2 light
                    let shade = if here.depth[i] > 0 {
                        // deeper water is darker, dithered in a checkerboard
                        let checker = (chunk_x * 16 + x as i32 + chunk_z * 16 + z as i32) & 1;
                        match f64::from(here.depth[i]) * 0.1 + f64::from(checker) * 0.2 {
                            d if d < 0.5 => 2,
                            d if d > 0.9 => 0,
                            _ => 1,
                        }
                    } else {
                        // land is lit from the north: a step up is light, a step down is dark
                        let north = match (z, above) {
                            (1.., _) => Some(i - 16).filter(|n| here.color[*n] != 0).map(|n| here.height[n]),
                            (0, Some(above)) => Some(240 + x).filter(|n| above.color[*n] != 0).map(|n| above.height[n]),
                            (0, None) => None,
                        };
                        match north {
                            Some(n) if here.height[i] > n => 2,
                            Some(n) if here.height[i] < n => 0,
                            _ => 1,
                        }
                    };
                    pixels[(cz * 16 + z) * SIDE + cx * 16 + x] = color * 4 + shade;
                }
            }
        }
        self.dimension = dimension.clone();
        self.centre = Some(centre);
        Picture { dimension, centre, pixels }
    }
}

/// Keep every feed's picture drawn while someone is in the lobby to look at it.
pub async fn painter(hub: Arc<Hub>) {
    let mut painters: Vec<Painter> = hub.feeds.iter().map(|_| Painter::default()).collect();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if hub.lobby.state().is_empty() {
            // nobody to draw for: let go of the chunks
            painters.iter_mut().for_each(|p| p.tiles.clear());
            continue;
        }
        for (feed, slot) in hub.feeds.iter().zip(&mut painters) {
            // Reading chunks is real work, and a chunk that trips the reader mustn't take the lobby with it.
            let (feed, mut painter) = (feed.clone(), std::mem::take(slot));
            let drawn = tokio::task::spawn_blocking(move || {
                painter.paint(&feed);
                painter
            });
            match drawn.await {
                Ok(painter) => *slot = painter,
                Err(e) => tracing::warn!("couldn't draw a feed's map: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::structure::Structure;
    use crate::protocol::ids::block::*;

    const INFO: DimInfo = DimInfo { min_y: -64, height: 384, has_ceiling: false };
    // map colours
    const GRASS: u8 = 1;
    const STONE_GREY: u8 = 11;
    // block states only this test builds with: `water[level=0]` and `glass`
    const WATER_BLOCK: u32 = 89;
    const GLASS: u32 = 661;

    /// The chunks around the origin as a feed's terrain would hand them over.
    fn chunks(land: &Structure) -> Vec<((i32, i32), Bytes, Vec<Pkt>)> {
        let packets = land.chunks(-2..=1, 24, 0);
        let places = (-2..=1).flat_map(|x| (-2..=1).map(move |z| (x, z)));
        places.zip(packets).map(|(pos, p)| (pos, p.framed().clone(), Vec::new())).collect()
    }
    fn draw(painter: &mut Painter, chunks: Vec<((i32, i32), Bytes, Vec<Pkt>)>) -> Picture {
        painter.draw("minecraft:overworld".into(), INFO, (0, 0), chunks)
    }
    /// The pixel for a block.
    fn at(p: &Picture, x: i32, z: i32) -> (u8, u8) {
        let v = p.pixels[((z - p.centre.1 + 128) * 256 + x - p.centre.0 + 128) as usize];
        (v / 4, v % 4)
    }
    /// A meadow with a stone step, a pond that deepens eastwards, and a glass roof.
    fn meadow() -> Structure {
        let mut land = Structure::new(-64);
        land.fill((-32, 63, -32), (31, 63, 31), GRASS_BLOCK);
        land.fill((-10, 64, -10), (-5, 64, -8), STONE);
        for depth in 1..=12 {
            land.fill((depth, 64 - depth, 4), (depth, 63, 9), WATER_BLOCK);
        }
        land.fill((-20, 70, 10), (-18, 70, 12), GLASS);
        land
    }

    #[test]
    fn a_picture_is_drawn_like_a_map_item() {
        let p = draw(&mut Painter::default(), chunks(&meadow()));
        // flat grass is the plain shade; where no chunk is known the map is blank
        assert_eq!(at(&p, 0, 0), (GRASS, 1));
        assert_eq!(at(&p, 40, 0), (0, 0));
        assert_eq!(at(&p, -100, -100), (0, 0));
        // nothing is known north of the northernmost row, so it is plain too
        assert_eq!(at(&p, 0, -32), (GRASS, 1));
        // a step up from the north is light, the top is plain, the step back down is dark
        assert_eq!([at(&p, -7, -10), at(&p, -7, -9), at(&p, -7, -7)], [(STONE_GREY, 2), (STONE_GREY, 1), (GRASS, 0)]);
        // water goes from light to dark with depth, through a checkerboard
        assert_eq!([at(&p, 1, 4), at(&p, 2, 4), at(&p, 2, 5)], [(WATER, 2); 3]);
        assert_eq!([at(&p, 4, 4), at(&p, 4, 5)], [(WATER, 2), (WATER, 1)]);
        assert_eq!([at(&p, 6, 4), at(&p, 6, 5)], [(WATER, 1); 2]);
        assert_eq!([at(&p, 8, 4), at(&p, 8, 5)], [(WATER, 1), (WATER, 0)]);
        assert_eq!([at(&p, 12, 4), at(&p, 12, 5)], [(WATER, 0); 2]);
        // glass has no colour of its own: the grass under it shows, at the grass's own height
        assert_eq!([at(&p, -19, 10), at(&p, -19, 11), at(&p, -19, 13)], [(GRASS, 1); 3]);
    }

    #[test]
    fn a_changed_block_redraws_only_its_chunk() {
        let mut painter = Painter::default();
        let land = meadow();
        let loaded = chunks(&land);
        let before = draw(&mut painter, loaded.clone());
        let lands = |p: &Painter| -> HashMap<(i32, i32), *const Land> {
            p.tiles.iter().map(|(pos, t)| (*pos, std::ptr::from_ref(t.land.as_deref().unwrap()))).collect()
        };
        let read_before = lands(&painter);
        // the same chunks again are not read again
        assert!(draw(&mut painter, loaded.clone()) == before);
        assert_eq!(lands(&painter), read_before);
        // a block placed since, as the feed reports it
        let mut changed = loaded;
        let spot = changed.iter_mut().find(|(pos, ..)| *pos == (0, 0)).unwrap();
        spot.2.push(pk::block_update(3, 64, 1, STONE));
        let after = draw(&mut painter, changed);
        assert_eq!(at(&after, 3, 1), (STONE_GREY, 2));
        assert_eq!(at(&after, 3, 2), (GRASS, 0));
        let differing = before.pixels.iter().zip(&after.pixels).filter(|(a, b)| a != b).count();
        assert_eq!(differing, 2);
        // only the chunk that changed was read again
        let read_after = lands(&painter);
        let reread: Vec<_> = read_before.keys().filter(|pos| read_before[pos] != read_after[pos]).collect();
        assert_eq!(reread, [&(0, 0)]);
    }

    #[test]
    fn only_the_changed_part_of_a_map_is_sent() {
        let gate = super::super::layout::gates(1)[0];
        let blank = Picture { dimension: "minecraft:overworld".into(), centre: (0, 0), pixels: vec![0; SIDE * SIDE] };
        let mut shown = None;
        // nothing drawn yet: four frames, and a word about each map so that it shows at all
        let first = update(&gate, &mut shown, None, None);
        assert_eq!(
            first.iter().map(|p| p.id()).collect::<Vec<_>>(),
            [[play::ADD_ENTITY, play::SET_ENTITY_DATA]; 4].concat().into_iter().chain([play::MAP_ITEM_DATA; 4]).collect::<Vec<_>>()
        );
        assert!(update(&gate, &mut shown, None, None).is_empty());

        // a picture with a patch of colour across the middle: each map gets its corner of it
        let mut picture = blank;
        for z in 126..130 {
            for x in 120..131 {
                picture.pixels[z * SIDE + x] = 4;
            }
        }
        let picture = Arc::new(picture);
        let sent = update(&gate, &mut shown, Some(picture.clone()), None);
        let patches: Vec<_> = sent.iter().map(|p| p.body()[..9].to_vec()).collect();
        let id = |quarter| {
            let mut b = bytes::BytesMut::new();
            use crate::protocol::codec::WireWrite;
            b.put_varint(map_id(&gate, quarter));
            b.to_vec()
        };
        // map id, scale, locked, decorations (none), then width, height, x, y
        let expect = |quarter, rect: [u8; 4]| [id(quarter), vec![0, 1, 1, 0], rect.to_vec()].concat()[..9].to_vec();
        assert_eq!(patches, [expect(0, [8, 2, 120, 126]), expect(1, [3, 2, 0, 126]), expect(2, [8, 2, 120, 0]), expect(3, [3, 2, 0, 0])]);
        // the same picture again: nothing
        assert!(update(&gate, &mut shown, Some(picture.clone()), None).is_empty());

        // the arrow appears on one map, moves to another, and goes
        let pose = |x: f64, z: f64, yaw: f32| Pose { x, y: 64.0, z, yaw, pitch: 0.0, on_ground: true };
        let here = picture.marker("minecraft:overworld", &pose(-10.5, 20.0, 90.0)).unwrap();
        assert_eq!(here, Marker { quarter: 2, x: 107, y: -88, turn: 4 });
        assert_eq!(picture.marker("minecraft:the_nether", &pose(0.0, 0.0, 0.0)), None);
        assert_eq!(picture.marker("minecraft:overworld", &pose(128.0, 0.0, 0.0)), None);
        assert_eq!(update(&gate, &mut shown, Some(picture.clone()), Some(here)).len(), 1);
        let there = picture.marker("minecraft:overworld", &pose(5.0, 20.0, -90.0)).unwrap();
        assert_eq!((there.quarter, there.turn), (3, 12));
        assert_eq!(update(&gate, &mut shown, Some(picture.clone()), Some(there)).len(), 2);
        assert_eq!(update(&gate, &mut shown, Some(picture), None).len(), 1);
    }

    #[test]
    fn the_picture_follows_its_subject_in_strides() {
        let mut painter = Painter::default();
        let pose = |x: f64, z: f64| Pose { x, y: 64.0, z, yaw: 0.0, pitch: 0.0, on_ground: true };
        let dim = "minecraft:overworld";
        assert_eq!(painter.centre_for(dim, &pose(30.0, -40.0)), (0, -64));
        painter.dimension = dim.into();
        painter.centre = Some((0, -64));
        // wandering about the middle doesn't move it
        assert_eq!(painter.centre_for(dim, &pose(47.0, -20.0)), (0, -64));
        assert_eq!(painter.centre_for(dim, &pose(49.0, -20.0)), (64, 0));
        // another dimension is another picture
        assert_eq!(painter.centre_for("minecraft:the_nether", &pose(10.0, -60.0)), (0, -64));
        assert_eq!(painter.centre_for("minecraft:the_nether", &pose(40.0, 10.0)), (64, 0));
    }
}
