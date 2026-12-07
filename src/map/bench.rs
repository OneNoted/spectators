use super::{
    queries::{self as q, Window},
    readonly, Map,
};
use crate::{
    config::Config,
    protocol::{
        codec::{frame, packet, WireWrite},
        ids::{play, PROTOCOL},
    },
    terrain::Ingest,
};
use anyhow::{bail, ensure, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use spectators_archive::Archive;
use spectators_atlas::{blocks::Blocks, placement::obfuscate_seed, registry::vanilla_dimension};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

fn size(path: &Path) -> Result<(u64, u64)> {
    if !path.exists() {
        return Ok((0, 0));
    }
    let mut total = (0, 0);
    for f in fs::read_dir(path)? {
        let f = f?;
        if f.file_type()?.is_dir() {
            let (b, n) = size(&f.path())?;
            total.0 += b;
            total.1 += n;
        } else if f.file_type()?.is_file() {
            total.0 += f.metadata()?.len();
            total.1 += 1;
        }
    }
    Ok(total)
}
pub fn stats(root: &Path) -> Result<()> {
    let db = readonly(root)?;
    let sql = "SELECT world,name,chunks,(SELECT count(*) FROM tile WHERE dim=d.id),
        (SELECT count(*) FROM poi WHERE dim=d.id),(SELECT count(*) FROM hint WHERE dim=d.id)
        FROM dimension d ORDER BY world,name";
    let mut out = String::new();
    for (world, name, chunks, tiles, pois, hints) in q::rows(&db, sql, [], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })? {
        out += &format!("{world} {name}: {chunks} chunks, {tiles} tiles, {pois} POIs, {hints} hints\n");
    }
    out += &format!("index.sqlite: {} bytes\n", fs::metadata(root.join("index.sqlite"))?.len());
    out += &format!("tile files: {} bytes\n", size(&root.join("tiles"))?.0);
    // piped into `head` or `grep -q`, the reader may be gone already: that's not an error
    let _ = std::io::Write::write_all(&mut std::io::stdout(), out.as_bytes());
    Ok(())
}
fn noise(mut n: u32) -> u32 {
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}
pub(super) fn state(name: &str) -> u32 {
    let b = Blocks::get();
    b.first_state(b.index(name).unwrap())
}
/// One packed surface section over uniform rock. The rest of the packet is identical to a feed packet.
pub(super) fn sample(variant: u32, feature: u32) -> Vec<u8> {
    let palette: Vec<_> = "air water stone grass_block dirt granite diorite andesite gravel sand clay podzol coarse_dirt rooted_dirt
        moss_block calcite tuff dripstone_block coal_ore iron_ore copper_ore gold_ore redstone_ore lapis_ore emerald_ore diamond_ore
        oak_log spruce_log birch_log oak_leaves spruce_leaves birch_leaves short_grass fern snow ice sandstone mud mossy_cobblestone
        bookshelf nether_portal bell spawner"
        .split_whitespace()
        .map(state)
        .collect();
    let mut sections = BytesMut::new();
    for s in 0..24 {
        if s != 8 {
            sections.put_u16(if s < 8 { 4096 } else { 0 });
            sections.put_u16(0);
            sections.put_u8(0);
            sections.put_varint(if s < 8 { 1 } else { 0 });
        } else {
            let mut cells = [0u8; 4096];
            let mut wet = 0;
            let mut solid = 0;
            for col in 0..256 {
                let h = noise(variant ^ ((col / 64 * 4 + (col % 16) / 4) as u32)) % 10 + 2;
                let top = (h + noise(variant.wrapping_mul(97) + col as u32) % 3) as usize;
                for y in 0..16 {
                    let v = if y < top {
                        2
                    } else if y == top {
                        3 + noise(variant + col as u32) % 36
                    } else if y <= 7 {
                        1
                    } else {
                        0
                    };
                    cells[y * 256 + col] = v as u8;
                    solid += u16::from(v != 0);
                    wet += u16::from(v == 1);
                }
            }
            if feature > 0 {
                let (n, v) = match feature {
                    1 => (1, 41),
                    2 => (16, 39),
                    3 => (6, 40),
                    _ => (1, 42),
                };
                for c in &mut cells[15 * 256..15 * 256 + n] {
                    solid += u16::from(*c == 0);
                    *c = v;
                }
            }
            sections.put_u16(solid);
            sections.put_u16(wet);
            sections.put_u8(6);
            sections.put_varint(palette.len() as i32);
            for &v in &palette {
                sections.put_varint(v as i32);
            }
            for group in cells.chunks(10) {
                let mut word = 0u64;
                for (i, &v) in group.iter().enumerate() {
                    word |= u64::from(v) << (6 * i);
                }
                sections.put_u64(word);
            }
        }
        sections.put_u8(0);
        sections.put_varint((variant % 4) as i32);
    }
    let mut raw = packet(play::LEVEL_CHUNK_WITH_LIGHT);
    raw.put_i32(0);
    raw.put_i32(0);
    raw.put_varint(0);
    raw.put_byte_array(&sections);
    if feature == 1 || feature == 4 {
        raw.put_varint(1);
        raw.put_u8(0);
        raw.put_i16(79);
        let kind = if feature == 1 { "bell" } else { "mob_spawner" };
        raw.put_varint(include_str!("../../crates/atlas/data/block-entities-26.3.txt").lines().position(|k| k == kind).unwrap() as i32);
        if feature == 4 {
            raw.extend_from_slice(b"\x0a\x0a\0\x09SpawnData\x0a\0\x06entity\x08\0\x02id\0\x10minecraft:zombie\0\0\0");
        } else {
            raw.extend_from_slice(&[10, 0]);
        }
    } else {
        raw.put_varint(0);
    }
    raw.extend_from_slice(&[0; 6]);
    raw.to_vec()
}
pub(super) fn framed(raw: &mut [u8], x: i32, z: i32) -> Bytes {
    raw[1..5].copy_from_slice(&x.to_be_bytes());
    raw[5..9].copy_from_slice(&z.to_be_bytes());
    frame(raw, true)
}
#[derive(Default)]
struct Spiral {
    x: i32,
    z: i32,
    dx: i32,
    dz: i32,
}
impl Spiral {
    fn next(&mut self) -> (i32, i32) {
        let (x, z) = (self.x, self.z);
        if x == z || (x < 0 && x == -z) || (x > 0 && x == 1 - z) {
            (self.dx, self.dz) = (-self.dz, self.dx);
        }
        self.x += self.dx;
        self.z += self.dz;
        (x, z)
    }
}
fn timing<T>(name: &str, mut f: impl FnMut(i32) -> Result<T>) -> Result<()> {
    let mut runs = Vec::with_capacity(200);
    for i in 0..200 {
        let start = Instant::now();
        std::hint::black_box(f(i)?);
        runs.push(start.elapsed());
    }
    runs.sort_unstable();
    println!("{name}: p50 {:.3} ms, p99 {:.3} ms", runs[99].as_secs_f64() * 1000., runs[197].as_secs_f64() * 1000.);
    Ok(())
}
pub fn run(args: &[String]) -> Result<()> {
    let mut chunks = 1_000_000u32;
    let mut directory = None;
    let mut args = args.iter();
    while let Some(k) = args.next() {
        let v = args.next().context("missing option value")?;
        match k.as_str() {
            "--dir" => directory = Some(PathBuf::from(v)),
            "--chunks" => chunks = v.parse()?,
            _ => bail!("unknown bench option {k}"),
        }
    }
    ensure!(chunks > 0, "--chunks must be positive");
    let temporary = directory.is_none();
    let root = directory
        .unwrap_or_else(|| std::env::temp_dir().join(format!("spectators-map-bench-{}-{}", std::process::id(), crate::terrain::now())));
    if temporary {
        fs::create_dir(&root)?;
    } else {
        fs::create_dir_all(&root)?;
    }
    ensure!(fs::read_dir(&root)?.next().is_none(), "benchmark directory must be empty");
    let result = benchmark(&root, chunks);
    if temporary {
        fs::remove_dir_all(&root)?;
    }
    result
}
fn benchmark(root: &Path, chunks: u32) -> Result<()> {
    let cfg = Config { data_dir: root.into(), ..Default::default() };
    let world: Arc<str> = format!("{:016x}", obfuscate_seed(0) as u64).into();
    let dimension: Arc<str> = "minecraft:overworld".into();
    let archive = Arc::new(Archive::open(&root.join("world"), Default::default())?);
    let handle = archive.dimension(&world, &dimension)?;
    let (map, tx) = Map::start(&cfg, archive.clone())?;
    tx.send(Ingest::Dimension {
        world: world.clone(),
        dimension: dimension.clone(),
        info: vanilla_dimension("overworld").unwrap(),
        biomes: ["plains", "desert", "forest", "ocean"].map(str::to_owned).into(),
    })?;
    let n = 2048.min(chunks);
    let mut pool: Vec<_> = (0..n).map(|i| sample(i, 0)).collect();
    let mut features: Vec<_> = (0..128).map(|i| sample(i, 1 + i % 4)).collect();
    let mut spiral = Spiral { dz: -1, ..Default::default() };
    let mut framing = Duration::ZERO;
    let start = Instant::now();
    for i in 0..chunks {
        let (x, z) = spiral.next();
        let v = noise(i);
        let raw = if v.is_multiple_of(100) { &mut features[(v / 100 % 128) as usize] } else { &mut pool[(v % n) as usize] };
        let t = Instant::now();
        let frame = framed(raw, x, z);
        framing += t.elapsed();
        handle.put(x, z, frame.clone(), Bytes::new(), 1, PROTOCOL as u16);
        tx.send(Ingest::Chunk { world: world.clone(), dimension: dimension.clone(), x, z, frame, patches: Bytes::new(), seen: 1 })?;
        if i % 4096 == 4095 {
            // The real feed is slower than the generator. Bound outstanding packets while retaining its channel.
            let wait = Instant::now();
            while i > 8192
                && map.reader.lock().unwrap().query_row("SELECT COALESCE(sum(chunks),0) FROM dimension", [], |r| r.get::<_, u32>(0))?
                    < i - 8192
            {
                ensure!(wait.elapsed() < Duration::from_secs(60), "indexer stopped making progress");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    archive.flush()?;
    let metrics = map.finish()?;
    let elapsed = start.elapsed().as_secs_f64();
    let db = map.reader.lock().unwrap();
    let id = q::dimension(&db, &world, "minecraft_overworld")?;
    let indexed: u32 = db.query_row("SELECT chunks FROM dimension WHERE id=?", [id], |r| r.get(0))?;
    ensure!(indexed == chunks && metrics.malformed == 0, "indexed {indexed}/{chunks}, malformed {}", metrics.malformed);
    let n = f64::from(chunks);
    println!("chunks: {chunks}");
    println!("archive + index: {:.0} chunks/s ({elapsed:.3} s)", n / elapsed);
    println!(
        "indexer only: {:.0} chunks/s ({:.3} s active)",
        metrics.chunks as f64 / metrics.active.as_secs_f64(),
        metrics.active.as_secs_f64()
    );
    println!("packet framing: {:.3} s", framing.as_secs_f64());
    let index = fs::metadata(map.root.join("index.sqlite"))?.len();
    let (tiles, count) = size(&map.root.join("tiles"))?;
    let (archive_bytes, _) = size(&root.join("world"))?;
    println!("archive: {archive_bytes} bytes ({:.1} bytes/chunk)", archive_bytes as f64 / n);
    println!("index.sqlite: {index} bytes ({:.1} bytes/chunk)", index as f64 / n);
    println!("tiles: {tiles} bytes, {count} files ({:.1} bytes/chunk)", tiles as f64 / n);
    let point = |i: i32| [i * 5 - 500, 700 - i * 7];
    {
        let (reader, cache) = &mut *map.clusters.lock().unwrap();
        timing("structures", |i| q::structures(reader, cache, id, point(i), 2000))?;
    }
    timing("POIs (2048 blocks)", |i| {
        let [x, z] = point(i);
        q::pois(&db, id, [x, z, x + 2047, z + 2047], None, 2000)
    })?;
    timing("grid (40x40 cells)", |i| {
        let x = (i % 7 - 20) * 34;
        q::grid(&db, id, "villages", None, Window::Grid([x, -680, x + 34 * 40 - 1, 679]))
    })?;
    timing("explore", |i| q::grid(&db, id, "villages", None, Window::Explore(point(i), 30)))?;
    timing("tile index", |_| q::tile_index(&db, id))?;
    timing("tile read", |_| q::tile(&map.root, &world, "minecraft_overworld", 0, 0, 0))?;
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        if let Some(line) = status.lines().find(|l| l.starts_with("VmHWM:")) {
            println!("{line}");
        }
    }
    Ok(())
}
