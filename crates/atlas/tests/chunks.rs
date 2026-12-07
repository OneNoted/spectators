mod support;
use spectators_atlas::{
    blocks::Blocks,
    chunk::*,
    poi::{kinds, scan},
    summary::{summarize, FLOOR},
};
use support::*;

const DIM: DimInfo = DimInfo { min_y: -64, height: 32, has_ceiling: false };
const VANILLA: &[u8] = include_bytes!("fixtures/vanilla-26.3.chunk");
const LIT: &[u8] = include_bytes!("fixtures/vanilla-26.3.lit-chunk");
const LIGHT: &[u8] = include_bytes!("fixtures/vanilla-26.3.light");

#[test]
fn jar_packet_and_spawner() {
    let c = ChunkData::parse(VANILLA, DIM).unwrap();
    assert_eq!((c.x, c.z, c.sections()), (-3, 5, 2));
    assert_eq!(c.state(2, -47, 5), state("spawner"));
    assert_eq!(c.state(2, -46, 5), state("water"));
    assert_eq!(c.state(2, -48, 5), 0);
    let be = c.block_entities().next().unwrap();
    assert_eq!((be.x, be.y, be.z), (-46, -47, 85));
    assert_eq!(be.nbt[0], 10);
    let pois = scan(&c, None);
    assert_eq!(pois.len(), 1);
    assert_eq!((&kinds()[pois[0].kind as usize][..], pois[0].detail.as_str(), pois[0].count), ("spawner", "blaze", 1));
    let columns = summarize(&c, None);
    assert_eq!((columns.block[82], columns.height[82], columns.depth[82]), (state("spawner") as u16, -46, 1));
    assert_eq!((columns.block[83], columns.height[83]), (state("stone") as u16, -49));
    let replaced = Overlay::new([(-46, -47, 85, state("dirt"))]);
    assert!(scan(&c, Some(&replaced)).is_empty());
}

#[test]
fn every_state_and_biome_in_packed_containers() {
    let ids: Vec<_> = (0..41).map(|i| i * 19).collect();
    for (width, effective, direct) in [
        (1, 4, false),
        (5, 5, false),
        (6, 6, false),
        (7, 7, false),
        (8, 8, false),
        (9, 9, true),
        (15, 15, true),
        (16, 16, true),
        (32, 32, true),
    ] {
        let palette = if direct { &[][..] } else { &ids[..ids.len().min(1 << effective)] };
        let limit = if direct { 1usize << width.min(16) } else { palette.len() };
        let mut cells: Vec<_> = (0..4096).map(|i| ((i * 311) % limit.min(Blocks::get().state_count())) as u32).collect();
        if width == 16 {
            cells[4095] = 35722;
        }
        for b in 0..=5 {
            let b_ids = &[42, 13, 256, 500, 12, 17, 1, 7][..(1usize << b).min(8)];
            let indices: Vec<_> = (0..64).map(|i| (i % (1 << b)) as u32).collect();
            let biomes = if b == 0 { single(42) } else { packed(b, b, if b <= 3 { b_ids } else { &[] }, &indices) };
            let mut sections = Vec::new();
            section(&mut sections, 4000, 0, &packed(width, effective, palette, &cells), &biomes);
            let data = packet(&sections, &[0]);
            let c = ChunkData::parse(&data, DimInfo { height: 16, ..DIM }).unwrap();
            for (i, &v) in cells.iter().enumerate() {
                let (x, y, z) = (i % 16, i as i32 / 256 - 64, (i / 16) % 16);
                assert_eq!(c.state(x, y, z), if direct { v } else { palette[v as usize] });
                let bi = indices[((y + 64) as usize / 4) * 16 + z / 4 * 4 + x / 4] as usize;
                assert_eq!(c.biome(x, y, z), if b > 3 { bi as u32 } else { b_ids[bi] });
            }
            for (x, y, z) in [(2, i32::MAX, 0), (2, i32::MIN, 0), (usize::MAX, -64, 16), (0, -48, 0)] {
                assert_eq!(c.state(x, y, z), 0);
            }
        }
    }
}

#[test]
fn columns_overlay_and_palette_skipping() {
    let palette = [0, state("stone"), state("kelp"), state("water") + 2, state("red_bed") + 3, state("cave_air")];
    let mut cells = vec![0; 4096];
    for (y, x, v) in [(0, 0, 1), (3, 0, 2), (4, 0, 3), (15, 1, 1), (0, 3, 4), (1, 3, 4), (0, 4, 5)] {
        cells[y * 256 + x] = v;
    }
    let mut sections = vec![];
    section(&mut sections, 6, 2, &packed(4, 4, &palette, &cells), &single(300));
    section(&mut sections, 0, 0, &single(state("void_air")), &single(17));
    let data = packet(&sections, &[0]);
    let c = ChunkData::parse(&data, DIM).unwrap();
    assert!(c.palette_contains(|id| id == palette[4]));
    assert!(!c.palette_contains(|id| id == state("purpur_block")));
    let out = summarize(&c, None);
    assert_eq!((out.height[0], out.depth[0], out.block[0], out.biome[0]), (-60, 2, 1, 255));
    assert_eq!((out.height[1], out.depth[1]), (-49, 0));
    assert_eq!((out.height[2], out.depth[2], out.block[2]), (-64, 0, 0));
    assert_eq!((out.height[4], out.block[4]), (-64, 0));
    let overlay = Overlay::new([
        (-32, -60, -48, 0),
        (-32, -60, -48, palette[4]),
        (-29, -64, -48, 0),
        (-30, -35, -48, state("white_bed")),
        (-30, -36, -48, state("purpur_block")),
        (-16, -64, -48, palette[4]),
        (-32, -65, -48, palette[4]),
    ]);
    let out = summarize(&c, Some(&overlay));
    assert_eq!((out.height[0], out.depth[0], out.block[0]), (-60, 0, palette[4] as u16));
    assert_eq!((out.height[2], out.biome[2]), (-35, 17));
    assert_eq!(c.state(0, -60, 0), palette[3]);
    let pois = scan(&c, Some(&overlay));
    assert_eq!(pois.len(), 2);
    let bed = pois.iter().find(|p| kinds()[p.kind as usize] == "bed").unwrap();
    assert_eq!((bed.x, bed.y, bed.z, bed.count), (-29, -63, -48, 3));
    let p = pois.iter().find(|p| kinds()[p.kind as usize] == "purpur").unwrap();
    assert_eq!((p.x, p.y, p.z, p.count), (-30, -36, -48, 1));
}

#[test]
fn ceiling_air_gaps_and_saturated_water() {
    let mut sections = vec![];
    section(&mut sections, 4096, 0, &single(state("stone")), &single(1));
    section(&mut sections, 4096, 0, &single(state("bedrock")), &single(2));
    let data = packet(&sections, &[0]);
    let c = ChunkData::parse(&data, DimInfo { has_ceiling: true, ..DIM }).unwrap();
    let overlay = Overlay::new([(-32, -41, -48, state("cave_air")), (-32, -42, -48, state("kelp"))]);
    let out = summarize(&c, Some(&overlay));
    assert_eq!((out.height[0], out.depth[0], out.block[0], out.biome[0]), (-42, 1, state("bedrock") as u16, 2));
    assert_eq!((out.height[1], out.block[1]), (-64, 0));

    let mut sections = vec![];
    for _ in 0..18 {
        section(&mut sections, 4096, 4096, &single(state("seagrass")), &single(0));
    }
    let data = packet(&sections, &[0]);
    let c = ChunkData::parse(&data, DimInfo { height: 288, ..DIM }).unwrap();
    let out = summarize(&c, None);
    assert_eq!((out.height[0], out.depth[0], out.block[0]), (223, 255, 0));
    let overlay = Overlay::new([(-32, 217, -48, 0), (-32, 188, -48, state("granite"))]);
    let out = summarize(&c, Some(&overlay));
    assert_eq!((out.height[0], out.depth[0], out.block[0]), (223, 6, state("granite") as u16));
}

#[test]
fn truncation_mutation_and_malformed_fields() {
    // All six trailing light fields may be absent.
    let required = VANILLA.len() - 6;
    for n in 0..=VANILLA.len() {
        assert_eq!(ChunkData::parse(&VANILLA[..n], DIM).is_ok(), n >= required, "length {n}");
    }
    let mut rng = 7u32;
    for _ in 0..256 {
        let mut body = VANILLA.to_vec();
        for _ in 0..3 {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = (rng as usize >> 5) % body.len();
            body[i] ^= 1 << (rng & 7);
        }
        if let Ok(c) = ChunkData::parse(&body, DIM) {
            summarize(&c, None);
            scan(&c, None);
        }
    }
    let mut sections = vec![];
    section(&mut sections, 0, 0, &packed(4, 4, &[0, 1], &vec![2; 4096]), &single(0));
    assert!(ChunkData::parse(&packet(&sections, &[0]), DimInfo { height: 16, ..DIM }).is_err());
    sections.clear();
    section(&mut sections, 0, 0, &single(0), &single(0));
    for nbt in
        [&[10, 12, 0, 0, 127, 255, 255, 255][..], &[10, 9, 0, 0, 0, 127, 255, 255, 255], &[10, 255], &[11], &[10, 8, 0, 0, 0, 16, 42]]
    {
        let mut entities = vec![1, 0, 0, 0, 0];
        entities.extend_from_slice(nbt);
        assert!(ChunkData::parse(&packet(&sections, &entities), DimInfo { height: 16, ..DIM }).is_err());
    }
}

#[test]
fn entities_with_absent_or_unrelated_nbt() {
    let mut sections = Vec::new();
    section(&mut sections, 0, 0, &single(0), &single(0));
    // Spawner with a nested, unrelated id; spawner with TAG_End; chest with empty compound.
    let mut entities = vec![3, 0x14, 0xff, 0xca, 9];
    entities.extend_from_slice(b"\x0a\x0a\x00\x06entity\x08\x00\x02id\x00\x05blaze\x00\x00");
    entities.extend_from_slice(&[0x25, 0xff, 0xcb, 9, 0, 0x36, 0xff, 0xcc, 1, 10, 0]);
    let data = packet(&sections, &entities);
    let c = ChunkData::parse(&data, DimInfo { height: 16, ..DIM }).unwrap();
    let out = scan(&c, None);
    assert_eq!(
        out.iter().map(|p| (kinds()[p.kind as usize].as_str(), p.x, p.y, p.z, p.count, p.detail.as_str())).collect::<Vec<_>>(),
        // the chest's block entity alone isn't a point of interest: chests are found by their block
        [("spawner", -31, -54, -44, 1, ""), ("spawner", -30, -53, -43, 1, "")]
    );
}

#[test]
fn ceiling_scan_skips_open_sky_above_the_roof() {
    let mut sections = Vec::new();
    for id in [state("stone"), 0, state("bedrock"), 0] {
        section(&mut sections, if id == 0 { 0 } else { 4096 }, 0, &single(id), &single(0));
    }
    let body = packet(&sections, &[0]);
    let c = ChunkData::parse(&body, DimInfo { height: 64, has_ceiling: true, ..DIM }).unwrap();
    let out = summarize(&c, None);
    // stone floor, cave air, bedrock roof, open sky: the map shows the floor under the roof
    assert_eq!((out.height[0], out.block[0]), (-49, state("stone") as u16));
}

/// The light data that ends a chunk packet: a layer of sky light and one of block light, both
/// for the upper of two sections.
fn light(sky: &[u8; 2048], block: &[u8; 2048]) -> Vec<u8> {
    let mut out = vec![1, 0b0100, 1, 0b0100, 0, 0];
    for layer in [sky, block] {
        out.push(1);
        var(&mut out, 2048);
        out.extend_from_slice(layer);
    }
    out
}
fn lit(layer: &mut [u8; 2048], x: usize, y: usize, z: usize, level: u8) {
    let i = y * 256 + z * 16 + x;
    layer[i / 2] |= level << (i % 2 * 4);
}

#[test]
fn light_as_the_jar_writes_it_and_a_later_update() {
    // two sections from y=-64: the upper one starts at -48
    let mut c = ChunkData::parse(LIT, DIM).unwrap();
    assert_eq!(c.light(2, -45, 5), (15, 9));
    assert_eq!(c.light(2, -48, 5), (6, 0));
    assert_eq!(c.light(3, -48, 4), (0, 14));
    assert_eq!(c.light(2, -50, 5), (0, 0), "the lower section was sent as all dark");
    assert_eq!(c.light(2, -70, 5), (0, 0), "below the world: whatever the next layer up says");
    assert_eq!(c.light(2, -30, 5), (15, 0), "nothing was sent above the top section: open sky");
    assert_eq!((c.light(16, -45, 5), c.light(2, 5000, 5), c.light(2, -5000, 5)), ((0, 0), (15, 0), (0, 0)));
    assert_eq!(ChunkData::parse(VANILLA, DIM).unwrap().light(2, -30, 5), (0, 0), "a chunk sent without any light");

    c.relight(LIGHT).unwrap();
    assert_eq!(c.light(2, -45, 5), (15, 2), "the newer block light, the sky light as it was");
    assert_eq!(c.light(3, -48, 4), (0, 0));
    assert_eq!(c.light(0, -49, 0), (0, 11));

    // an update for another chunk, or a damaged one, changes nothing
    let mut elsewhere = LIGHT.to_vec();
    elsewhere[5] = 6;
    let mut c = ChunkData::parse(LIT, DIM).unwrap();
    assert!(c.relight(&elsewhere).is_err());
    assert!(c.relight(&LIGHT[..LIGHT.len() - 1]).is_err());
    assert_eq!(c.light(2, -45, 5), (15, 9));
    // and a chunk whose own light can't be read is still a chunk
    let c = ChunkData::parse(&LIT[..LIT.len() - 1], DIM).unwrap();
    assert_eq!((c.state(2, -47, 5), c.light(2, -45, 5)), (state("spawner"), (0, 0)));
}

#[test]
fn columns_carry_the_light_at_a_monsters_feet() {
    let mut sections = vec![];
    section(&mut sections, 4096, 0, &single(state("stone")), &single(1));
    section(&mut sections, 0, 0, &single(0), &single(1));
    let (mut sky, mut block) = ([0xff; 2048], [0; 2048]);
    lit(&mut block, 1, 0, 0, 5); // in the grass
    lit(&mut block, 1, 1, 0, 9); // and above it
    lit(&mut block, 2, 1, 0, 3); // above the leaves
    sky[0] &= 0xf0; // (0, 0, 0) of the upper section: a roof somewhere overhead
    let mut data = packet(&sections, &[0]);
    data.extend(light(&sky, &block));
    let c = ChunkData::parse(&data, DIM).unwrap();
    // the stone's top is y=-49; x runs along the first row of columns
    let overlay = Overlay::new([
        (-31, -48, -48, state("short_grass")),
        (-30, -48, -48, state("oak_leaves")),
        (-29, -48, -48, state("water")),
        (-28, -48, -48, state("oak_slab")),     // the first slab state is a top slab: a floor
        (-27, -48, -48, state("oak_slab") + 3), // and a bottom slab isn't
    ]);
    let out = summarize(&c, Some(&overlay));
    assert_eq!(out.light[0], FLOOR, "bare stone, dark, no sky");
    assert_eq!(out.light[1], FLOOR | 0x70 | 5, "grass is stood in, not on");
    assert_eq!(out.light[2], 0x70 | 3, "nothing spawns on leaves");
    assert_eq!(out.light[3], 0x70, "or on water");
    assert_eq!(out.light[4], FLOOR | 0x70);
    assert_eq!(out.light[5], 0x70);
    assert_eq!(out.light[6], FLOOR | 0x70, "the rest is open stone under the sky");
}
