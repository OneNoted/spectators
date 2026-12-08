//! The archive's map index and the HTTP server that shows it.
mod bench;
mod colors;
mod http;
mod index;
mod live;
mod queries;
#[cfg(test)]
mod tests;
mod tiles;
mod view;

use crate::{
    config::{Config, MapConfig},
    hub::Hub,
    terrain::Ingest,
};
use anyhow::{anyhow, Result};
use bytes::Bytes;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use spectators_archive::{sanitize as dir, Archive};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
};
use tokio::sync::broadcast;

type Event = (&'static str, Arc<str>);
type Worker = JoinHandle<Result<index::Metrics>>;
pub struct Map {
    root: PathBuf,
    cfg: MapConfig,
    archive: Arc<Archive>,
    reader: Mutex<Connection>,
    clusters: Mutex<(Connection, queries::Clusters)>,
    events: broadcast::Sender<Event>,
    edits: mpsc::Sender<http::Edit>,
    stop: Arc<AtomicBool>,
    worker: Mutex<Option<Worker>>,
    palette: Bytes,
    blocks: Value,
    /// Where animals were last seen.
    herds: Mutex<live::Herds>,
}

fn readonly(root: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(root.join("index.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)?)
}
fn seed(cfg: &MapConfig, world: &str) -> Option<i64> {
    let hashed = crate::terrain::hashed_seed(world);
    cfg.seed.filter(|s| format!("{:016x}", spectators_atlas::placement::obfuscate_seed(*s) as u64) == hashed)
}
fn send(events: &broadcast::Sender<Event>, name: &'static str, data: Value) {
    if events.receiver_count() > 0 {
        let _ = events.send((name, data.to_string().into()));
    }
}

impl Map {
    /// Open the map and start its archive indexer. Give the sender to the hub.
    pub fn start(cfg: &Config, archive: Arc<Archive>) -> Result<(Arc<Self>, mpsc::Sender<Ingest>)> {
        Self::open(cfg, archive, false)
    }
    fn open(cfg: &Config, archive: Arc<Archive>, force: bool) -> Result<(Arc<Self>, mpsc::Sender<Ingest>)> {
        let root = cfg.data_dir.join("map");
        std::fs::create_dir_all(&root)?;
        let (blocks, palette) = colors::blocks(cfg.map.palette.as_deref())?;
        let (tx, rx) = mpsc::channel();
        let (edits, requests) = mpsc::channel();
        let events = broadcast::channel(128).0;
        let stop = Arc::new(AtomicBool::new(false));
        let index = index::Index::open(&root, &cfg.data_dir.join("world"), events.clone(), force)?;
        let reader = Mutex::new(readonly(&root)?);
        let clusters = Mutex::new((readonly(&root)?, Default::default()));
        let done = stop.clone();
        let indexed = archive.clone();
        let worker = std::thread::Builder::new().name("map-index".into()).spawn(move || {
            let result = index.run(indexed, rx, requests, |_| done.load(Ordering::Acquire), 64);
            if let Err(e) = &result {
                tracing::error!("map has stopped updating: {e:#}; `spectators map reindex` rebuilds it");
            }
            result
        })?;
        Ok((
            Arc::new(Self {
                herds: Mutex::new(live::Herds::load(&root.join("herds.json"))),
                root,
                cfg: cfg.map.clone(),
                archive,
                reader,
                clusters,
                events,
                edits,
                stop,
                worker: Mutex::new(Some(worker)),
                palette,
                blocks,
            }),
            tx,
        ))
    }
    /// What the archive couldn't keep: writes dropped because its queue was full (they are lost
    /// until the subject loads those chunks again) and failed writes (they stay queued and are retried).
    fn archive_health(&self) -> Value {
        let s = self.archive.stats();
        serde_json::json!({"dropped": s.dropped, "write_errors": s.write_errors, "pending_bytes": s.pending_bytes})
    }
    fn finish(&self) -> Result<index::Metrics> {
        self.stop.store(true, Ordering::Release);
        self.join()
    }
    fn join(&self) -> Result<index::Metrics> {
        match self.worker.lock().unwrap().take() {
            Some(w) => w.join().map_err(|_| anyhow!("map index thread panicked"))?,
            None => Ok(Default::default()),
        }
    }
    /// Drain pending ingest and checkpoint any unfinished archive replay.
    pub fn close(&self) {
        if let Err(e) = self.finish() {
            tracing::warn!("closing map: {e:#}");
        }
    }
    /// Serve the web map on the configured listener.
    pub async fn serve(self: Arc<Self>, hub: Arc<Hub>) -> Result<()> {
        let listener = tokio::net::TcpListener::bind(&self.cfg.listen).await?;
        tracing::info!("world map at http://{}", listener.local_addr()?);
        http::serve(listener, self, hub).await
    }
}

pub fn command(cfg: &Config, words: &[String]) -> Result<()> {
    match words {
        [cmd] if cmd == "stats" => bench::stats(&cfg.data_dir.join("map")),
        [cmd] if cmd == "reindex" => {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            anyhow::ensure!(
                rt.block_on(crate::control::client(&cfg.control_socket(), &["status".into()])).is_err(),
                "stop the running cam before reindexing"
            );
            let archive = Arc::new(Archive::open(&cfg.data_dir.join("world"), Default::default())?);
            let (map, tx) = Map::open(cfg, archive, true)?;
            drop(tx);
            let metrics = map.join()?;
            println!("indexed {} chunks, skipped {} malformed", metrics.chunks, metrics.malformed);
            Ok(())
        }
        [cmd, args @ ..] if cmd == "bench" => bench::run(args),
        _ => anyhow::bail!("usage: spectators map reindex | stats | bench [--chunks N] [--dir PATH]"),
    }
}
