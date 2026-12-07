//! spectators: watch someone's Minecraft world live from a real 26.3 client.
//!
//! ```text
//!   subject's client ── tap ──feed──▶ spectators ◀── Minecraft clients (spectators)
//! ```
//!
//! The tap streams the exact packets the real server sends the subject; spectators caches the world
//! and serves it to spectators. Nothing a spectator does ever reaches the subject or the server.

mod access;
mod config;
mod containers;
mod control;
mod feed;
mod hub;
mod lobby;
mod map;
mod net;
mod protocol;
mod session;
mod space;
mod supervise;
mod terrain;
mod world;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Configuration file (missing = defaults).
    #[arg(short, long, default_value = "spectators.toml", global = true)]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the cam (the default).
    Run,
    /// Maintain or benchmark the world map.
    Map {
        #[arg(required = true)]
        words: Vec<String>,
        /// Number of synthetic chunks for the benchmark.
        #[arg(long)]
        chunks: Option<u32>,
        /// Empty directory for the benchmark archive and map.
        #[arg(long)]
        dir: Option<String>,
    },
    /// Talk to a running cam: status, pending, approve <player>, deny <player>, revoke <player>, kick <player>, approved.
    Ctl {
        #[arg(required = true)]
        words: Vec<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = config::Config::load(&cli.config)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    match cli.command.unwrap_or(Cmd::Run) {
        Cmd::Map { mut words, chunks, dir } => {
            if let Some(n) = chunks {
                words.extend(["--chunks".into(), n.to_string()]);
            }
            if let Some(path) = dir {
                words.extend(["--dir".into(), path]);
            }
            map::command(&cfg, &words)
        }
        Cmd::Ctl { words } => {
            println!("{}", runtime.block_on(control::client(&cfg.control_socket(), &words))?);
            Ok(())
        }
        Cmd::Run => {
            tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "spectators=info".into()))
                .with_target(false)
                .init();
            runtime.block_on(run(cfg))
        }
    }
}

/// The world archive lives in `<data>/world`. If it can't be opened the cam still runs, showing
/// only what the subject has loaded.
fn open_archive(cfg: &config::Config) -> Option<Arc<spectators_archive::Archive>> {
    let options = spectators_archive::Options { cache_bytes: cfg.archive.cache_mb << 20, ..Default::default() };
    match spectators_archive::Archive::open(&cfg.data_dir.join("world"), options) {
        Ok(a) => Some(Arc::new(a)),
        Err(e) => {
            tracing::warn!("the world archive is unavailable ({e}); chunks won't be kept");
            None
        }
    }
}

async fn run(cfg: config::Config) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(&cfg.listen).await?;
    let archive = cfg.archive.enabled.then(|| open_archive(&cfg)).flatten();
    let (map, index) = if let Some(a) = archive.as_ref().filter(|_| cfg.map.enabled) {
        match map::Map::start(&cfg, a.clone()) {
            Ok((map, tx)) => (Some(map), Some(tx)),
            Err(e) => {
                tracing::warn!("world map unavailable: {e:#}");
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    let hub = Arc::new(hub::Hub::new(&cfg, archive, index));
    let mut tasks = supervise::Tasks::default();
    if let Some(map) = map.clone() {
        let hub = hub.clone();
        tasks.optional("the world map", async move {
            if let Err(e) = map.serve(hub).await {
                tracing::warn!("world map HTTP server: {e:#}");
            }
        });
    }
    tracing::info!(
        "listening on {} ({} mode{}), {} feed(s)",
        cfg.listen,
        if cfg.online_mode { "online" } else { "offline" },
        if cfg.access.require_approval { ", approval required" } else { "" },
        hub.feeds.len()
    );
    if !cfg.online_mode && !listener.local_addr()?.ip().is_loopback() {
        tracing::warn!("offline mode on a public address: anyone can claim any name, including an admin's");
    }

    for (feed, connection) in hub.feeds.iter().zip(cfg.connections()) {
        let name = feed.name.as_ref().map_or("the feed".to_string(), |name| format!("the {name} feed"));
        tasks.vital(name.clone(), feed::run(feed.clone(), connection));
        tasks.vital(format!("{name}'s clock"), feed.clone().ticker());
    }
    tasks.vital("the lobby", lobby::ticker(hub.clone()));
    {
        let containers = hub.containers.clone();
        tasks.optional("the container record", async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            loop {
                tick.tick().await;
                let containers = containers.clone();
                let _ = tokio::task::spawn_blocking(move || containers.save()).await;
            }
        });
    }
    let socket = cfg.control_socket.clone().unwrap_or_else(config::default_socket);
    {
        let hub = hub.clone();
        tasks.optional("the control socket", async move {
            if let Err(e) = control::serve(hub, &socket).await {
                tracing::warn!("control socket: {e:#}");
            }
        });
    }

    static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let terminate = async {
        #[cfg(unix)]
        terminate.recv().await;
        #[cfg(windows)]
        std::future::pending::<()>().await;
    };
    tokio::pin!(terminate);
    let failure = loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let Ok(permit) = hub.admission.clone().try_acquire_owned() else { continue };
                let (hub, sid) = (hub.clone(), NEXT_SESSION.fetch_add(1, Ordering::Relaxed));
                tokio::spawn(async move {
                    if let Err(e) = session::handle(hub, stream, sid, permit).await {
                        tracing::debug!("session {sid}: {e:#}");
                    }
                });
            }
            _ = tokio::signal::ctrl_c() => break None,
            _ = &mut terminate => break None,
            failure = tasks.failed() => break Some(failure),
        }
    };
    match &failure {
        // Not something to carry on from: see `supervise`. A service manager starts us again.
        Some(e) => tracing::error!("{e}; saving terrain and stopping, to be started again"),
        None => tracing::info!("saving terrain and shutting down"),
    }
    tasks.stop().await;
    hub.save_terrain();
    if let Some(map) = map {
        map.close();
    }
    failure.map_or(Ok(()), Err)
}
