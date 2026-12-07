//! A region-indexed, append-only archive of opaque Minecraft chunks.
#![forbid(unsafe_code)]

mod disk;
mod lru;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use disk::{Disk, SLOTS};
use lru::Lru;

pub struct Options {
    pub cache_bytes: usize,
    pub open_regions: usize,
    pub flush_interval: Duration,
    pub flush_bytes: usize,
    /// Payload budget across queued and in-flight writes. Pending chunks can still be replaced.
    pub max_pending_bytes: usize,
    pub sync: bool,
    pub compact: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cache_bytes: 64 << 20,
            open_regions: 128,
            flush_interval: Duration::from_secs(1),
            flush_bytes: 8 << 20,
            max_pending_bytes: 512 << 20,
            sync: true,
            compact: true,
        }
    }
}

#[derive(Clone)]
pub struct Chunk {
    pub base: Bytes,
    pub patches: Bytes,
    pub seen: u32,
    pub format: u16,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    pub puts: u64,
    /// Writes dropped by the pending payload budget.
    pub dropped: u64,
    pub bytes_written: u64,
    pub gets: u64,
    pub cache_hits: u64,
    pub pending_bytes: u64,
    pub open_regions: usize,
    pub compactions: u64,
    pub recovered_records: u64,
    pub write_errors: u64,
}

pub struct RegionInfo {
    pub present: [u64; 16],
    pub seen: Box<[u32; SLOTS]>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
struct Key {
    dim: usize,
    rx: i32,
    rz: i32,
}

#[derive(Clone)]
struct Change {
    base: Option<(Bytes, u16)>,
    patches: Bytes,
    seen: u32,
}

impl Change {
    fn size(&self) -> usize {
        self.base.as_ref().map_or(0, |(b, _)| b.len()) + self.patches.len()
    }

    fn overlay(&self, older: Option<&Change>) -> Self {
        Self { base: self.base.clone().or_else(|| older.and_then(|c| c.base.clone())), ..self.clone() }
    }

    fn chunk(&self) -> Option<Chunk> {
        let (base, format) = self.base.clone()?;
        Some(Chunk { base, format, patches: self.patches.clone(), seen: self.seen })
    }
}

type Changes = HashMap<usize, Change>;
type Batch = HashMap<Key, Changes>;
type Reply = mpsc::Sender<io::Result<()>>;

enum Applied {
    Flushed { eligible: bool, rejected: Vec<usize> },
    NextCycle,
}

const RETRY: Duration = Duration::from_secs(2);

struct CompactionRetry {
    due: Instant,
    delay: Duration,
    error: io::Error,
}

type Retries = HashMap<Key, CompactionRetry>;

fn compaction_result(retries: &mut Retries, key: Key, result: io::Result<()>) -> io::Result<()> {
    match &result {
        Ok(()) => {
            retries.remove(&key);
        }
        Err(e) => {
            let delay = retries.get(&key).map_or(RETRY, |r| (r.delay * 2).min(Duration::from_secs(300)));
            retries.insert(key, CompactionRetry { due: Instant::now() + delay, delay, error: io::Error::new(e.kind(), e.to_string()) });
        }
    }
    result
}

struct Queue {
    queued: Batch,
    queued_bytes: usize,
    flight: Arc<Batch>,
    flight_bytes: usize,
    replies: Vec<Reply>,
    dropped: u64,
    drop_warned: Option<Instant>,
    closed: bool,
    epoch: u64,
    cache: Lru<(Key, usize), Chunk>,
}

impl Queue {
    fn insert(&mut self, key: Key, id: usize, mut change: Change) {
        let region = self.queued.entry(key).or_default();
        if let Some(old) = region.get(&id) {
            self.queued_bytes -= old.size();
            if change.base.is_none() {
                change.base.clone_from(&old.base);
            }
        }
        self.queued_bytes += change.size();
        region.insert(id, change);
    }

    fn pending(&self, key: Key, id: usize) -> Option<Change> {
        let older = self.flight.get(&key).and_then(|r| r.get(&id));
        let newer = self.queued.get(&key).and_then(|r| r.get(&id));
        newer.map(|c| c.overlay(older)).or_else(|| older.cloned())
    }
}

type Handle = Arc<RwLock<Option<Disk>>>;

// Pin in-use entries so eviction cannot create a second writer/recovery handle for the same path.
struct Regions {
    active: HashMap<Key, (Handle, usize)>,
    idle: Lru<Key, Handle>,
}

struct Lease<'a> {
    shared: &'a Shared,
    key: Key,
    handle: Handle,
    opened: bool,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut r = self.shared.regions.lock().unwrap();
        let entry = r.active.get_mut(&self.key).unwrap();
        entry.1 -= 1;
        if entry.1 == 0 {
            let (handle, _) = r.active.remove(&self.key).unwrap();
            let evicted = self.opened.then(|| r.idle.insert(self.key, handle, 1));
            drop(r);
            drop(evicted);
        }
    }
}

struct Shared {
    opts: Options,
    root_lock: RwLock<Option<fs::File>>,
    dirs: RwLock<Vec<PathBuf>>,
    queue: Mutex<Queue>,
    wake: Condvar,
    regions: Mutex<Regions>,
    puts: AtomicU64,
    written: AtomicU64,
    gets: AtomicU64,
    hits: AtomicU64,
    compactions: AtomicU64,
    recovered: AtomicU64,
    errors: AtomicU64,
}

impl Shared {
    fn path(&self, key: Key) -> PathBuf {
        self.dirs.read().unwrap()[key.dim].join(format!("r.{}.{}.spr", key.rx, key.rz))
    }

    fn region(&self, key: Key, create: bool) -> io::Result<Lease<'_>> {
        let mut r = self.regions.lock().unwrap();
        let handle = if let Some((handle, count)) = r.active.get_mut(&key) {
            *count += 1;
            handle.clone()
        } else {
            let handle = r.idle.remove(key).unwrap_or_default();
            r.active.insert(key, (handle.clone(), 1));
            handle
        };
        drop(r);
        let mut lease = Lease { shared: self, key, handle, opened: false };
        lease.opened = lease.handle.read().unwrap().is_some();
        if !lease.opened {
            let mut disk = lease.handle.write().unwrap();
            if disk.is_none() {
                // A dimension may outlive its archive. Recovery and temp cleanup require the root lock.
                let root_lock = self.root_lock.read().unwrap();
                if root_lock.is_none() {
                    return Err(io::Error::other("archive is closed"));
                }
                let (opened, count) = Disk::open(&self.path(key), create, self.opts.sync)?;
                self.recovered.fetch_add(count, Relaxed);
                *disk = opened;
            }
            lease.opened = disk.is_some();
        }
        Ok(lease)
    }

    fn enqueue(&self, key: Key, id: usize, change: Change) {
        let mut q = self.queue.lock().unwrap();
        if q.closed {
            self.errors.fetch_add(1, Relaxed);
            tracing::warn!(?key, id, "write after archive shutdown");
            return;
        }
        let was_empty = q.queued.is_empty();
        if q.queued_bytes.saturating_add(q.flight_bytes).saturating_add(change.size()) > self.opts.max_pending_bytes
            && !q.queued.get(&key).is_some_and(|r| r.contains_key(&id))
            && !q.flight.get(&key).is_some_and(|r| r.contains_key(&id))
        {
            // The feed must not wait for a disk that can't keep up, so the write is lost. Say so.
            q.dropped += 1;
            if q.drop_warned.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                q.drop_warned = Some(Instant::now());
                let pending_bytes = q.queued_bytes + q.flight_bytes;
                tracing::warn!(dropped = q.dropped, pending_bytes, "archive write queue is full: chunk writes are being dropped");
            }
            return;
        }
        q.insert(key, id, change);
        q.cache.remove((key, id));
        q.epoch = q.epoch.wrapping_add(1);
        self.puts.fetch_add(1, Relaxed);
        if was_empty || q.queued_bytes >= self.opts.flush_bytes {
            self.wake.notify_one();
        }
    }

    fn compact(&self, key: Key, lease: &Lease<'_>, disk: Disk) -> io::Result<()> {
        let path = self.path(key);
        let tmp = path.with_extension("spr.tmp");
        let (replacement, damaged) = disk.compact_to(&tmp)?;
        drop(disk);
        let mut current = lease.handle.write().unwrap();
        #[cfg(windows)]
        {
            // Release our own source and destination handles. Outstanding reads may still veto the rename.
            current.take();
            drop(replacement);
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(tmp);
            #[cfg(windows)]
            {
                *current = Disk::open(&path, false, self.opts.sync)?.0;
            }
            return Err(e);
        }
        #[cfg(windows)]
        let replacement = Disk::open(&path, false, self.opts.sync)?.0.ok_or(io::ErrorKind::NotFound)?;
        *current = Some(replacement);
        if !damaged.is_empty() {
            let mut q = self.queue.lock().unwrap();
            q.epoch = q.epoch.wrapping_add(1);
            for id in damaged {
                q.cache.remove((key, id));
            }
        }
        drop(current);
        self.compactions.fetch_add(1, Relaxed);
        disk::sync_dir(path.parent().unwrap())
    }

    fn apply(&self, key: Key, changes: &Changes, compacted: &mut bool, retries: &mut Retries) -> io::Result<Applied> {
        let create = changes.values().any(|c| c.base.is_some());
        let lease = self.region(key, create)?;
        let Some(mut disk) = lease.handle.read().unwrap().clone() else {
            return Ok(Applied::Flushed { eligible: false, rejected: Vec::new() });
        };
        if disk.needs_space(changes) {
            if let Some(retry) = retries.get(&key).filter(|r| r.due > Instant::now()) {
                return Err(io::Error::new(retry.error.kind(), retry.error.to_string()));
            }
            if *compacted {
                return Ok(Applied::NextCycle);
            }
            *compacted = true;
            compaction_result(retries, key, self.compact(key, &lease, disk))?;
            disk = lease.handle.read().unwrap().as_ref().unwrap().clone();
        }
        let parent = self.dirs.read().unwrap()[key.dim].clone();
        let (bytes, rejected) = disk.append(changes, &parent, self.opts.sync)?;
        self.written.fetch_add(bytes, Relaxed);
        let eligible = self.opts.compact && disk.eligible();
        *lease.handle.write().unwrap() = Some(disk);
        Ok(Applied::Flushed { eligible, rejected })
    }

    fn requeue(&self, key: Key, id: usize, old: &Change) {
        let mut q = self.queue.lock().unwrap();
        let newer = q.queued.get(&key).and_then(|r| r.get(&id));
        let merged = newer.map_or_else(|| old.clone(), |c| c.overlay(Some(old)));
        q.insert(key, id, merged);
    }

    fn compact_if_needed(&self, key: Key) -> io::Result<()> {
        let lease = self.region(key, false)?;
        let current = lease.handle.read().unwrap().clone();
        if let Some(disk) = current.filter(Disk::eligible) {
            self.compact(key, &lease, disk)?;
        }
        Ok(())
    }

    fn writer(&self) {
        let mut retries = Retries::new();
        let mut write_retry: Option<Instant> = None;
        let mut batch_epoch = 0;
        let mut last_warning: Option<Instant> = None;
        let mut candidates = Lru::new(self.opts.open_regions.max(1));
        loop {
            let mut q = self.queue.lock().unwrap();
            let next_retry = retries.values().map(|r| r.due).min();
            while !q.closed && q.replies.is_empty() && q.queued.is_empty() && candidates.len() == 0 && next_retry.is_none() {
                q = self.wake.wait(q).unwrap();
            }
            let start = Instant::now();
            while !q.closed && q.replies.is_empty() {
                let now = Instant::now();
                let interval = self.opts.flush_interval.saturating_sub(now - start);
                let mut wait = Duration::MAX;
                if !q.queued.is_empty() {
                    if q.queued_bytes >= self.opts.flush_bytes && (write_retry.is_none() || q.epoch != batch_epoch) {
                        break;
                    }
                    wait = write_retry.map_or(interval, |due| due.saturating_duration_since(now));
                }
                if candidates.len() != 0 {
                    wait = wait.min(interval);
                }
                if let Some(due) = next_retry {
                    wait = wait.min(due.saturating_duration_since(now));
                }
                if wait.is_zero() {
                    break;
                }
                q = self.wake.wait_timeout(q, wait).unwrap().0;
            }
            batch_epoch = q.epoch;
            let batch = Arc::new(std::mem::take(&mut q.queued));
            q.flight = batch.clone();
            q.flight_bytes = std::mem::take(&mut q.queued_bytes);
            let mut replies = std::mem::take(&mut q.replies);
            let closed = q.closed;
            drop(q);

            write_retry = None;
            let mut error = None;
            let mut failed_regions = std::collections::HashSet::new();
            let mut failed_bytes = 0;

            let mut compacted = false;
            let mut deferred = false;
            for (&key, changes) in batch.iter() {
                match self.apply(key, changes, &mut compacted, &mut retries) {
                    Ok(Applied::Flushed { eligible, rejected }) => {
                        if eligible && !retries.contains_key(&key) {
                            candidates.insert(key, (), 1);
                        }
                        if !rejected.is_empty() {
                            failed_regions.insert(key);
                            let due = Instant::now() + RETRY;
                            write_retry = Some(write_retry.unwrap_or(due).min(due));
                            error = Some(io::Error::other("archive region exceeds size limit"));
                        }
                        for id in rejected {
                            failed_bytes += changes[&id].size();
                            self.errors.fetch_add(1, Relaxed);
                            self.requeue(key, id, &changes[&id]);
                        }
                    }
                    Ok(Applied::NextCycle) => {
                        deferred = true;
                        for (&id, old) in changes {
                            self.requeue(key, id, old);
                        }
                    }
                    Err(e) => {
                        failed_regions.insert(key);
                        failed_bytes += changes.values().map(Change::size).sum::<usize>();
                        let due = retries.get(&key).map_or_else(|| Instant::now() + RETRY, |r| r.due);
                        write_retry = Some(write_retry.unwrap_or(due).min(due));
                        self.errors.fetch_add(1, Relaxed);
                        error = Some(e);
                        for (&id, old) in changes {
                            self.requeue(key, id, old);
                        }
                    }
                }
            }

            let mut compact_error = None;
            if !compacted {
                let due = retries.iter().min_by_key(|(_, r)| r.due).filter(|(_, r)| r.due <= Instant::now()).map(|(&key, _)| key);
                if let Some(key) = due.or_else(|| candidates.pop_oldest().filter(|k| !retries.contains_key(k))) {
                    candidates.remove(key);
                    if let Err(e) = compaction_result(&mut retries, key, self.compact_if_needed(key)) {
                        failed_regions.insert(key);
                        self.errors.fetch_add(1, Relaxed);
                        compact_error = Some(e);
                    }
                }
            }
            if let Some(e) = compact_error.as_ref().or(error.as_ref()) {
                if last_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                    tracing::warn!(failed_regions = failed_regions.len(), failed_bytes, error = %e, "archive writer failed");
                    last_warning = Some(Instant::now());
                }
            }
            let mut q = self.queue.lock().unwrap();
            if deferred && error.is_none() {
                q.replies.append(&mut replies);
            }
            let old = std::mem::take(&mut q.flight);
            q.flight_bytes = 0;
            drop(q);
            drop(old);
            for reply in replies {
                let _ = reply.send(error.as_ref().map_or(Ok(()), |e| Err(io::Error::new(e.kind(), e.to_string()))));
            }
            if closed && (!deferred || error.is_some()) {
                break;
            }
        }
    }
}

type Dimensions = HashMap<(String, String), Arc<Dimension>>;

/// Owns the sole writer for a root. Keep it alive while using its dimensions.
pub struct Archive {
    root: PathBuf,
    shared: Arc<Shared>,
    dims: Mutex<Dimensions>,
    writer: Option<JoinHandle<()>>,
}

impl Archive {
    pub fn open(root: &Path, options: Options) -> io::Result<Archive> {
        let root = std::path::absolute(root)?;
        disk::create_tree(&root, options.sync)?;
        let lock = fs::File::options().create(true).truncate(false).read(true).write(true).open(root.join(".lock"))?;
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => io::Error::new(io::ErrorKind::WouldBlock, "another spectators process is using this archive"),
            fs::TryLockError::Error(e) => e,
        })?;
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                queued: HashMap::new(),
                queued_bytes: 0,
                flight: Arc::default(),
                flight_bytes: 0,
                replies: Vec::new(),
                dropped: 0,
                drop_warned: None,
                closed: false,
                epoch: 0,
                cache: Lru::new(options.cache_bytes),
            }),
            regions: Mutex::new(Regions { active: HashMap::new(), idle: Lru::new(options.open_regions) }),
            dirs: RwLock::default(),
            opts: options,
            root_lock: RwLock::new(Some(lock)),
            wake: Condvar::new(),
            puts: 0.into(),
            written: 0.into(),
            gets: 0.into(),
            hits: 0.into(),
            compactions: 0.into(),
            recovered: 0.into(),
            errors: 0.into(),
        });
        let worker = shared.clone();
        let writer = Some(thread::Builder::new().name("chunk-archive".into()).spawn(move || worker.writer())?);
        Ok(Self { root, shared, dims: Mutex::default(), writer })
    }

    pub fn dimension(&self, world: &str, dimension: &str) -> io::Result<Arc<Dimension>> {
        let world = sanitize(world);
        let name = sanitize(dimension);
        let mut dims = self.dims.lock().unwrap();
        if let Some(dim) = dims.get(&(world.clone(), name.clone())) {
            return Ok(dim.clone());
        }
        let w = self.root.join(&world);
        let dir = w.join(&name);
        disk::create_dir(&w, self.shared.opts.sync)?;
        disk::create_dir(&dir, self.shared.opts.sync)?;
        let mut dirs = self.shared.dirs.write().unwrap();
        let id = dirs.len();
        dirs.push(dir.clone());
        let dim = Arc::new(Dimension { shared: self.shared.clone(), id, world: world.clone(), name: name.clone(), dir });
        dims.insert((world, name), dim.clone());
        Ok(dim)
    }

    pub fn dimensions(&self) -> io::Result<Vec<(String, String)>> {
        let mut pairs = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let w = entry?;
            if !w.file_type()?.is_dir() {
                continue;
            }
            for entry in fs::read_dir(w.path())? {
                let d = entry?;
                if d.file_type()?.is_dir() {
                    pairs.push((w.file_name().to_string_lossy().into(), d.file_name().to_string_lossy().into()));
                }
            }
        }
        Ok(pairs)
    }

    /// Wait for earlier puts. A failed write stays queued and a later flush can retry it.
    pub fn flush(&self) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        self.shared.queue.lock().unwrap().replies.push(tx);
        self.shared.wake.notify_one();
        rx.recv().map_err(|_| io::Error::other("archive writer stopped"))?
    }

    pub fn stats(&self) -> Stats {
        let s = &self.shared;
        let (pending_bytes, dropped) = {
            let q = s.queue.lock().unwrap();
            ((q.queued_bytes + q.flight_bytes) as u64, q.dropped)
        };
        let r = s.regions.lock().unwrap();
        Stats {
            puts: s.puts.load(Relaxed),
            gets: s.gets.load(Relaxed),
            cache_hits: s.hits.load(Relaxed),
            bytes_written: s.written.load(Relaxed),
            pending_bytes,
            dropped,
            open_regions: r.active.len() + r.idle.len(),
            compactions: s.compactions.load(Relaxed),
            recovered_records: s.recovered.load(Relaxed),
            write_errors: s.errors.load(Relaxed),
        }
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().closed = true;
        self.shared.wake.notify_one();
        if self.writer.take().unwrap().join().is_err() {
            tracing::warn!("archive writer panicked");
        }
        self.shared.root_lock.write().unwrap().take();
    }
}

pub fn sanitize(s: &str) -> String {
    let stem = s.trim_end_matches(['.', ' ']);
    let mut name: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    name.extend(std::iter::repeat_n('_', s.len() - stem.len()));
    let device = name.split('.').next().unwrap();
    let reserved = matches!(
        device.to_ascii_uppercase().as_bytes(),
        b"CON" | b"PRN" | b"AUX" | b"NUL" | [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
    );
    if reserved {
        name.insert(device.len(), '_');
    } else if name.is_empty() || name.eq_ignore_ascii_case(".lock") {
        name.push('_');
    }
    name
}

pub struct Dimension {
    shared: Arc<Shared>,
    id: usize,
    world: String,
    name: String,
    dir: PathBuf,
}

impl Dimension {
    pub fn world(&self) -> &str {
        &self.world
    }
    pub fn name(&self) -> &str {
        &self.name
    }

    fn key(&self, rx: i32, rz: i32) -> Key {
        Key { dim: self.id, rx, rz }
    }

    fn address(&self, x: i32, z: i32) -> (Key, usize) {
        (self.key(x >> 5, z >> 5), ((z & 31) * 32 + (x & 31)) as usize)
    }

    /// Queue a replacement, immediately visible to readers if admitted by the pending byte budget.
    pub fn put(&self, x: i32, z: i32, base: Bytes, patches: Bytes, seen: u32, format: u16) {
        let (key, id) = self.address(x, z);
        self.shared.enqueue(key, id, Change { base: Some((base, format)), patches, seen });
    }

    /// Replace the patch blob and timestamp if the chunk has a base.
    pub fn put_patches(&self, x: i32, z: i32, patches: Bytes, seen: u32) {
        let (key, id) = self.address(x, z);
        self.shared.enqueue(key, id, Change { base: None, patches, seen });
    }

    /// Check queued writes and the byte cache before doing blocking positional reads.
    pub fn get(&self, x: i32, z: i32) -> io::Result<Option<Chunk>> {
        let (key, id) = self.address(x, z);
        let s = &self.shared;
        s.gets.fetch_add(1, Relaxed);
        {
            let mut q = s.queue.lock().unwrap();
            if let Some(chunk) = q.pending(key, id).and_then(|c| c.chunk()) {
                return Ok(Some(chunk));
            }
            if let Some(chunk) = q.cache.get((key, id)) {
                s.hits.fetch_add(1, Relaxed);
                return Ok(Some(chunk));
            }
        }
        let lease = s.region(key, false)?;
        let disk = lease.handle.read().unwrap();
        let mut q = s.queue.lock().unwrap();
        let change = q.pending(key, id);
        if let Some(chunk) = change.as_ref().and_then(Change::chunk) {
            return Ok(Some(chunk));
        }
        let epoch = q.epoch;
        let Some(d) = disk.as_ref() else { return Ok(None) };
        let slot = d.slots[id];
        if slot.base_off == 0 {
            return Ok(None);
        }
        let file = d.file.clone();
        drop(q);
        drop(disk);
        drop(lease);
        let chunk = if let Some(c) = change {
            disk::read_payload(&file, id, slot, false)?.map(|base| Chunk { base, format: slot.format, seen: c.seen, patches: c.patches })
        } else {
            disk::read_chunk(&file, id, slot)?
        };
        if let Some(chunk) = &chunk {
            let weight = (chunk.base.len() + chunk.patches.len()).max(1);
            if weight <= s.opts.cache_bytes {
                q = s.queue.lock().unwrap();
                if q.epoch == epoch && q.pending(key, id).is_none() {
                    q.cache.insert((key, id), chunk.clone(), weight);
                }
            }
        }
        Ok(chunk)
    }

    pub fn contains(&self, x: i32, z: i32) -> io::Result<bool> {
        let (key, id) = self.address(x, z);
        if self.shared.queue.lock().unwrap().pending(key, id).is_some_and(|c| c.base.is_some()) {
            return Ok(true);
        }
        let lease = self.shared.region(key, false)?;
        let disk = lease.handle.read().unwrap();
        Ok(disk.as_ref().is_some_and(|d| d.slots[id].base_off != 0)
            || self.shared.queue.lock().unwrap().pending(key, id).is_some_and(|c| c.base.is_some()))
    }

    /// When the stored chunk was last seen, counting writes that are still queued.
    pub fn seen(&self, x: i32, z: i32) -> io::Result<Option<u32>> {
        let (key, id) = self.address(x, z);
        let lease = self.shared.region(key, false)?;
        let disk = lease.handle.read().unwrap();
        let stored = disk.as_ref().map(|d| d.slots[id]).filter(|s| s.base_off != 0).map(|s| s.seen);
        let pending = self.shared.queue.lock().unwrap().pending(key, id);
        Ok(pending.filter(|c| c.base.is_some() || stored.is_some()).map(|c| c.seen).or(stored))
    }

    pub fn region(&self, rx: i32, rz: i32) -> io::Result<Option<RegionInfo>> {
        let key = self.key(rx, rz);
        let lease = self.shared.region(key, false)?;
        let disk = lease.handle.read().unwrap();
        let mut info = RegionInfo { present: [0; 16], seen: Box::new([0; SLOTS]) };
        if let Some(d) = disk.as_ref() {
            for (id, slot) in d.slots.iter().enumerate().filter(|(_, s)| s.base_off != 0) {
                info.present[id / 64] |= 1 << (id % 64);
                info.seen[id] = slot.seen;
            }
        }
        let q = self.shared.queue.lock().unwrap();
        let mut exists = disk.is_some();
        for changes in [q.flight.get(&key), q.queued.get(&key)].into_iter().flatten() {
            exists = true;
            for (&id, c) in changes {
                let bit = 1 << (id % 64);
                if c.base.is_some() || info.present[id / 64] & bit != 0 {
                    info.present[id / 64] |= bit;
                    info.seen[id] = c.seen;
                }
            }
        }
        Ok(exists.then_some(info))
    }

    pub fn regions(&self) -> io::Result<Vec<(i32, i32)>> {
        let mut regions = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some((rx, rz)) = name.to_str().and_then(|s| s.strip_prefix("r.")?.strip_suffix(".spr")?.split_once('.')) {
                if let (Ok(x), Ok(z)) = (rx.parse(), rz.parse()) {
                    if entry.file_type()?.is_file() {
                        regions.push((x, z));
                    }
                }
            }
        }
        Ok(regions)
    }

    pub fn region_modified(&self, rx: i32, rz: i32) -> io::Result<Option<SystemTime>> {
        match fs::metadata(self.shared.path(self.key(rx, rz))) {
            Ok(m) => m.modified().map(Some),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Visit a snapshot of the stored records in base-file order, without holding archive locks.
    pub fn for_each_in_region(&self, rx: i32, rz: i32, f: &mut dyn FnMut(i32, i32, Chunk)) -> io::Result<()> {
        let lease = self.shared.region(self.key(rx, rz), false)?;
        let snapshot = lease.handle.read().unwrap().clone();
        drop(lease);
        if let Some(disk) = snapshot {
            disk.visit(|id, chunk| f((rx << 5) | (id as i32 & 31), (rz << 5) | (id as i32 >> 5), chunk))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
