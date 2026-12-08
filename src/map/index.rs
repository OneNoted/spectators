use super::{
    dir,
    http::Edit,
    queries::rows,
    send,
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
CREATE TABLE IF NOT EXISTS replay(world TEXT,dir TEXT,rx INT,rz INT,mtime INT,next INT,PRIMARY KEY(world,dir,rx,rz)) WITHOUT ROWID;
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
    last_warning: Option<Instant>,
    skipped: u64,
}
impl Metrics {
    pub fn skip<T>(&mut self, result: Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.is::<rusqlite::Error>() => Err(e),
            Err(e) => {
                self.malformed += 1;
                self.skipped += 1;
                if self.last_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                    tracing::warn!("skipped {} map updates ({} total): {e:#}", self.skipped, self.malformed);
                    self.last_warning = Some(Instant::now());
                    self.skipped = 0;
                }
                Ok(None)
            }
        }
    }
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
/// Advance one directory entry or one slice of chunk slots at a time.
#[derive(Default)]
struct Recovery {
    worlds: Option<fs::ReadDir>,
    dimensions: Option<fs::ReadDir>,
    regions: Option<fs::ReadDir>,
    world: String,
    dimension: Option<(Names, Arc<Dimension>)>,
    slots: Vec<usize>,
    rx: i32,
    rz: i32,
    mtime: i64,
}
impl Recovery {
    fn pending(&self) -> bool {
        self.worlds.is_some() || self.dimensions.is_some() || self.regions.is_some() || !self.slots.is_empty()
    }
    fn directory(entries: &mut Option<fs::ReadDir>) -> Result<Option<(String, fs::ReadDir)>> {
        let Some(entry) = entries.as_mut().and_then(Iterator::next) else {
            *entries = None;
            return Ok(None);
        };
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            return Ok(None);
        }
        let name = entry.file_name().into_string().map_err(|_| anyhow!("invalid archive directory {}", entry.path().display()))?;
        ensure!(dir(&name) == name, "invalid archive directory {}", entry.path().display());
        Ok(Some((name, fs::read_dir(entry.path())?)))
    }
    fn slice(&mut self, index: &mut Index, archive: &Archive, limit: usize) -> Result<usize> {
        if self.regions.is_none() {
            if self.dimensions.is_none() {
                if let Some((world, entries)) = Self::directory(&mut self.worlds)? {
                    self.world = world;
                    self.dimensions = Some(entries);
                }
            } else if let Some((directory, entries)) = Self::directory(&mut self.dimensions)? {
                let world = &self.world;
                let name: String = index
                    .db
                    .query_row("SELECT name FROM dimension WHERE world=? AND dir=?", params![world, directory], |r| r.get(0))
                    .optional()?
                    .unwrap_or_else(|| {
                        directory.strip_prefix("minecraft_").map_or_else(|| directory.clone(), |tail| format!("minecraft:{tail}"))
                    });
                let handle = archive.dimension(world, &directory)?;
                self.dimension = Some(((world.as_str().into(), name.into()), handle));
                self.regions = Some(entries);
            }
            return Ok(0);
        }
        let ((world, dim), handle) = self.dimension.as_ref().unwrap();
        if self.slots.is_empty() {
            let Some(entry) = self.regions.as_mut().and_then(Iterator::next) else {
                self.regions = None;
                return Ok(0);
            };
            let entry = entry?;
            let file = entry.file_name();
            let Some((x, z)) = file
                .to_str()
                .and_then(|s| s.strip_prefix("r.")?.strip_suffix(".spr")?.split_once('.'))
                .and_then(|(x, z)| Some((x.parse::<i32>().ok()?, z.parse::<i32>().ok()?)))
            else {
                return Ok(0);
            };
            if !entry.file_type()?.is_file() {
                return Ok(0);
            }
            let time = entry.metadata()?.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
            if time.as_secs() < index.since.unwrap_or(0) {
                return Ok(0);
            }
            self.mtime = i64::try_from(time.as_nanos()).unwrap_or(i64::MAX);
            self.rx = x;
            self.rz = z;
            let next: u16 = index
                .db
                .prepare_cached("SELECT next FROM replay WHERE world=? AND dir=? AND rx=? AND rz=? AND mtime=?")?
                .query_row(params![&**world, handle.name(), x, z, self.mtime], |r| r.get(0))
                .optional()?
                .unwrap_or(0);
            if next == 1024 {
                return Ok(0);
            }
            if let Some(r) = handle.region(x, z)? {
                self.slots.extend((usize::from(next)..1024).rev().filter(|i| r.present[i / 64] & (1 << (i % 64)) != 0));
            }
        }
        let mut done = 0;
        for _ in 0..limit {
            let Some(i) = self.slots.pop() else { break };
            let (x, z) = ((self.rx << 5) | (i % 32) as i32, (self.rz << 5) | (i / 32) as i32);
            // Live packets can supersede an archive snapshot between slices.
            let chunk = handle.get(x, z).map_err(Into::into).and_then(|c| c.context("missing archive record"));
            if let Some(c) = index.metrics.skip(chunk.with_context(|| format!("reading {world}/{dim} chunk {x},{z}")))? {
                index.event(Ingest::Chunk {
                    world: world.clone(),
                    dimension: dim.clone(),
                    x,
                    z,
                    frame: c.base,
                    patches: c.patches,
                    seen: c.seen,
                })?;
            }
            done += 1;
        }
        index.db.prepare_cached("REPLACE INTO replay VALUES(?,?,?,?,?,?)")?.execute(params![
            &**world,
            handle.name(),
            self.rx,
            self.rz,
            self.mtime,
            self.slots.last().copied().unwrap_or(1024) as u16
        ])?;
        Ok(done)
    }
}
/// How soon a small change reaches the tiles on disk, and how many changed tiles still count as small.
const QUICK: Duration = Duration::from_secs(1);
const QUICK_TILES: usize = 4;

pub struct Index {
    db: Connection,
    _lock: fs::File,
    root: PathBuf,
    events: broadcast::Sender<Event>,
    dims: HashMap<Names, Option<(i64, DimInfo)>>,
    regions: HashMap<Key, Region>,
    clock: u64,
    tiles: Tiles,
    hints: HashSet<i64>,
    since: Option<u64>,
    recovery: Recovery,
    metrics: Metrics,
}
impl Index {
    pub fn open(root: &Path, archive_root: &Path, events: broadcast::Sender<Event>, force: bool) -> Result<Self> {
        let lock = fs::File::options().create(true).truncate(false).read(true).write(true).open(root.join("index.lock"))?;
        lock.try_lock().context("another process owns the map index")?;
        let db = Connection::open(root.join("index.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        let rebuild = (force && meta(&db, "full_reindex")? != "1")
            || meta(&db, "rebuilding")? == "1"
            || meta(&db, "index_version")? != env!("MAP_INDEX_VERSION");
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
        if rebuild {
            // The durable rebuilding flag precedes file removal. A crash here retries the reset.
            db.execute_batch(
                "BEGIN; DELETE FROM replay; DELETE FROM poi; DELETE FROM hint; DELETE FROM region; DELETE FROM tile;
                UPDATE dimension SET chunks=0,hints_version=hints_version+1;",
            )?;
            let tiles = root.join("tiles");
            if tiles.exists() {
                fs::remove_dir_all(tiles)?;
            }
            set(&db, "full_reindex", 1)?;
            set(&db, "index_version", env!("MAP_INDEX_VERSION"))?;
            db.execute_batch("DELETE FROM meta WHERE key='rebuilding'; COMMIT")?;
        }
        let mut recovery = Recovery::default();
        let mut metrics = Metrics::default();
        if since.is_some() {
            recovery.worlds = metrics.skip(fs::read_dir(archive_root).context("listing archive worlds"))?;
            // Prime the first world before live packets start arriving in a new archive.
            while recovery.worlds.is_some() && recovery.dimensions.is_none() {
                if let Some(Some((name, dirs))) = metrics.skip(Recovery::directory(&mut recovery.worlds))? {
                    recovery.world = name;
                    recovery.dimensions = Some(dirs);
                }
            }
        }
        Ok(Self {
            db,
            _lock: lock,
            root: root.into(),
            events,
            dims: Default::default(),
            regions: Default::default(),
            clock: 0,
            tiles: Tiles::open(root, floor)?,
            hints: Default::default(),
            since,
            recovery,
            metrics,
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
            self.dims.insert(names.clone(), None);
            anyhow::bail!("no dimension type for {name} in {world}");
        };
        let directory = dir(name);
        let conflict: Option<String> = self
            .db
            .query_row("SELECT name FROM dimension WHERE world=? AND dir=? AND name<>?", params![world, directory, name], |r| r.get(0))
            .optional()?;
        ensure!(conflict.is_none(), "dimension {name} collides with {conflict:?} in {world}/{directory}");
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
                    self.tell_chunk(id, x, z, seen, None);
                }
            }
            Ingest::Chunk { world, dimension, x, z, frame, patches, seen } => {
                let Some((id, info)) = self.dimension(&(world, dimension), None)? else { return Ok(()) };
                let mut r = Reader::new(&frame);
                let n = r.varint()?;
                ensure!(n as usize == frame.len() - r.pos, "invalid frame length");
                let raw = decompress(frame.slice(r.pos..))?;
                let (packet, body) = split_id(&raw).ok_or_else(|| anyhow!("missing chunk id"))?;
                ensure!(packet == play::LEVEL_CHUNK_WITH_LIGHT, "wrong chunk packet");
                let mut c = ChunkData::parse(body, info)?;
                ensure!((c.x, c.z) == (x, z), "misplaced chunk");
                let (overlay, relit) = overlay(&patches)?;
                for light in relit {
                    let _ = c.relight(light); // the map can do without light
                }
                let columns = summary::summarize(&c, overlay.as_ref());
                let points = poi::scan(&c, overlay.as_ref());
                let key = (id, x >> 5, z >> 5);
                self.tiles.edit(key)?.set_chunk((x & 31) as usize, (z & 31) as usize, &columns, seen);
                self.tell_chunk(id, x, z, seen, Some(&columns));
                let existing = self.present(key, ((z & 31) * 32 + (x & 31)) as usize)?;
                let mut hints: Vec<_> = poi::infer(&points)
                    .into_iter()
                    .map(|(s, bx, y, bz)| {
                        let detail = points
                            .iter()
                            .find(|p| (p.x, p.y, p.z) == (bx, y, bz) && !p.detail.is_empty())
                            .map(|p| p.detail.clone())
                            .unwrap_or_default();
                        (s, bx, y, bz, detail)
                    })
                    .collect();
                let chunk = params![id, x, z];
                let old_hints = if existing {
                    hints.sort_unstable();
                    rows(
                        &self.db,
                        "SELECT structure,x,y,z,detail FROM hint WHERE dim=? AND cx=? AND cz=? ORDER BY structure,x,y,z,detail",
                        chunk,
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )?
                } else {
                    Vec::new()
                };
                if old_hints != hints {
                    if !old_hints.is_empty() {
                        self.db.prepare_cached("DELETE FROM hint WHERE dim=? AND cx=? AND cz=?")?.execute(chunk)?;
                    }
                    for (s, bx, y, bz, detail) in hints {
                        self.db
                            .prepare_cached("INSERT INTO hint VALUES(?,?,?,?,?,?,?,?)")?
                            .execute(params![id, x, z, s, bx, y, bz, detail])?;
                    }
                    self.hints.insert(id);
                }
                let old_points = if existing {
                    rows(&self.db, "SELECT kind,x,y,z,count,detail FROM poi WHERE dim=? AND cx=? AND cz=? ORDER BY rowid", chunk, |r| {
                        Ok(poi::Poi { kind: r.get(0)?, x: r.get(1)?, y: r.get(2)?, z: r.get(3)?, count: r.get(4)?, detail: r.get(5)? })
                    })?
                } else {
                    Vec::new()
                };
                if old_points != points {
                    if !old_points.is_empty() {
                        self.db.prepare_cached("DELETE FROM poi WHERE dim=? AND cx=? AND cz=?")?.execute(chunk)?;
                    }
                    for p in points {
                        self.db
                            .prepare_cached("INSERT INTO poi VALUES(?,?,?,?,?,?,?,?,?)")?
                            .execute(params![id, x, z, p.kind, p.x, p.y, p.z, p.count, p.detail])?;
                    }
                }
                self.metrics.chunks += 1;
            }
        }
        Ok(())
    }
    /// Tell open maps what a chunk looks like now, so they can change the tile they hold
    /// instead of fetching all of it again: a chunk's columns are under 2 kB, a tile's a
    /// quarter of a megabyte. Not while the index is being rebuilt from the archive: that is
    /// thousands of chunks, and the pages fetch the tiles when it is done.
    fn tell_chunk(&self, dim: i64, x: i32, z: i32, seen: u32, columns: Option<&summary::Columns>) {
        if self.since.is_some() || self.events.receiver_count() == 0 {
            return;
        }
        let Some((world, dimension)) = self.tiles.place(dim) else { return };
        let cells = columns.map(|c| {
            let mut bytes = Vec::with_capacity(256 * 7);
            c.block.iter().for_each(|v| bytes.extend_from_slice(&v.to_le_bytes()));
            c.height.iter().for_each(|v| bytes.extend_from_slice(&v.to_le_bytes()));
            bytes.extend_from_slice(&c.depth);
            bytes.extend_from_slice(&c.biome);
            bytes.extend_from_slice(&c.light);
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
        });
        send(&self.events, "chunk", serde_json::json!({"world":&**world,"dimension":dimension,"x":x,"z":z,"seen":seen,"cells":cells}));
    }
    fn event(&mut self, event: Ingest) -> Result<()> {
        let result = self.ingest(event);
        self.metrics.skip(result)?;
        Ok(())
    }
    fn publish(&mut self) -> Result<()> {
        self.tiles.flush(&self.db, &mut self.metrics)?;
        self.tiles.pyramid(&self.db, &mut self.metrics)?;
        Ok(())
    }
    fn commit(&mut self) -> Result<()> {
        for (&key, r) in &mut self.regions {
            flush_region(&self.db, key, r)?;
        }
        for dim in self.hints.drain() {
            self.db.prepare_cached("UPDATE dimension SET hints_version=hints_version+1 WHERE id=?")?.execute([dim])?;
        }
        if self.tiles.write_failed {
            // A cursor cannot vouch for a tile that failed to reach disk.
            self.db.execute("DELETE FROM replay", [])?;
            set(&self.db, "recovery_since", 0)?;
        }
        set(&self.db, "checkpoint", now())?;
        self.db.execute_batch("COMMIT; BEGIN")?;
        self.tiles.notify(&self.events);
        Ok(())
    }
    pub fn run(
        mut self,
        archive: Arc<Archive>,
        rx: Receiver<Ingest>,
        edits: Receiver<Edit>,
        stop: impl Fn(&Metrics) -> bool,
        slice: usize,
    ) -> Result<Metrics> {
        let mut recovery = std::mem::take(&mut self.recovery);
        self.db.execute_batch("BEGIN")?;
        let mut last_commit = Instant::now();
        let (mut last_tile, mut last_pyramid) = (last_commit, last_commit);
        let mut batch = 0;
        loop {
            let replaying = recovery.pending();
            let closing = stop(&self.metrics);
            if closing && replaying {
                // Chunk data and seen times are in the archive. Keep queued registry metadata for replay.
                for event in rx.try_iter().filter(|e| matches!(e, Ingest::Dimension { .. })) {
                    self.event(event)?;
                }
                break;
            }
            let wait = if closing || replaying { Duration::ZERO } else { Duration::from_millis(100) };
            let event = rx.recv_timeout(wait);
            let started = Instant::now();
            let end = matches!(event, Err(RecvTimeoutError::Disconnected)) || closing;
            if let Ok(e) = event {
                self.event(e)?;
                batch += 1;
                for e in rx.try_iter().take(63.min(2000 - batch)) {
                    self.event(e)?;
                    batch += 1;
                }
            } else if end && !replaying {
                break;
            }
            if replaying {
                let result = recovery.slice(&mut self, &archive, slice.min(2000 - batch));
                batch += self.metrics.skip(result)?.unwrap_or(0);
            }
            // A few changed tiles (someone digging or building) are published within a second and
            // their zoomed-out parents within five, so the map keeps up with what is happening. A flood of them (a tap replaying its
            // session, a reindex) is published in larger, rarer batches: each is a file to
            // compress and sync.
            // (Tiles that only wait for their parents don't count: around a corner where four
            // tiles meet there are always that many.)
            let few = self.tiles.unwritten() <= QUICK_TILES;
            if last_tile.elapsed() >= if few { QUICK } else { Duration::from_secs(5) } {
                self.tiles.flush(&self.db, &mut self.metrics)?;
                last_tile = Instant::now();
            }
            let replay_done = self.since.is_some() && !recovery.pending();
            let edit = edits.try_recv().ok();
            if replay_done
                || batch >= 2000
                || last_commit.elapsed() >= Duration::from_secs(2)
                || edit.is_some()
                || (replaying && self.tiles.backlog() >= 8)
                // viewers hear of published tiles when their versions are committed
                || (self.tiles.has_news() && self.since.is_none())
            {
                // Commit replay cursors only when their tiles (including parents) are on disk.
                if self.since.is_some() {
                    self.publish()?;
                }
                if replay_done {
                    if !self.tiles.write_failed {
                        self.db.execute_batch("DELETE FROM replay; DELETE FROM meta WHERE key IN ('recovery_since','full_reindex')")?;
                    }
                    self.since = None;
                }
                self.commit()?;
                batch = 0;
                last_commit = Instant::now();
            }
            // The zoomed-out levels come after the viewers have been told of the close-up tiles:
            // redrawing seven levels takes about as long as a close-up update should.
            if last_pyramid.elapsed() >= if self.tiles.pending() <= QUICK_TILES { QUICK * 5 } else { Duration::from_secs(10) } {
                self.tiles.pyramid(&self.db, &mut self.metrics)?;
                last_pyramid = Instant::now();
            }
            if let Some(edit) = edit {
                edit.apply(&mut self.db, &self.events)?;
            }
            self.metrics.active += started.elapsed();
        }
        let start = Instant::now();
        self.publish()?;
        if !self.tiles.write_failed && !recovery.pending() {
            self.db.execute_batch("DELETE FROM replay; DELETE FROM meta WHERE key IN ('recovery_since','full_reindex')")?;
            set(&self.db, "clean", 1)?;
        }
        self.commit()?;
        self.db.execute_batch("ROLLBACK; PRAGMA wal_checkpoint(PASSIVE)")?;
        self.metrics.active += start.elapsed();
        self.metrics.malformed += *self.tiles.read_errors.get_mut();
        Ok(self.metrics)
    }
}
/// The updates stored with a chunk: its changed blocks, and the bodies of its light updates in order.
fn overlay(mut bytes: &[u8]) -> Result<(Option<Overlay>, Vec<&[u8]>)> {
    let (mut updates, mut light) = (vec![], vec![]);
    if bytes.is_empty() {
        return Ok((None, light));
    }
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
        } else if id == play::LIGHT_UPDATE {
            light.push(body);
        }
    }
    Ok((Some(Overlay::new(updates)), light))
}
