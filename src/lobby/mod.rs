//! The lobby: the hub spectators arrive in, and where they wait while a subject is offline (or
//! while an admin decides on them). It's a floating island in a frozen sunset with a gate for
//! every feed: a lit gate takes you to its feed, and the label over it says who is on the other
//! side, how many are watching and what they're up to. Everyone there can see and bonk each other.
//!
//! Beside each gate hangs a live map of where its subject is ([`maps`]).
//!
//! [`layout`] holds every position; `sketch.txt` shows the result from above.

pub mod island;
pub mod layout;
pub mod maps;
mod structure;

use crate::hub::Hub;
use crate::protocol::ids::{item, sound};
use crate::protocol::packets as pk;
use crate::protocol::{Pkt, Text};
use crate::session::Identity;
use crate::world::{Pose, Registries, Status};
use bytes::Bytes;
use layout::{Gate, FLOOR};
use std::f32::consts::PI;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use display::Display;
pub use layout::SPAWN;
mod display;
// The island is symmetric around the block corner (0, 0), so its centrepiece sits exactly there.
const NAME: Display = Display::new(1_999_000_000, (0.0, FLOOR as f64 + 6.6, 0.0));
const STATE: Display = Display::new(NAME.id + 1, (0.0, FLOOR as f64 + 6.0, 0.0));
// High enough that, from the landing spot, the gate straight ahead and its label show underneath.
const EYE: Display = Display::new(NAME.id + 2, (0.0, FLOOR as f64 + 4.4, 0.0));
/// The label over a gate.
fn gate_label(gate: &Gate) -> Display {
    Display::new(NAME.id + 100 + gate.slot as i32, gate.label())
}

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

/// What a gate says about its feed. A session keeps the ones its client is showing and sends
/// only what changed (see `Session::refresh_hub`), so a viewer's hub never depends on having
/// caught a broadcast.
#[derive(Clone, Debug, PartialEq)]
pub struct Plaque {
    pub name: String,
    pub head: Option<u128>,
    pub live: bool,
    pub watchers: usize,
    /// What the subject is up to, when its tap says so (or what its status lets us say).
    pub doing: Option<String>,
    /// How long it has been offline, in words.
    pub since: String,
}

/// Every feed's plaque, in feed order. Without `detail` (for someone who hasn't been let in yet)
/// they say who is behind each gate and whether they're online, and nothing more.
pub fn plaques(hub: &Hub, detail: bool) -> Vec<Plaque> {
    hub.feeds
        .iter()
        .map(|feed| {
            // The world's lock is not reentrant, and `label` and `subject_uuid` take it themselves.
            let (live, doing, subject) = {
                let w = feed.world.state();
                (w.ready, w.status.as_ref().filter(|_| w.ready && detail).and_then(doing), w.subject.as_ref().map(|s| s.uuid))
            };
            let since = match feed.offline_since.lock().unwrap().elapsed().as_secs() {
                _ if live => String::new(),
                ..60 => "just now".to_string(),
                secs @ 60..3600 => format!("for {} min", secs / 60),
                secs @ 3600..172_800 => format!("for {} h", secs / 3600),
                secs => format!("for {} days", secs / 86_400),
            };
            Plaque {
                name: feed.label(),
                // The face the cam remembers from last time belongs to the only feed there was.
                head: subject.or_else(|| feed.subject_uuid().filter(|_| hub.feeds.len() == 1)),
                live,
                watchers: if live && detail { feed.watchers.state().len() } else { 0 },
                doing,
                since,
            }
        })
        .collect()
}

/// What the subject is up to: its tap's own word for it, or else where it is.
fn doing(s: &Status) -> Option<String> {
    if s.doing.is_some() {
        return s.doing.clone();
    }
    Some(match s.dimension.trim_start_matches("minecraft:") {
        "" => return None,
        "overworld" => "in the Overworld".to_string(),
        "the_nether" => "in the Nether".to_string(),
        "the_end" => "in the End".to_string(),
        other => format!("in {}", other.replace('_', " ")),
    })
}

impl Plaque {
    /// The label over the gate: a name, then a line of state, then what they're doing.
    pub fn label(&self) -> Text {
        let mut t = Text::empty();
        if let Some(u) = self.head {
            t.push(Text::head(u));
            t.push(Text::new(" "));
        }
        t.push(Text::new(self.name.clone()).color(if self.live { "white" } else { "gray" }).bold());
        if !self.live {
            return t.then(Text::new(format!("\n○ offline {}", self.since)).color("dark_gray"));
        }
        t.push(Text::new("\n● live").color("green"));
        if self.watchers > 0 {
            t.push(Text::new(format!("  ·  {} watching", self.watchers)).color("gray"));
        }
        if let Some(doing) = &self.doing {
            t.push(Text::new(format!("\n{doing}")).color("aqua"));
        }
        t
    }
}

/// What a client needs to bring one gate up to date: `was` is what it shows now.
pub fn gate_update(gate: &Gate, was: &Plaque, now: &Plaque) -> Vec<Pkt> {
    let mut out = Vec::new();
    if was.live != now.live {
        let block = island::sheet_block(gate, now.live);
        out.extend(gate.sheet().map(|(x, y, z)| pk::block_update(x, y, z, block)));
        let (x, y, z) = gate.label();
        let (cue, pitch) = if now.live { (sound::AMETHYST_CHIME, 1.0) } else { (sound::BEACON_DEACTIVATE, 0.8) };
        out.push(pk::sound(cue, x, y - 3.0, z, 1.0, pitch));
    }
    if was != now {
        out.push(gate_label(gate).caption(now.label()));
    }
    out
}

/// Everything a client needs to enter the lobby (right after configuration), landing at `at`
/// with the gates as `plaques` describes them. `back` is for visitors who came over from the
/// world and can go back whenever they like.
pub fn scene(hub: &Hub, who: &Identity, reg: &Registries, commands: Pkt, back: bool, at: Pose, plaques: &[Plaque]) -> Option<Vec<Pkt>> {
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
                Text::new("\nwalk through a portal, or /watch\n").color("aqua")
            } else if back {
                Text::new("\n/world  or the portal to go back\n").color("dark_gray")
            } else {
                Text::empty().then(Text::new("\nwaiting for ").color("dark_gray")).then(Text::new(format!("{subject}\n")).color("gray"))
            },
        ),
        pk::chunk_cache_center(0, 0),
    ];
    let gates = layout::gates(plaques.len());
    if let Some(sections) = reg.sections {
        let live: Vec<bool> = plaques.iter().map(|p| p.live).collect();
        v.extend(island::chunks(reg.min_y, sections, reg.biome, &live));
    }
    v.push(pk::player_position(1, at.x, at.y, at.z, at.yaw, at.pitch));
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
    for gate in &gates {
        v.extend(gate_label(gate).text(plaques[gate.slot].label(), 1.0));
    }
    v.push(at.sound(sound::AMETHYST_CHIME, 0.8, 1.0));
    Some(v)
}

/// The lobby's own life: its animations, and the maps beside the gates.
pub async fn ticker(hub: Arc<Hub>) {
    tokio::join!(animate(hub.clone()), maps::painter(hub));
}

/// Shared lobby animations (only while someone's there). The gates are each session's own business.
async fn animate(hub: Arc<Hub>) {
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
    }
}
