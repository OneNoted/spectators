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
    pub feed: Option<FeedConfig>,
    pub feeds: Vec<NamedFeed>,
    pub access: AccessConfig,
    pub terrain: TerrainConfig,
    pub archive: ArchiveConfig,
    pub map: MapConfig,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedFeed {
    pub name: String,
    pub world: Option<String>,
    pub addr: String,
    pub inject: Option<InjectConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeedConfig {
    /// The feed (the tap inside the subject's client) we connect to.
    pub addr: String,
    /// Optionally (re)install the mineflayer tap through a control panel that evaluates JS.
    pub inject: Option<InjectConfig>,
}

#[derive(Clone, Debug, Deserialize)]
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

/// Settings from before the world archive. Still accepted so old files load: turning `keep` or
/// `persist` off turns the archive off; `max_chunks` no longer limits anything.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainConfig {
    pub keep: bool,
    pub max_chunks: usize,
    pub persist: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArchiveConfig {
    /// Keep every chunk the subject ever loads on disk, so the whole known world stays explorable.
    /// Off: spectators only see what the subject has loaded right now.
    pub enabled: bool,
    /// Memory for recently read archived chunks, shared by all spectators.
    pub cache_mb: usize,
    /// A name for the world being archived, put in front of the hashed seed the game server sends.
    /// Without it a world is known by that hash alone, so two worlds with the same seed (a server
    /// that was reset, two servers running the same map) would share one archive.
    pub world_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MapConfig {
    /// Serve the web map (needs the archive).
    pub enabled: bool,
    /// Where browsers reach it. Keep it on loopback unless everyone who can reach it may see the world.
    pub listen: String,
    /// Host names browsers may use to reach the map, besides `localhost`, loopback addresses and
    /// the `listen` address itself (for example the name a reverse proxy or tunnel serves it under).
    /// Requests for any other host are refused, which is what stops DNS rebinding.
    pub allowed_hosts: Vec<String>,
    /// Required (as a bearer token) to add, change or delete pins. Without one, only loopback
    /// clients may edit.
    pub edit_token: Option<String>,
    /// The world seed, if you know it: structure candidates are then exact. It only applies to the
    /// world it belongs to (checked against the hashed seed the server sends).
    pub seed: Option<i64>,
    /// A block colour file to use instead of the built-in palette (`spectators map palette` writes one).
    pub palette: Option<PathBuf>,
    /// A folder with the site's own look for the map: its `theme.css` is loaded after the map's
    /// stylesheet, and the fonts and images beside it are served under `theme/`.
    pub theme: Option<PathBuf>,
    /// A JSON file that says what is going on in the world: a project's progress, what each
    /// subject is doing, and the boxes it is working in. The map shows it and follows its changes.
    /// Whatever writes the file is yours; the README has its fields.
    pub status: Option<PathBuf>,
    /// A JSON file that says what each subject is doing right now: its state, the route it is
    /// following, where it is heading, the area it works in, where it has just been and the last
    /// things it did. The map draws it and follows the file, about once a second. The README has
    /// its fields; whatever writes it is yours.
    pub activity: Option<PathBuf>,
    /// Where a player's head comes from, as a picture: a URL with `{uuid}` in it, such as a skin
    /// renderer's face endpoint. Players and subjects are then drawn with their heads, and creatures
    /// with the face of a skin that looks like their kind (asked for by its texture id where the
    /// uuid goes). Browsers ask that address directly, so it learns who looks at the map and which
    /// players are on it.
    pub heads: Option<String>,
    /// Where pictures of the game's items are: a URL with `{name}` where the item's name goes
    /// (`theme/items/{name}.png` for a folder in the theme). The map then shows what a subject
    /// holds and carries as pictures. None are shipped: the game's art is Mojang's.
    pub items: Option<String>,
    /// The address spectators join in Minecraft, as they would type it. The map then says how to
    /// watch from the game. Leave it out when the cam isn't open to the map's visitors.
    pub join_address: Option<String>,
    /// A folder with a 3D viewer of your own: a page (`index.html`) and its files, served under
    /// `view/`. The map then offers to watch each subject in it. The viewer draws the world from
    /// the chunks and changes the map server hands out; which renderer it uses, and where that
    /// gets its textures, is the site's business.
    pub viewer: Option<PathBuf>,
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
            feed: None,
            feeds: Vec::new(),
            access: AccessConfig::default(),
            terrain: TerrainConfig::default(),
            archive: ArchiveConfig::default(),
            map: MapConfig::default(),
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

impl Default for ArchiveConfig {
    fn default() -> Self {
        ArchiveConfig { enabled: true, cache_mb: 64, world_id: None }
    }
}
impl Default for MapConfig {
    fn default() -> Self {
        MapConfig {
            enabled: true,
            listen: "127.0.0.1:25568".into(),
            allowed_hosts: Vec::new(),
            edit_token: None,
            seed: None,
            palette: None,
            theme: None,
            viewer: None,
            status: None,
            activity: None,
            heads: None,
            items: None,
            join_address: None,
        }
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
        anyhow::ensure!(cfg.feed.is_none() || cfg.feeds.is_empty(), "choose [feed] or [[feeds]]");
        let plain = |s: &str| (1..=48).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        let mut names = std::collections::HashSet::new();
        let mut addresses = std::collections::HashSet::new();
        for f in &cfg.feeds {
            anyhow::ensure!(plain(&f.name) && names.insert(f.name.to_ascii_lowercase()), "feed names must be distinct plain names");
            anyhow::ensure!(!f.addr.is_empty() && addresses.insert(&f.addr), "each feed needs a distinct address");
            anyhow::ensure!(f.world.as_deref().is_none_or(plain), "feed world must be a plain name");
        }
        for i in cfg.feed.iter_mut().filter_map(|f| f.inject.as_mut()).chain(cfg.feeds.iter_mut().filter_map(|f| f.inject.as_mut())) {
            i.script = resolve(&i.script).canonicalize().unwrap_or_else(|_| resolve(&i.script));
        }
        cfg.map.palette = cfg.map.palette.as_deref().map(resolve);
        cfg.map.viewer = cfg.map.viewer.as_deref().map(resolve);
        if let Some(id) = &cfg.archive.world_id {
            // it becomes part of a directory name and of the map's URLs
            anyhow::ensure!(plain(id), "[archive] world_id must be 1 to 48 letters, digits, '_' or '-' (got {id:?})");
        }
        cfg.archive.enabled &= cfg.terrain.keep && cfg.terrain.persist;
        cfg.map.enabled &= cfg.archive.enabled;
        cfg.view_distance = cfg.view_distance.clamp(2, 32);
        Ok(cfg)
    }
    pub fn connections(&self) -> Vec<FeedConfig> {
        if self.feeds.is_empty() {
            vec![self.feed.clone().unwrap_or_default()]
        } else {
            self.feeds.iter().map(|f| FeedConfig { addr: f.addr.clone(), inject: f.inject.clone() }).collect()
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn load(toml: &str) -> Result<Config> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spectators.toml");
        std::fs::write(&path, toml).unwrap();
        Config::load(&path)
    }

    #[test]
    fn feed_tables_validate_names_and_resolve_injection_paths() {
        let feeds = r#"
            [[feeds]]
            name = "bot-a"
            addr = "localhost:25567"
            world = "survival"
            [feeds.inject]
            control_panel = "localhost:3007"
            script = "tap.js"
            [[feeds]]
            name = "bot-b"
            addr = "localhost:25569"
        "#;
        let cfg = load(feeds).unwrap();
        let connections = cfg.connections();
        assert_eq!(connections.len(), 2);
        assert!(connections[0].inject.as_ref().unwrap().script.is_absolute());
        assert!(connections[1].inject.is_none());
        for bad in [feeds.replace("bot-b", "BOT-A"), feeds.replace("survival", "../escape"), format!("[feed]\n{feeds}")] {
            assert!(load(&bad).is_err());
        }
        let cfg = load(
            r#"[feed.inject]
            control_panel = "localhost:3007"
            script = "tap.js"
        "#,
        )
        .unwrap();
        assert!(cfg.connections()[0].inject.as_ref().unwrap().script.is_absolute());
    }

    #[test]
    fn a_world_id_is_optional_and_must_be_a_plain_name() {
        assert_eq!(load("").unwrap().archive.world_id, None);
        assert_eq!(load("[archive]\nworld_id = \"my-server_2\"").unwrap().archive.world_id.as_deref(), Some("my-server_2"));
        for bad in ["", "../elsewhere", "two words", "dotted.name", &"x".repeat(49)] {
            assert!(load(&format!("[archive]\nworld_id = {bad:?}")).is_err(), "{bad:?} must be refused");
        }
    }
}
