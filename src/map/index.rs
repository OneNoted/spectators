use super::{
    dir,
    http::Edit,
    tiles::{Key, Tiles},
    Event,
};
use crate::{
    protocol::{
        codec::{decompress, split_id, Reader},
        ids::play,
    },
    terrain::{now, Ingest},
};
use anyhow::{anyhow, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use spectators_archive::{Archive, Dimension};
use spectators_atlas::{blocks::Blocks, poi, registry::vanilla_dimension, summary, ChunkData, DimInfo, Overlay};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};
use tokio::sync::broadcast;

const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS world(id TEXT PRIMARY KEY,biomes TEXT NOT NULL DEFAULT '[]');
CREATE TABLE IF NOT EXISTS dimension(id INTEGER PRIMARY KEY,world TEXT,name TEXT,dir TEXT,min_y INT,height INT,has_ceiling INT,chunks INT DEFAULT 0,hints_version INT DEFAULT 0,UNIQUE(world,name),UNIQUE(world,dir));
CREATE TABLE IF NOT EXISTS region(dim INT,rx INT,rz INT,present BLOB,PRIMARY KEY(dim,rx,rz)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS poi(dim INT,cx INT,cz INT,kind INT,x INT,y INT,z INT,count INT,detail TEXT);
CREATE INDEX IF NOT EXISTS poi_chunk ON poi(dim,cx,cz);
CREATE INDEX IF NOT EXISTS poi_kind ON poi(dim,kind);
CREATE TABLE IF NOT EXISTS hint(dim INT,cx INT,cz INT,structure INT,x INT,y INT,z INT,detail TEXT);
CREATE INDEX IF NOT EXISTS hint_chunk ON hint(dim,cx,cz);
CREATE INDEX IF NOT EXISTS hint_kind ON hint(dim,structure);
CREATE INDEX IF NOT EXISTS hint_area ON hint(dim,structure,(cx >> 5),cz,cx);
CREATE TABLE IF NOT EXISTS tile(dim INT,level INT,x INT,z INT,version INT,PRIMARY KEY(dim,level,x,z)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS marker(id INTEGER PRIMARY KEY AUTOINCREMENT,world TEXT,dimension TEXT,x INT,y INT,z INT,label TEXT,color TEXT,note TEXT,created INT);
";
fn meta(db: &Connection, k: &str) -> Result<String> {
    Ok(db.query_row("SELECT value FROM meta WHERE key=?", [k], |r| r.get(0)).optional()?.unwrap_or_default())
}
fn set(db: &Connection, k: &str, v: impl rusqlite::ToSql) -> Result<()> {
    db.prepare_cached("REPLACE INTO meta VALUES(?,?)")?.execute(params![k, v])?;
    Ok(())
}
#[derive(Default)]
pub struct Metrics {
    pub chunks: u64,
    pub malformed: u64,
    pub active: Duration,
}
struct Region {
    bits: [u8; 128],
    added: u32,
    used: u64,
}
fn flush_region(db: &Connection, (dim, x, z): Key, r: &mut Region) -> Result<()> {
    if r.added != 0 {
        db.prepare_cached("REPLACE INTO region VALUES(?,?,?,?)")?.execute(params![dim, x, z, &r.bits])?;
        db.prepare_cached("UPDATE dimension SET chunks=chunks+? WHERE id=?")?.execute(params![r.added, dim])?;
        r.added = 0;
    }
    Ok(())
}
type Names = (Arc<str>, Arc<str>);
/// Enumerate one dimension at a time and inspect at most one region between batches of live packets.
#[derive(Default)]
struct Recovery {
    dimensions: Vec<(String, String)>,
    regions: Vec<(i32, i32)>,
    dimension: Option<(Names, Arc<Dimension>)>,
    slots: Vec<(i32, i32)>,
}
impl Recovery {
    fn pending(&self) -> bool {
        !(self.dimensions.is_empty() && self.regions.is_empty() && self.slots.is_empty())
    }
    fn slice(&mut self, index: &mut Index, archive: &Archive, limit: usize) -> Result<usize> {
        if self.slots.is_empty() && self.regions.is_empty() {
            let Some((world, directory)) = self.dimensions.pop() else { return Ok(0) };
            let name: String = index
                .db
                .query_row("SELECT name FROM dimension WHERE world=? AND dir=?", params![world, directory], |r| r.get(0))
                .optional()?
                .unwrap_or_else(|| {
                    directory.strip_prefix("minecraft_").map_or_else(|| directory.clone(), |tail| format!("minecraft:{tail}"))
                });
            let handle = archive.dimension(&world, &directory)?;
            self.regions = handle.regions()?;
            self.dimension = Some(((world.into(), name.into()), handle));
        }
        let ((world, dim), handle) = self.dimension.as_ref().unwrap();
        if self.slots.is_empty() {
            let Some((x, z)) = self.regions.pop() else { return Ok(0) };
            if let Some(since) = index.since.filter(|s| *s > 0) {
                let time = handle.region_modified(x, z)?.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                if time.is_none_or(|t| t.as_secs() < since) {
                    return Ok(0);
                }
            }
            if let Some(r) = handle.region(x, z)? {
                for i in (0..1024).rev() {
                    if r.present[i / 64] & (1 << (i % 64)) != 0 {
                        self.slots.push(((x << 5) | (i % 32) as i32, (z << 5) | (i / 32) as i32));
                    }
                }
            }
        }
        let mut done = 0;
        for _ in 0..limit {
            let Some((x, z)) = self.slots.pop() else { break };
            // Re-read the current record: live packets can supersede an archive snapshot between slices.
            if let Some(c) = handle.get(x, z)? {
                index.ingest(Ingest::Chunk {
                    world: world.clone(),
                    dimension: dim.clone(),
                    x,
                    z,
                    frame: c.base,
                    patches: c.patches,
                    seen: c.seen,
                })?;
                done += 1;
            }
        }
        Ok(done)
    }
}
pub struct Index {
    db: Connection,
    _lock: fs::File,
    rebuild: bool,
    root: PathBuf,
    events: broadcast::Sender<Event>,
    dims: HashMap<Names, Option<(i64, DimInfo)>>,
    regions: HashMap<Key, Region>,
    clock: u64,
    tiles: Tiles,
    hints: HashSet<i64>,
    since: Option<u64>,
    metrics: Metrics,
}
impl Index {
    pub fn open(root: &Path, events: broadcast::Sender<Event>, force: bool) -> Result<Self> {
        let lock = fs::File::options().create(true).truncate(false).read(true).write(true).open(root.join("index.lock"))?;
        lock.try_lock().context("another process owns the map index")?;
        let db = Connection::open(root.join("index.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        let rebuild = force || meta(&db, "rebuilding")? == "1" || meta(&db, "index_version")? != env!("MAP_INDEX_VERSION");
        let since = if rebuild {
            set(&db, "rebuilding", 1)?;
            Some(0)
        } else if meta(&db, "clean")? == "0" {
            let checkpoint = meta(&db, "checkpoint")?.parse::<u64>().unwrap_or(0).saturating_sub(120);
            Some(meta(&db, "recovery_since")?.parse::<u64>().unwrap_or(checkpoint).min(checkpoint))
        } else {
            None
        };
        if let Some(t) = since {
            set(&db, "recovery_since", t.to_string())?;
        }
        let floor = meta(&db, "version_floor")?.parse().unwrap_or(0);
        let floor = if rebuild {
            db.query_row("SELECT COALESCE(max(version)+1,0) FROM tile", [], |r| r.get::<_, i64>(0))?.max(floor)
        } else {
            floor
        };
        set(&db, "version_floor", floor)?;
        db.execute("INSERT OR IGNORE INTO meta VALUES('checkpoint','0')", [])?;
        set(&db, "schema", 1)?;
        set(&db, "clean", 0)?;
        db.execute_batch("COMMIT")?;
        Ok(Self {
            db,
            _lock: lock,
            rebuild,
            root: root.into(),
            events,
            dims: Default::default(),
            regions: Default::default(),
            clock: 0,
            tiles: Tiles::open(root, floor)?,
            hints: Default::default(),
            since,
            metrics: Default::default(),
        })
    }
    fn dimension(&mut self, names: &Names, info: Option<DimInfo>) -> Result<Option<(i64, DimInfo)>> {
        if info.is_none() {
            if let Some(v) = self.dims.get(names) {
                return Ok(*v);
            }
        }
        let (world, name) = (&*names.0, &*names.1);
        ensure!(dir(world) == world, "invalid world directory");
        let stored = self
            .db
            .query_row("SELECT min_y,height,has_ceiling FROM dimension WHERE world=? AND name=?", params![world, name], |r| {
                Ok(DimInfo { min_y: r.get(0)?, height: r.get(1)?, has_ceiling: r.get(2)? })
            })
            .optional()?;
        let Some(info) = info.or(stored).or_else(|| vanilla_dimension(name)) else {
            tracing::warn!("no dimension type for {name} in {world}");
            self.dims.insert(names.clone(), None);
            return Ok(None);
        };
        let directory = dir(name);
        self.db.execute("INSERT OR IGNORE INTO world(id) VALUES(?)", [world])?;
        let sql="INSERT INTO dimension(world,name,dir,min_y,height,has_ceiling) VALUES(?,?,?,?,?,?)
            ON CONFLICT(world,name) DO UPDATE SET min_y=excluded.min_y,height=excluded.height,has_ceiling=excluded.has_ceiling RETURNING id";
        let id = self.db.query_row(sql, params![world, name, directory, info.min_y, info.height, info.has_ceiling], |r| r.get(0))?;
        self.tiles.dimension(&self.root, id, names.0.clone(), directory);
        self.dims.insert(names.clone(), Some((id, info)));
        Ok(Some((id, info)))
    }
    fn present(&mut self, key: Key, slot: usize) -> Result<bool> {
        self.clock += 1;
        if !self.regions.contains_key(&key) {
            if self.regions.len() >= 256 {
                let k = *self.regions.iter().min_by_key(|(_, r)| r.used).unwrap().0;
                flush_region(&self.db, k, &mut self.regions.remove(&k).unwrap())?;
            }
            let (id, x, z) = key;
            let bits = self
                .db
                .prepare_cached("SELECT present FROM region WHERE dim=? AND rx=? AND rz=?")?
                .query_row(params![id, x, z], |r| r.get::<_, [u8; 128]>(0))
                .optional()?
                .unwrap_or([0; 128]);
            self.regions.insert(key, Region { bits, used: 0, added: 0 });
        }
        let r = self.regions.get_mut(&key).unwrap();
        r.used = self.clock;
        let mask = 1 << (slot % 8);
        let old = r.bits[slot / 8] & mask != 0;
        if !old {
            r.bits[slot / 8] |= mask;
            r.added += 1;
        }
        Ok(old)
    }
    fn ingest(&mut self, event: Ingest) -> Result<()> {
        match event {
            Ingest::Dimension { world, dimension, info, biomes } => {
                self.dimension(&(world.clone(), dimension), Some(info))?;
                self.db.execute("UPDATE world SET biomes=? WHERE id=?", params![serde_json::to_string(&biomes)?, &*world])?;
            }
            Ingest::Seen { world, dimension, x, z, seen } => {
                if let Some((id, _)) = self.dimension(&(world, dimension), None)? {
                    self.tiles.edit((id, x >> 5, z >> 5))?.seen[((z & 31) * 32 + (x & 31)) as usize] = seen;
                }
            }
            Ingest::Chunk { world, dimension, x, z, frame, patches, seen } => {
                let Some((id, info)) = self.dimension(&(world, dimension), None)? else { return Ok(()) };
                let parsed = (|| -> Result<_> {
                    let mut r = Reader::new(&frame);
                    let n = r.varint()?;
                    ensure!(n as usize == frame.len() - r.pos, "invalid frame length");
                    let raw = decompress(frame.slice(r.pos..))?;
                    let (packet, body) = split_id(&raw).ok_or_else(|| anyhow!("missing chunk id"))?;
                    ensure!(packet == play::LEVEL_CHUNK_WITH_LIGHT, "wrong chunk packet");
                    let c = ChunkData::parse(body, info)?;
                    ensure!((c.x, c.z) == (x, z), "misplaced chunk");
                    let overlay = overlay(&patches)?;
                    Ok((summary::summarize(&c, overlay.as_ref()), poi::scan(&c, overlay.as_ref())))
                })();
                let (columns, points) = match parsed {
                    Ok(p) => p,
                    Err(e) => {
                        self.metrics.malformed += 1;
                        if self.metrics.malformed.is_power_of_two() {
                            tracing::warn!("skipped {} malformed map chunks: {e}", self.metrics.malformed);
                        }
                        return Ok(());
                    }
                };
                let key = (id, x >> 5, z >> 5);
                if self.present(key, ((z & 31) * 32 + (x & 31)) as usize)? {
                    self.db.prepare_cached("DELETE FROM poi WHERE dim=? AND cx=? AND cz=?")?.execute(params![id, x, z])?;
                    if self.db.prepare_cached("DELETE FROM hint WHERE dim=? AND cx=? AND cz=?")?.execute(params![id, x, z])? > 0 {
                        self.hints.insert(id);
                    }
                }
                for (s, bx, y, bz) in poi::infer(&points) {
                    let detail =
                        points.iter().find(|p| (p.x, p.y, p.z) == (bx, y, bz) && !p.detail.is_empty()).map_or("", |p| p.detail.as_str());
                    self.db.prepare_cached("INSERT INTO hint VALUES(?,?,?,?,?,?,?,?)")?.execute(params![id, x, z, s, bx, y, bz, detail])?;
                    self.hints.insert(id);
                }
                for p in points {
                    self.db
                        .prepare_cached("INSERT INTO poi VALUES(?,?,?,?,?,?,?,?,?)")?
                        .execute(params![id, x, z, p.kind, p.x, p.y, p.z, p.count, p.detail])?;
                }
                self.tiles.edit(key)?.set_chunk((x & 31) as usize, (z & 31) as usize, &columns, seen);
                self.metrics.chunks += 1;
            }
        }
        Ok(())
    }
    fn commit(&mut self) -> Result<()> {
        for (&key, r) in &mut self.regions {
            flush_region(&self.db, key, r)?;
        }
        for dim in self.hints.drain() {
            self.db.prepare_cached("UPDATE dimension SET hints_version=hints_version+1 WHERE id=?")?.execute([dim])?;
        }
        set(&self.db, "checkpoint", now())?;
        self.db.execute_batch("COMMIT; BEGIN")?;
        self.tiles.notify(&self.events);
        Ok(())
    }
    pub fn run(mut self, archive: Arc<Archive>, rx: Receiver<Ingest>, edits: Receiver<Edit>, stop: &AtomicBool) -> Result<Metrics> {
        if self.rebuild {
            // The durable rebuilding flag precedes file removal. A crash here retries the reset.
            self.db.execute_batch(
                "BEGIN; DELETE FROM poi; DELETE FROM hint; DELETE FROM region; DELETE FROM tile;
                UPDATE dimension SET chunks=0,hints_version=hints_version+1;",
            )?;
            let tiles = self.root.join("tiles");
            if tiles.exists() {
                fs::remove_dir_all(tiles)?;
            }
            set(&self.db, "index_version", env!("MAP_INDEX_VERSION"))?;
            self.db.execute_batch("DELETE FROM meta WHERE key='rebuilding'; COMMIT")?;
        }
        let mut recovery = Recovery::default();
        if self.since.is_some() {
            recovery.dimensions = archive.dimensions()?;
        }
        self.db.execute_batch("BEGIN")?;
        let mut last_commit = Instant::now();
        let (mut last_tile, mut last_pyramid) = (last_commit, last_commit);
        let mut batch = 0;
        loop {
            let replaying = recovery.pending();
            let closing = stop.load(Ordering::Acquire);
            let wait = if closing || replaying { Duration::ZERO } else { Duration::from_millis(100) };
            let event = rx.recv_timeout(wait);
            let started = Instant::now();
            let end = matches!(event, Err(RecvTimeoutError::Disconnected)) || closing;
            if let Ok(e) = event {
                self.ingest(e)?;
                batch += 1;
                for e in rx.try_iter().take(63.min(2000 - batch)) {
                    self.ingest(e)?;
                    batch += 1;
                }
            } else if end && !replaying {
                break;
            }
            if replaying {
                batch += recovery.slice(&mut self, &archive, 64.min(2000 - batch))?;
            }
            if self.since.is_some() && !recovery.pending() {
                self.tiles.flush(&self.db)?;
                self.tiles.pyramid(&self.db)?;
                self.db.execute("DELETE FROM meta WHERE key='recovery_since'", [])?;
                self.since = None;
            }
            if last_tile.elapsed() >= Duration::from_secs(5) {
                self.tiles.flush(&self.db)?;
                last_tile = Instant::now();
            }
            if last_pyramid.elapsed() >= Duration::from_secs(10) {
                self.tiles.pyramid(&self.db)?;
                last_pyramid = Instant::now();
            }
            let edit = edits.try_recv().ok();
            if batch >= 2000 || last_commit.elapsed() >= Duration::from_secs(2) || edit.is_some() {
                self.commit()?;
                batch = 0;
                last_commit = Instant::now();
            }
            if let Some(edit) = edit {
                edit.apply(&mut self.db, &self.events)?;
            }
            self.metrics.active += started.elapsed();
        }
        let start = Instant::now();
        self.tiles.flush(&self.db)?;
        self.tiles.pyramid(&self.db)?;
        self.db.execute("DELETE FROM meta WHERE key='recovery_since'", [])?;
        set(&self.db, "clean", 1)?;
        self.commit()?;
        self.db.execute_batch("ROLLBACK; PRAGMA wal_checkpoint(TRUNCATE)")?;
        self.metrics.active += start.elapsed();
        Ok(self.metrics)
    }
}
fn overlay(mut bytes: &[u8]) -> Result<Option<Overlay>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let mut updates = vec![];
    while !bytes.is_empty() {
        let mut r = Reader::new(bytes);
        let n = r.i32()?;
        let raw = r.take(usize::try_from(n)?)?;
        bytes = &bytes[r.pos..];
        let (id, body) = split_id(raw).ok_or_else(|| anyhow!("invalid patch"))?;
        if id == play::BLOCK_UPDATE {
            let mut r = Reader::new(body);
            let pos = r.i64()?;
            let state = u32::try_from(r.varint()?)?;
            ensure!((state as usize) < Blocks::get().state_count(), "invalid patched state");
            updates.push(((pos >> 38) as i32, ((pos << 52) >> 52) as i32, ((pos << 26) >> 38) as i32, state));
        }
    }
    Ok(Some(Overlay::new(updates)))
}
