use spectators_atlas::{
    placement::{obfuscate_seed, sets},
    poi::{infer, kinds, structures, Poi},
    registry::*,
    summary::{Columns, FLOOR},
    tile::*,
    DimInfo,
};

#[test]
fn placement_from_vanilla() {
    // Placement.java emits two cells per set, in villages / ocean_monuments / ancient_cities order.
    let cells = [(0, 0), (-103, 58)];
    let cases = [
        (0, 8794265229978523055, [(15, 2), (-3491, 1997), (21, 18), (-3272, 1874), (9, 7), (-2464, 1407)]),
        (-9876543210, -3425816606959364451, [(8, 9), (-3501, 1986), (9, 17), (-3286, 1859), (0, 9), (-2471, 1392)]),
        (i64::MAX, 7179146226492139882, [(3, 22), (-3493, 1991), (13, 11), (-3279, 1860), (9, 8), (-2464, 1404)]),
    ];
    for (seed, hash, expected) in cases {
        assert_eq!(obfuscate_seed(seed), hash);
        for (i, name) in ["villages", "ocean_monuments", "ancient_cities"].iter().enumerate() {
            let set = sets().iter().find(|s| s.name == *name).unwrap();
            for (j, &cell) in cells.iter().enumerate() {
                let pos = set.candidate(seed, cell);
                assert_eq!(pos, expected[i * 2 + j]);
                assert_eq!(set.cell_of(pos.0, pos.1), cell);
                let ((x, z), (end_x, end_z)) = set.candidate_area(cell);
                assert!((x..end_x).contains(&pos.0) && (z..end_z).contains(&pos.1));
            }
        }
    }
    let v = sets().iter().find(|s| s.name == "villages").unwrap();
    assert_eq!((v.spacing, v.separation, v.salt), (34, 8, 10387312));
    assert_eq!(v.candidate_area((-1, 1)), ((-34, 34), (-8, 60)));
    let outpost = sets().iter().find(|s| s.name == "pillager_outposts").unwrap();
    assert_eq!((outpost.frequency, outpost.frequency_method.as_deref()), (0.2, Some("legacy_type_1")));
}

#[test]
fn rule_thresholds_priorities_and_chunk_boundaries() {
    let point = |kind: &str, x, y, count, detail: &str| Poi {
        kind: kinds().iter().position(|k| k == kind).unwrap() as u16,
        x,
        y,
        z: -2,
        count,
        detail: detail.into(),
    };
    let points = [
        point("rail", -2, 63, 6, ""),
        point("cobweb", -3, 90, 1, ""),
        point("bell", -4, 72, 1, ""),
        point("spawner", -5, 10, 1, "blaze"),
        point("nether_brick_fence", -6, 23, 10, ""),
        point("bookshelf", -7, 22, 11, ""),
        point("bed", -8, 11, 1, ""),
        point("chest", -9, 20, 1, ""),
        point("chest", -10, 30, 1, ""),
        point("crying_obsidian", -11, -64, 1, ""),
        point("bookshelf", 0, 10, 1, ""),
        point("rail", 1, 64, 6, ""),
        point("cobweb", 2, 3, 1, ""),
        point("crying_obsidian", 3, -65, 8, ""),
        point("spawner", 4, 15, 1, "skeleton"),
        point("spawner", 5, 15, 1, "zombie"),
        point("chest", 6, 20, 1, ""),
    ];
    let got: Vec<_> = infer(&points).into_iter().map(|(i, x, y, z)| (structures()[i as usize].as_str(), x, y, z)).collect();
    assert_eq!(
        got,
        [
            ("village", -4, 72, -2),
            ("mineshaft", -2, 63, -2),
            ("fortress", -5, 10, -2),
            ("ruined_portal", -11, -64, -2),
            ("base", -8, 11, -2),
            ("dungeon", 5, 15, -2)
        ]
    );
}

#[test]
fn tile_planes_and_quadrants() {
    let mut tile = Tile::new();
    assert!(tile.is_empty());
    let columns = Columns {
        block: std::array::from_fn(|i| i as u16 + 256),
        height: std::array::from_fn(|i| -(i as i16) - 1),
        depth: [4; 256],
        biome: [93; 256],
        light: std::array::from_fn(|i| if i == 35 { FLOOR } else { FLOOR | 0x70 | 9 }),
    };
    for (x, z, t) in [(0, 0, 3), (1, 0, 99), (0, 1, 1), (1, 1, 12), (31, 31, 42)] {
        tile.set_chunk(x, z, &columns, t);
    }
    let bytes = tile.encode();
    assert_eq!(&bytes[..16], b"SPT1\x02\0\0\x02\0\0\0\0\0\0\0\0");
    let area = TILE * TILE;
    let offset = 16;
    assert_eq!(&bytes[offset..offset + 4], &[0, 1, 1, 1]);
    assert_eq!(&bytes[offset + area * 2..offset + area * 2 + 4], &[255, 255, 254, 255]);
    assert_eq!((bytes[offset + area * 4], bytes[offset + area * 5]), (4, 93));
    assert_eq!(bytes[offset + area * 6], FLOOR | 0x70 | 9);
    assert_eq!(&bytes[offset + area * 7..offset + area * 7 + 8], &[3, 0, 0, 0, 99, 0, 0, 0]);
    assert_eq!(Tile::decode(&bytes).unwrap(), tile);
    assert!(Tile::decode(&bytes[4..]).is_none());
    let mut bad = bytes;
    bad[4] = 1;
    assert!(Tile::decode(&bad).is_none(), "a tile in the layout from before light was kept");
    let mut parent = Tile::new();
    for (qx, qz) in [(1, 0), (0, 1), (1, 1)] {
        parent.set_quadrant(qx, qz, Some(&tile));
        let base = qz * 256 * TILE + qx * 256;
        assert_eq!(parent.block[base + TILE + 1], columns.block[34]);
        assert_eq!(parent.height[base + TILE + 1], columns.height[34]);
        assert_eq!((parent.depth[base], parent.biome[base]), (4, 93));
        // column 35 of a chunk is one of the four behind (1, 1): the one dark spot among them shows
        assert_eq!((parent.light[base], parent.light[base + TILE + 1]), (FLOOR | 0x70 | 9, FLOOR));
        assert_eq!(parent.seen[qz * 16 * 32 + qx * 16], 99);
        assert_eq!(parent.seen[(qz * 16 + 15) * 32 + qx * 16 + 15], 42);
    }
    parent.set_quadrant(1, 1, None);
    assert_eq!(parent.block[256 * TILE + 256], UNKNOWN);
    assert_eq!(parent.seen[16 * 32 + 16], 0);
    assert_eq!(parent.block[256 * TILE], 256);
    for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1), (31, 31)] {
        tile.clear_chunk(x, z);
    }
    assert!(tile.is_empty());
}

fn registry(name: &str, entries: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, s: &str) {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }
    let mut out = vec![];
    string(&mut out, name);
    out.push(entries.len() as u8);
    for &(id, data) in entries {
        string(&mut out, id);
        out.push(u8::from(data.is_some()));
        if let Some(nbt) = data {
            out.extend_from_slice(nbt);
        }
    }
    out
}

#[test]
fn registry_order_optional_nbt_and_dimensions() {
    let nested = b"\x0a\x09\x00\x01x\x0a\x00\x00\x00\x01\x08\x00\x02id\x00\x03foo\x00\x00";
    let bio = registry("minecraft:worldgen/biome", &[("minecraft:forest", None), ("custom:highlands", Some(nested))]);
    assert_eq!(biomes(&bio).unwrap(), ["minecraft:forest", "custom:highlands"]);
    assert!(dimension_types(&bio).is_none());
    let data = b"\x0a\x03\0\x05min_y\xff\xff\xff\xc0\x03\0\x06height\0\0\x01\x80\x01\0\x0bhas_ceiling\x01\x00";
    let dim = registry("minecraft:dimension_type", &[("custom:caves", Some(data)), ("minecraft:the_end", None)]);
    let expected = DimInfo { min_y: -64, height: 384, has_ceiling: true };
    assert_eq!(dimension_types(&dim).unwrap(), [("custom:caves".to_owned(), Some(expected)), ("minecraft:the_end".to_owned(), None)]);
    assert_eq!(vanilla_dimension("minecraft:overworld_caves"), Some(expected));
    assert_eq!(vanilla_dimension("minecraft:overworld"), Some(DimInfo { has_ceiling: false, ..expected }));
    for (id, has_ceiling) in [("the_end", false), ("minecraft:the_nether", true)] {
        assert_eq!(vanilla_dimension(id), Some(DimInfo { min_y: 0, height: 256, has_ceiling }));
    }
    assert_eq!(vanilla_dimension("custom:overworld"), None);
    assert!(dimension_types(&registry("minecraft:dimension_type", &[("bad", Some(nested))])).is_none());
    for end in 0..dim.len() {
        assert!(dimension_types(&dim[..end]).is_none());
    }
}
