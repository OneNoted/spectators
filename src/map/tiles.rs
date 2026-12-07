use anyhow::{anyhow, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use rusqlite::{params, Connection};
use serde_json::json;
use spectators_atlas::tile::Tile;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::broadcast;

use super::{send, Event};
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
    let mut bytes = Vec::with_capacity(1_600_000);
    GzDecoder::new(f).take(1_600_000).read_to_end(&mut bytes)?;
    Tile::decode(&bytes).ok_or_else(|| anyhow!("invalid tile {}", path.display()))
}
struct Entry {
    tile: Tile,
    used: u64,
    dirty: bool,
}
#[derive(Default)]
pub struct Tiles {
    cache: HashMap<Key, Entry>,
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
    fn write(&mut self, db: &Connection, key: Key, level: i32, bytes: &[u8]) -> Result<()> {
        let path = self.path(key, level);
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        let mut gz = GzEncoder::new(std::io::BufWriter::new(fs::File::create(&tmp)?), Compression::fast());
        gz.write_all(bytes)?;
        gz.finish()?.flush()?;
        fs::rename(tmp, path)?;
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
                let entry = self.cache.remove(&old).unwrap();
                if entry.dirty {
                    // Only published gzip files get versions. A tile repeatedly evicted during a
                    // sweep can be reopened cheaply until the next five-second flush.
                    let path = self.stage(old);
                    fs::write(path, entry.tile.encode())?;
                    self.staged.insert(old);
                }
            }
            let path = self.path(key, 0);
            let tile = if self.staged.contains(&key) {
                Tile::decode(&fs::read(self.stage(key))?).ok_or_else(|| anyhow!("invalid staged tile"))?
            } else {
                load(&path)?
            };
            self.cache.insert(key, Entry { tile, used: 0, dirty: false });
        }
        let e = self.cache.get_mut(&key).unwrap();
        e.used = self.clock;
        e.dirty = true;
        Ok(&mut e.tile)
    }
    pub fn flush(&mut self, db: &Connection) -> Result<()> {
        for key in self.cache.iter().filter(|(_, e)| e.dirty).map(|(k, _)| *k).collect::<Vec<_>>() {
            let mut entry = self.cache.remove(&key).unwrap();
            self.write(db, key, 0, &entry.tile.encode())?;
            if self.staged.remove(&key) {
                fs::remove_file(self.stage(key))?;
            }
            entry.dirty = false;
            self.cache.insert(key, entry);
        }
        for key in std::mem::take(&mut self.staged) {
            let path = self.stage(key);
            self.write(db, key, 0, &fs::read(&path)?)?;
            fs::remove_file(path)?;
        }
        Ok(())
    }
    pub fn pyramid(&mut self, db: &Connection) -> Result<()> {
        let mut changed = std::mem::take(&mut self.pending);
        for level in 1..=7 {
            let mut parents = BTreeMap::new();
            for (id, x, z) in changed.drain() {
                *parents.entry((id, x >> 1, z >> 1)).or_insert(0u8) |= 1 << ((z & 1) * 2 + (x & 1));
            }
            for (key, mask) in parents {
                let (id, x, z) = key;
                let mut parent = load(&self.path(key, level))?;
                for q in 0..4 {
                    if mask & (1 << q) == 0 {
                        continue;
                    }
                    let (qx, qz) = (q & 1, q >> 1);
                    let child = load(&self.path((id, x * 2 + qx, z * 2 + qz), level - 1))?;
                    parent.set_quadrant(qx as usize, qz as usize, Some(&child));
                }
                self.write(db, key, level, &parent.encode())?;
                changed.insert(key);
            }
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
