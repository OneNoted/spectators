//! The lobby: where spectators wait while the subject is offline (or while an admin decides on them).
//! It's a little floating island in a frozen sunset; everyone there can see and bonk each other,
//! and a portal on the west rim leads back to the subject.

pub mod island;
mod structure;

use crate::hub::Hub;
use crate::protocol::ids::{item, sound};
use crate::protocol::packets as pk;
use crate::protocol::{Pkt, Text};
use crate::session::Identity;
use crate::world::{Pose, Registries};
use bytes::Bytes;
use std::f32::consts::PI;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub const SPAWN: Pose = Pose { x: 0.0, y: island::FLOOR as f64 + 1.0, z: 6.5, yaw: 180.0, pitch: 0.0, on_ground: true };
use display::Display;
mod display;
// The island is symmetric around the block corner (0, 0), so its centrepiece sits exactly there.
const NAME: Display = Display::new(1_999_000_000, (0.0, island::FLOOR as f64 + 6.6, 0.0));
const STATE: Display = Display::new(NAME.id + 1, (0.0, island::FLOOR as f64 + 6.0, 0.0));
const EYE: Display = Display::new(NAME.id + 2, (0.0, island::FLOOR as f64 + 2.4, 0.0));
const PORTAL: Display = Display::new(NAME.id + 3, (island::PORTAL_X as f64 + 0.5, island::FLOOR as f64 + 5.6, 0.0));

/// What the lobby needs to exist while the subject's world doesn't: its registries, saved to disk.
pub struct Saved {
    pub config: Vec<Bytes>,
    pub subject: String,
    pub subject_uuid: u128,
}

impl Saved {
    const MAGIC: &'static [u8; 8] = b"MCSPLOB2";
    fn path(dir: &Path) -> std::path::PathBuf {
        dir.join("lobby.bin")
    }
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = Self::path(dir).with_extension("tmp");
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        f.write_all(Self::MAGIC)?;
        f.write_all(&self.subject_uuid.to_be_bytes())?;
        for chunk in std::iter::once(self.subject.as_bytes()).chain(self.config.iter().map(|b| &b[..])) {
            f.write_all(&(chunk.len() as u32).to_be_bytes())?;
            f.write_all(chunk)?;
        }
        f.into_inner()?.sync_all()?;
        std::fs::rename(tmp, Self::path(dir))
    }
    pub fn load(dir: &Path) -> Option<Saved> {
        let mut data = Vec::new();
        std::fs::File::open(Self::path(dir)).ok()?.read_to_end(&mut data).ok()?;
        let data = Bytes::from(data);
        if data.get(..8)? != Self::MAGIC {
            return None;
        }
        let subject_uuid = u128::from_be_bytes(data.get(8..24)?.try_into().ok()?);
        let mut p = 24;
        let mut items = Vec::new();
        while p < data.len() {
            let n = u32::from_be_bytes(data.get(p..p + 4)?.try_into().ok()?) as usize;
            items.push(data.slice(p + 4..p + 4 + n));
            p += 4 + n;
        }
        let mut items = items.into_iter();
        let subject = String::from_utf8_lossy(&items.next()?).into_owned();
        Some(Saved { config: items.collect(), subject, subject_uuid })
    }
}

fn state_line(hub: &Hub) -> Text {
    if hub.feeds.len() > 1 {
        return Text::new(format!("{} of {} live", hub.feeds.iter().filter(|f| f.world_ready()).count(), hub.feeds.len())).color("aqua");
    }
    if hub.feeds[0].world_ready() {
        return Text::new("online").color("green");
    }
    let secs = hub.feeds[0].offline_since.lock().unwrap().elapsed().as_secs();
    let t = if secs < 3600 { format!("{}:{:02}", secs / 60, secs % 60) } else { format!("{}h {:02}m", secs / 3600, (secs / 60) % 60) };
    Text::empty().then(Text::new("offline ").color("gray")).then(Text::new(t).color("white"))
}

/// The label over the portal: who's on the other side, lit while they're online.
fn portal_label(hub: &Hub) -> Text {
    if hub.feeds.len() > 1 {
        return Text::new("Choose a feed · /watch").color("aqua");
    }
    let mut t = Text::empty();
    if let Some(u) = hub.feeds[0].subject_uuid() {
        t.push(Text::head(u));
        t.push(Text::new(" "));
    }
    t.then(Text::new(hub.feeds[0].subject_name()).color(if hub.feeds[0].world_ready() { "white" } else { "dark_gray" }))
}

/// Everything a client needs to enter the lobby (right after configuration). `back` is for
/// visitors who came over from the world and can go back whenever they like.
pub fn scene(hub: &Hub, who: &Identity, reg: &Registries, commands: Pkt, back: bool) -> Option<Vec<Pkt>> {
    let dimension = reg.overworld?;
    let multi = hub.feeds.len() > 1;
    let subject = if multi { "Spectator lobby".into() } else { hub.feeds[0].subject_name() };
    let mut v = vec![
        pk::login(who.entity_id, dimension, "spectators:lobby", 6, 2),
        who.tab_entry(2),
        pk::abilities(false),
        pk::set_health(20.0, 20, 5.0),
        commands,
        pk::set_time_frozen(reg.clocks, 12_650),
        pk::tab_list(
            &Text::empty().then(Text::new("\n◉ ").color("aqua")).then(Text::new("Lobby\n").color("white")),
            &if multi {
                Text::new("\n/watch to choose a feed\n").color("aqua")
            } else if back {
                Text::new("\n/world  or the portal to go back\n").color("dark_gray")
            } else {
                Text::empty().then(Text::new("\nwaiting for ").color("dark_gray")).then(Text::new(format!("{subject}\n")).color("gray"))
            },
        ),
        pk::chunk_cache_center(0, 0),
    ];
    if let Some(sections) = reg.sections {
        v.extend(island::chunks(reg.min_y, sections, reg.biome));
    }
    v.push(pk::player_position(1, SPAWN.x, SPAWN.y, SPAWN.z, SPAWN.yaw, SPAWN.pitch));
    v.push(pk::chunks_load_start());

    let mut title = Text::empty();
    if let Some(u) = hub.feeds[0].subject_uuid().filter(|_| !multi) {
        title.push(Text::head(u));
        title.push(Text::new(" "));
    }
    title.push(Text::new(subject.clone()).color("white").bold());
    v.extend(NAME.text(title, 2.2));
    v.extend(STATE.text(state_line(hub), 1.0));
    v.extend(EYE.item(item::ENDER_EYE, 1.4));
    v.extend(PORTAL.text(portal_label(hub), 1.0));
    v.push(SPAWN.sound(sound::AMETHYST_CHIME, 0.8, 1.0));
    Some(v)
}

/// Shared lobby animations (only while someone's there).
pub async fn ticker(hub: Arc<Hub>) {
    let mut tick = tokio::time::interval(Duration::from_millis(1000));
    let mut n: u64 = 0;
    loop {
        tick.tick().await;
        if hub.lobby.state().is_empty() && hub.waiting.state().is_empty() {
            continue;
        }
        n += 1;
        let a = n as f32 * PI / 2.0;
        let bob = 0.15 * (n as f32 * 0.7).sin();
        let send = |packet: Pkt| {
            hub.lobby.emit(0, packet.clone());
            hub.waiting.emit(0, packet);
        };
        send(EYE.animate(20, a, bob));
        send(STATE.caption(state_line(&hub)));
        send(PORTAL.caption(portal_label(&hub)));
    }
}
