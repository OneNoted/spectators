use anyhow::{anyhow, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use rusqlite::{params, Connection};
use serde_json::json;
use spectators_atlas::tile::{Tile, BYTES};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::broadcast;

use super::{index::Metrics, send, Event};
use crate::terrain::now;

pub type Key = (i64, i32, i32);
pub fn file(base: &Path, level: i32, x: i32, z: i32) -> PathBuf {
    base.join(level.to_string()).join(format!("{x}.{z}.spt.gz"))
}
fn load(path: &Path) -> Result<Tile> {
    let f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Tile::new()),
        Err(e) => return Err(e.into()),
    };
    // one byte past a whole tile, so a file that holds more than a tile is refused, not cut short
    let mut bytes = Vec::with_capacity(BYTES + 1);
    GzDecoder::new(f).take(BYTES as u64 + 1).read_to_end(&mut bytes)?;
    Tile::decode(&bytes).ok_or_else(|| anyhow!("invalid tile {}", path.display()))
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    let mut gz = GzEncoder::new(std::io::BufWriter::new(fs::File::create(&tmp)?), Compression::fast());
    gz.write_all(bytes)?;
    let mut writer = gz.finish()?;
    writer.flush()?;
    writer.get_ref().sync_data()?;
    drop(writer);
    fs::rename(tmp, path)?;
    Ok(())
}
struct Entry {
    tile: Tile,
    used: u64,
    dirty: bool,
}
#[derive(Default)]
pub struct Tiles {
    cache: HashMap<Key, Entry>,
    warned: Mutex<HashSet<PathBuf>>,
    pub read_errors: AtomicU64,
    pub write_failed: bool,
    clock: u64,
    staging: PathBuf,
    pub version_floor: i64,
    paths: HashMap<i64, (Arc<str>, String, PathBuf)>,
    staged: HashSet<Key>,
    pending: HashSet<Key>,
    notices: HashMap<i64, Vec<[i64; 4]>>,
}
impl Tiles {
    pub fn open(root: &Path, version_floor: i64) -> Result<Self> {
        // Scratch files are only a write-back cache. The archive is authoritative after a crash.
        let staging = root.join("staging");
        if staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        fs::create_dir(&staging)?;
        Ok(Self { staging, version_floor, ..Default::default() })
    }
    fn stage(&self, (id, x, z): Key) -> PathBuf {
        self.staging.join(format!("{id}.{x}.{z}"))
    }

    pub fn dimension(&mut self, root: &Path, id: i64, world: Arc<str>, dir: String) {
        let base = root.join("tiles").join(&*world).join(&dir);
        self.paths.insert(id, (world, dir, base));
    }
    fn path(&self, (id, x, z): Key, level: i32) -> PathBuf {
        file(&self.paths[&id].2, level, x, z)
    }
    fn read(&self, path: PathBuf, staged: bool) -> Tile {
        let result = if staged {
            fs::read(&path).map_err(Into::into).and_then(|b| Tile::decode(&b).ok_or_else(|| anyhow!("invalid staged tile")))
        } else {
            load(&path)
        };
        result.unwrap_or_else(|e| {
            self.read_errors.fetch_add(1, Ordering::Relaxed);
            if self.warned.lock().unwrap().insert(path.clone()) {
                tracing::warn!("replacing unreadable map tile {}: {e}", path.display());
            }
            Tile::new()
        })
    }
    fn published(&mut self, db: &Connection, key: Key, level: i32) -> Result<()> {
        let (id, x, z) = key;
        let sql = "INSERT INTO tile VALUES(?,?,?,?,?) ON CONFLICT(dim,level,x,z)
            DO UPDATE SET version=max(version+1,excluded.version) RETURNING version";
        let version: i64 =
            db.prepare_cached(sql)?.query_row(params![id, level, x, z, self.version_floor.max(i64::from(now()))], |r| r.get(0))?;
        self.notices.entry(id).or_default().push([level.into(), x.into(), z.into(), version]);
        if level == 0 {
            self.pending.insert(key);
        }
        Ok(())
    }
    pub fn edit(&mut self, key: Key) -> Result<&mut Tile> {
        self.clock += 1;
        if !self.cache.contains_key(&key) {
            if self.cache.len() == 16 {
                let old = *self.cache.iter().min_by_key(|(_, v)| v.used).unwrap().0;
                let entry = &self.cache[&old];
                if entry.dirty {
                    // Only published gzip files get versions. A tile repeatedly evicted during a
                    // sweep can be reopened cheaply until the next five-second flush.
                    let path = self.stage(old);
                    fs::write(path, entry.tile.encode())?;
                    self.staged.insert(old);
                }
                self.cache.remove(&old);
            }
            let tile = if self.staged.contains(&key) { self.read(self.stage(key), true) } else { self.read(self.path(key, 0), false) };
            self.cache.insert(key, Entry { tile, used: 0, dirty: false });
        }
        let e = self.cache.get_mut(&key).unwrap();
        e.used = self.clock;
        e.dirty = true;
        Ok(&mut e.tile)
    }
    /// The world and dimension (as the map's pages name them) a tile belongs to.
    pub fn place(&self, dim: i64) -> Option<(&Arc<str>, &str)> {
        self.paths.get(&dim).map(|(world, dir, _)| (world, dir.as_str()))
    }
    /// Tiles were published that the map's viewers haven't been told of.
    pub fn has_news(&self) -> bool {
        !self.notices.is_empty()
    }
    /// Level-0 tiles whose parents are still to be redrawn.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
    /// Close-up tiles that changed and aren't on disk yet.
    pub fn unwritten(&self) -> usize {
        self.staged.len() + self.cache.values().filter(|e| e.dirty).count()
    }
    pub fn backlog(&self) -> usize {
        self.staged.len() + self.pending.len() + self.cache.values().filter(|e| e.dirty).count()
    }
    fn render(&self, key: Key, level: i32, mask: u8) -> Result<()> {
        let path = self.path(key, level);
        let tile = if level == 0 {
            if let Some(entry) = self.cache.get(&key) {
                return write(&path, &entry.tile.encode());
            }
            self.read(self.stage(key), true)
        } else {
            let (id, x, z) = key;
            let mut parent = self.read(path.clone(), false);
            for q in 0..4 {
                if mask & (1 << q) == 0 {
                    continue;
                }
                let (qx, qz) = (q & 1, q >> 1);
                let child = (id, x * 2 + qx, z * 2 + qz);
                if let Some(entry) = self.cache.get(&child).filter(|e| level == 1 && !e.dirty) {
                    parent.set_quadrant(qx as usize, qz as usize, Some(&entry.tile));
                } else {
                    let tile = self.read(self.path(child, level - 1), false);
                    parent.set_quadrant(qx as usize, qz as usize, Some(&tile));
                }
            }
            parent
        };
        write(&path, &tile.encode())
    }
    fn publish(&mut self, db: &Connection, metrics: &mut Metrics, level: i32, jobs: &[(Key, u8)]) -> Result<Vec<Key>> {
        // A level reads only the completed level below. Compress and sync unrelated files concurrently.
        let render = |group: &[(Key, u8)]| group.iter().map(|&(key, mask)| (key, self.render(key, level, mask))).collect::<Vec<_>>();
        let results = std::thread::scope(|scope| {
            let mut groups = jobs.chunks(jobs.len().div_ceil(4).max(1));
            let first = groups.next().unwrap_or_default();
            let workers: Vec<_> = groups.map(|g| (g, std::thread::Builder::new().spawn_scoped(scope, move || render(g)))).collect();
            let mut results = render(first);
            for (g, worker) in workers {
                results.extend(match worker {
                    Ok(w) => w.join().unwrap(),
                    Err(_) => render(g),
                });
            }
            results
        });
        let mut published = Vec::new();
        for (key, result) in results {
            if metrics.skip(result)?.is_some() {
                self.published(db, key, level)?;
                published.push(key);
            } else {
                self.write_failed = true;
            }
        }
        Ok(published)
    }
    pub fn flush(&mut self, db: &Connection, metrics: &mut Metrics) -> Result<()> {
        let mut dirty = self.staged.clone();
        dirty.extend(self.cache.iter().filter(|(_, e)| e.dirty).map(|(key, _)| *key));
        let jobs: Vec<_> = dirty.into_iter().map(|key| (key, 0)).collect();
        for key in self.publish(db, metrics, 0, &jobs)? {
            if let Some(e) = self.cache.get_mut(&key) {
                e.dirty = false;
            }
            if self.staged.remove(&key) {
                metrics.skip(fs::remove_file(self.stage(key)).map_err(Into::into))?;
            }
        }
        Ok(())
    }
    pub fn pyramid(&mut self, db: &Connection, metrics: &mut Metrics) -> Result<()> {
        let mut changed: Vec<_> = self.pending.drain().collect();
        for level in 1..=7 {
            let mut parents = BTreeMap::new();
            for (id, x, z) in changed.drain(..) {
                *parents.entry((id, x >> 1, z >> 1)).or_insert(0u8) |= 1 << ((z & 1) * 2 + (x & 1));
            }
            changed = self.publish(db, metrics, level, &parents.into_iter().collect::<Vec<_>>())?;
        }
        Ok(())
    }
    pub fn notify(&mut self, events: &broadcast::Sender<Event>) {
        for (dim, tiles) in self.notices.drain() {
            let (world, dir, _) = &self.paths[&dim];
            send(events, "tiles", json!({"world":&**world,"dimension":dir,"tiles":tiles}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_tile_survives_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path(), 0, 3, -4);
        let mut tile = Tile::new();
        tile.light.fill(0x85);
        tile.seen.fill(7);
        write(&path, &tile.encode()).unwrap();
        assert!(load(&path).unwrap() == tile);
        assert!(load(&file(dir.path(), 0, 9, 9)).unwrap().is_empty(), "no file yet: an empty tile");
        // anything that isn't exactly a tile is refused, not read in part
        let mut long = tile.encode();
        long.push(0);
        write(&path, &long).unwrap();
        assert!(load(&path).is_err());
    }
}
