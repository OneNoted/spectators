//! `spectators.toml`. Every field is optional; see `spectators.example.toml`.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where Minecraft clients connect.
    pub listen: String,
    /// Verify accounts with Mojang. Keep this on whenever anyone but you can reach the cam:
    /// without it, anyone can claim any name (including an admin's).
    pub online_mode: bool,
    pub hide_watcher_names: bool,
    pub public_subject_name: Option<String>,
    pub session_server: String,
    pub max_spectators: usize,
    /// How far spectators see, in chunks (limited to terrain the subject has seen).
    pub view_distance: i32,
    /// State lives here: approvals, the terrain cache, the waiting room's registries.
    pub data_dir: PathBuf,
    /// Unix socket for `spectators ctl`. Defaults to `$XDG_RUNTIME_DIR/spectators.sock`.
    pub control_socket: Option<PathBuf>,
    pub feed: FeedConfig,
    pub access: AccessConfig,
    pub terrain: TerrainConfig,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeedConfig {
    /// The feed (the tap inside the subject's client) we connect to.
    pub addr: String,
    /// Optionally (re)install the mineflayer tap through a control panel that evaluates JS.
    pub inject: Option<InjectConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectConfig {
    /// `host:port` of an HTTP endpoint taking `POST /cmd` with a `js <code>` body.
    pub control_panel: String,
    /// The tap script to load (feeders/mineflayer.js).
    pub script: PathBuf,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccessConfig {
    /// Players (names or UUIDs) who can approve others and always get in.
    pub admins: Vec<String>,
    /// New players wait in the lobby until an admin approves them.
    pub require_approval: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainConfig {
    /// Keep chunks the subject has unloaded, so spectators can roam everywhere it's been.
    pub keep: bool,
    /// Per dimension; the least recently seen chunks go first.
    pub max_chunks: usize,
    /// Persist the cache across restarts.
    pub persist: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "127.0.0.1:25566".into(),
            online_mode: true,
            hide_watcher_names: true,
            public_subject_name: None,
            session_server: "https://sessionserver.mojang.com".into(),
            max_spectators: 16,
            view_distance: 12,
            data_dir: "data".into(),
            control_socket: None,
            feed: FeedConfig::default(),
            access: AccessConfig::default(),
            terrain: TerrainConfig::default(),
        }
    }
}
impl Default for FeedConfig {
    fn default() -> Self {
        FeedConfig { addr: "127.0.0.1:25567".into(), inject: None }
    }
}
impl Default for TerrainConfig {
    fn default() -> Self {
        TerrainConfig { keep: true, max_chunks: 40_000, persist: true }
    }
}

impl Config {
    /// Load `path` (a missing file means all defaults). Relative paths are relative to the file.
    pub fn load(path: &Path) -> Result<Self> {
        let mut cfg: Config = match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("reading {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let resolve = |p: &Path| if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
        cfg.data_dir = resolve(&cfg.data_dir);
        if let Some(i) = &mut cfg.feed.inject {
            i.script = resolve(&i.script).canonicalize().unwrap_or_else(|_| resolve(&i.script));
        }
        cfg.view_distance = cfg.view_distance.clamp(2, 32);
        Ok(cfg)
    }
    pub fn control_socket(&self) -> PathBuf {
        self.control_socket.clone().unwrap_or_else(default_socket)
    }
}

#[cfg(unix)]
pub fn default_socket() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("spectators.sock")
}

#[cfg(windows)]
pub fn default_socket() -> PathBuf {
    PathBuf::from(r"\\.\pipe\spectators")
}
