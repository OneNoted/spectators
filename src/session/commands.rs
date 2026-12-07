//! Spectator commands, the admin's approval commands, the menu line and the status sidebar.

use super::play::{Camera, Place, Session};
use crate::access::Standing;
use crate::hub::Feed;
use crate::protocol::packets::{self as pk, Command};
use crate::protocol::{Pkt, Text};
use anyhow::Result;
use std::sync::Arc;

pub(super) const SIDEBAR: &str = "spectators";

use std::{future::Future, pin::Pin};

/// Who can run a command, and where it's offered.
#[derive(Clone, Copy, PartialEq)]
enum Access {
    Everyone,
    InWorld,
    InLobby,
    Admin,
}
#[derive(Clone, Copy, PartialEq)]
enum Arg {
    None,
    Feed,
    PendingPlayer,
    ApprovedPlayer,
    OnlinePlayer,
}

type Handler = for<'a> fn(&'a mut Session, &'a str) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

struct Entry {
    names: &'static [&'static str],
    access: Access,
    arg: Arg,
    help: &'static str,
    button: Option<(&'static str, &'static str)>,
    run: Handler,
}

macro_rules! command {
    ([$($name:literal),+], $access:ident, $arg:ident, $help:literal, $button:expr, |$s:ident,$a:pat_param| $body:expr) => {
        Entry { names:&[$($name),+],access:Access::$access,arg:Arg::$arg,help:$help,button:$button,
            run: |$s,$a| Box::pin(async move { $body }) }
    };
}

const COMMANDS: &[Entry] = &[
    command!(
        ["follow", "pov"],
        InWorld,
        None,
        "See through their eyes (/follow). Sneak to stop.",
        Some(("ender_eye", "Follow")),
        |s, _| s.set_camera(Camera::Subject).await
    ),
    command!(["free", "fly"], InWorld, None, "Fly around on your own (/free).", Some(("feather", "Free cam")), |s, _| s
        .release_camera()
        .await),
    command!(["here", "goto", "tp"], InWorld, Feed, "Jump to right behind them (/here).", Some(("compass_00", "Go to")), |s, name| s
        .here(name)
        .await),
    command!(["inv", "inventory"], InWorld, Feed, "What they're carrying (/inv).", Some(("bundle", "Inventory")), |s, name| s
        .inventory(name)
        .await),
    command!(["hop", "next", "switch"], InWorld, Feed, "Switch to another subject, keeping your view.", None, |s, name| s.hop(name).await),
    command!(["status", "sidebar"], Everyone, None, "Show or hide the sidebar (/status).", Some(("map", "Sidebar")), |s, _| s
        .toggle_sidebar()
        .await),
    command!(["menu", "help"], Everyone, None, "Show available commands.", None, |s, _| s.show_menu().await),
    command!(["watch"], Everyone, Feed, "List feeds or choose one to watch.", None, |s, name| s.watch(name).await),
    command!(["lobby"], InWorld, None, "Hang out on the island; /world brings you back.", None, |s, _| {
        s.lingering = true;
        s.warp().await
    }),
    command!(["world", "back", "join"], InLobby, None, "Back to the subject.", None, |s, _| s.leave_lobby().await),
    command!(["approve"], Admin, PendingPlayer, "Approve a waiting player.", None, |s, name| {
        let result = s.hub.decide(name, true, &s.who.name);
        s.reply(result).await
    }),
    command!(["deny"], Admin, PendingPlayer, "Turn away a waiting player.", None, |s, name| {
        let result = s.hub.decide(name, false, &s.who.name);
        s.reply(result).await
    }),
    command!(["revoke"], Admin, ApprovedPlayer, "Revoke spectator access.", None, |s, name| {
        let result = s.hub.revoke(name);
        s.reply(result).await
    }),
    command!(["kick"], Admin, OnlinePlayer, "Disconnect a spectator.", None, |s, name| {
        s.hub.kick(name, "You were kicked from the spectator cam.");
        s.reply(Ok(format!("kicked {name}"))).await
    }),
    command!(["pending"], Admin, None, "List waiting players.", None, |s, _| s.show_pending().await),
];

impl Entry {
    fn available(&self, standing: Standing) -> bool {
        self.access != Access::Admin || standing == Standing::Admin
    }
    /// Whether it's suggested (and shown in the menu) where you are now.
    fn offered(&self, standing: Standing, place: Place) -> bool {
        self.available(standing)
            && match self.access {
                Access::InWorld => place == Place::World,
                Access::InLobby => place == Place::Lobby,
                _ => true,
            }
    }
    fn find(name: &str, standing: Standing) -> Option<&'static Entry> {
        COMMANDS.iter().find(|e| e.available(standing) && e.names.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }
    fn usage(&self) -> String {
        format!(
            "/{}{}",
            self.names[0],
            match self.arg {
                Arg::None => "",
                Arg::Feed => " [feed]",
                _ => " <player>",
            }
        )
    }
    /// What its button in the menu runs.
    fn click(&self) -> String {
        format!("/{}", self.names[0])
    }
}

/// An icon followed by a label, clickable.
fn button(icon: &str, label: &str, command: &str, hover: &str) -> Text {
    let mut t = Text::empty();
    if let Some(i) = Text::item(icon) {
        t.push(i);
        t.push(Text::new(" "));
    }
    t.then(Text::new(label.to_string()).color("aqua")).on_click(command).on_hover(Text::new(hover.to_string()).color("gray"))
}

/// A clickable way back to the subject.
pub fn back_button(name: &str) -> Text {
    button("ender_pearl", &format!("Back to {name}"), "/world", "or hop through the portal")
}

/// A feed came online while you were in the hub.
pub fn live_note(name: &str) -> Text {
    Text::empty()
        .then(Text::new("● ").color("green"))
        .then(Text::new(name.to_string()).color("white"))
        .then(Text::new(" is live   ").color("gray"))
        .then(button("ender_pearl", "Watch", &format!("/watch {name}"), "or walk through its portal"))
}

/// Another subject turned up in the world being watched.
pub fn company_note(name: &str, uuid: u128) -> Text {
    Text::empty()
        .then(Text::head(uuid))
        .then(Text::new(format!(" {name}")).color("white"))
        .then(Text::new(" is in this world too   ").color("gray"))
        .then(button("compass_00", "Go to", &format!("/here {name}"), "Fly over to them; you keep watching the same subject."))
        .then(Text::new("   "))
        .then(button("ender_pearl", "Hop", &format!("/hop {name}"), "Watch them instead (or punch them)."))
}

/// The controls, on one line. `hop` names the subject a hop would take you to.
pub fn menu(name: &str, uuid: u128, standing: Standing, place: Place, hop: Option<String>) -> Text {
    let mut line = Text::empty().then(Text::head(uuid)).then(Text::new(format!(" {name}")).color("white"));
    for entry in COMMANDS.iter().filter(|e| e.offered(standing, place)) {
        if let Some((icon, label)) = entry.button {
            line.push(Text::new("   "));
            line.push(button(icon, label, &entry.click(), entry.help));
        }
    }
    if let Some(next) = hop.filter(|_| place == Place::World) {
        line.push(Text::new("   "));
        line.push(button("ender_pearl", &format!("Hop to {next}"), "/hop", "Watch them instead (/hop), keeping your view."));
    }
    line
}

/// What an admin sees when someone asks to watch.
pub fn access_prompt(name: &str) -> Text {
    let choice = |icon: &str, label: &str, color: &'static str, cmd: String| {
        Text::empty().then(Text::gui(icon)).then(Text::new(format!(" {label}")).color(color)).on_click(&cmd)
    };
    Text::empty()
        .then(Text::new(name.to_string()).color("white"))
        .then(Text::new(" wants to watch   ").color("gray"))
        .then(choice("pending_invite/accept", "Let in", "green", format!("/approve {name}")))
        .then(Text::new("   "))
        .then(choice("pending_invite/reject", "Turn away", "red", format!("/deny {name}")))
}

fn dimension_label(dim: &str) -> (Text, String) {
    let (icon, label) = match dim.trim_start_matches("minecraft:") {
        "overworld" => ("grass_block_side", "Overworld".to_string()),
        "the_nether" => ("netherrack", "The Nether".to_string()),
        "the_end" => ("end_stone", "The End".to_string()),
        other => ("stone", other.replace('_', " ")),
    };
    (Text::block(icon), label)
}

fn ping_icon(ms: i64) -> Text {
    let bars = match ms {
        ..150 => 5,
        150..300 => 4,
        300..600 => 3,
        600..1000 => 2,
        _ => 1,
    };
    Text::gui(&format!("icon/ping_{bars}"))
}

impl Session {
    /// What the client autocompletes (and trusts in clickable chat) at `place`.
    pub(super) fn command_tree(&self, place: Place) -> Pkt {
        let commands = COMMANDS
            .iter()
            .filter(|e| e.offered(self.standing, place))
            .flat_map(|e| {
                e.names.iter().map(|name| Command {
                    name,
                    argument: match e.arg {
                        Arg::None => None,
                        Arg::Feed => Some("feed"),
                        _ => Some("player"),
                    },
                    executable: matches!(e.arg, Arg::None | Arg::Feed),
                })
            })
            .collect::<Vec<_>>();
        pk::commands(&commands)
    }
    async fn show_menu(&mut self) -> Result<()> {
        let hop = self.next_feed().map(|f| f.label());
        let mut line = menu(&self.subject_name(), self.feed.subject_uuid().unwrap_or(0), self.standing, self.place, hop);
        for e in COMMANDS.iter().filter(|e| e.button.is_none() && e.offered(self.standing, self.place)) {
            line.push(Text::new(format!("\n{}  ", e.usage())).color("aqua"));
            line.push(Text::new(e.help).color("gray"));
        }
        self.say(line).await
    }
    pub(super) async fn command(&mut self, line: &str) -> Result<()> {
        let mut words = line.split_whitespace();
        let Some(e) = Entry::find(words.next().unwrap_or(""), self.standing) else {
            return self
                .say(
                    Text::empty()
                        .then(Text::new("unknown command  ").color("gray"))
                        .then(Text::new("/menu").color("aqua").on_click("/menu")),
                )
                .await;
        };
        match e.access {
            Access::InWorld if self.place != Place::World => return self.not_in_world().await,
            Access::InLobby if self.place != Place::Lobby => return Ok(()),
            _ => {}
        }
        let arg = words.next().unwrap_or("");
        if !matches!(e.arg, Arg::None | Arg::Feed) && arg.is_empty() {
            return self.say(Text::new(e.usage()).color("gray")).await;
        }
        (e.run)(self, arg).await
    }
    async fn reply(&mut self, result: Result<String>) -> Result<()> {
        let line = match result {
            Ok(msg) => Text::new(msg).color("gray"),
            Err(e) => Text::new(e.to_string()).color("red"),
        };
        self.say(line).await
    }

    pub(super) async fn show_pending(&mut self) -> Result<()> {
        let pending = self.hub.pending();
        if pending.is_empty() {
            return Ok(());
        }
        for name in pending {
            self.say(access_prompt(&name)).await?;
        }
        Ok(())
    }

    /// Complete `/approve <player>` and friends.
    pub(super) async fn suggest(&mut self, id: i32, text: &str) -> Result<()> {
        let line = text.trim_start_matches('/');
        let Some((cmd, partial)) = line.split_once(' ') else { return Ok(()) };
        let Some(e) = Entry::find(cmd, self.standing) else { return Ok(()) };
        let candidates = match e.arg {
            Arg::PendingPlayer => self.hub.pending(),
            Arg::ApprovedPlayer => self.hub.access.approved().into_iter().map(|a| a.name).collect(),
            Arg::OnlinePlayer => self.hub.watching(),
            Arg::Feed => self.hub.feeds.iter().map(|f| f.label()).collect(),
            Arg::None => return Ok(()),
        };
        let prefix = partial.to_lowercase();
        let matches: Vec<_> = candidates.into_iter().filter(|n| n.to_lowercase().starts_with(&prefix)).collect();
        let start = text.len() - partial.len();
        self.send(&pk::command_suggestions(id, start as i32, partial.len() as i32, &matches)).await
    }

    pub(super) fn picker(&self) -> Text {
        let title = if self.in_hub() { "Walk through a portal, or choose a feed" } else { "Choose a feed" };
        let mut line = Text::new(title).color("white");
        for feed in &self.hub.feeds {
            let name = feed.label();
            let entry = if feed.world_ready() {
                Text::new(format!("\n{name}  ·  live")).color("green").on_click(&format!("/watch {name}"))
            } else {
                Text::new(format!("\n{name}  ·  offline")).color("gray")
            };
            line.push(entry);
        }
        line
    }

    async fn watch(&mut self, name: &str) -> Result<()> {
        if self.standing == Standing::Pending {
            return self.say(Text::new("Someone has to let you in first.").color("gray")).await;
        }
        let Some(feed) = self.hub.feeds.iter().find(|f| f.label().eq_ignore_ascii_case(name)).cloned() else {
            return self.say(self.picker()).await;
        };
        let following = self.view.as_ref().is_some_and(|v| v.camera == Camera::Subject);
        self.switch_to(feed, following).await
    }
    /// Go and watch another feed, straight from where you are.
    pub(super) async fn switch_to(&mut self, feed: Arc<Feed>, following: bool) -> Result<()> {
        if !feed.world_ready() {
            return self.say(Text::new(format!("{} is offline.", feed.label())).color("gray")).await;
        }
        if self.place == Place::World && self.feed.id == feed.id {
            return Ok(());
        }
        self.warp().await?; // leave the old feed's watcher space before changing the selection
        self.came_from = None;
        self.feed = feed;
        self.lingering = false;
        self.arrive_following = following;
        Ok(())
    }
    /// The live feed after the watched one, in the order they are configured.
    pub(super) fn next_feed(&self) -> Option<Arc<Feed>> {
        let feeds = &self.hub.feeds;
        (1..feeds.len()).map(|step| &feeds[(self.feed.id + step) % feeds.len()]).find(|f| f.world_ready()).cloned()
    }
    fn feed_named(&self, name: &str) -> Option<Arc<Feed>> {
        self.hub.feeds.iter().find(|f| f.label().eq_ignore_ascii_case(name)).cloned()
    }
    /// `/hop`: watch the next subject (or the named one) instead, with the view you have now.
    async fn hop(&mut self, name: &str) -> Result<()> {
        let target = if name.is_empty() { self.next_feed() } else { self.feed_named(name) };
        match target {
            Some(feed) => {
                let following = self.view.as_ref().is_some_and(|v| v.camera == Camera::Subject);
                self.switch_to(feed, following).await
            }
            None if name.is_empty() => self.say(Text::new("Nobody else is live right now.").color("gray")).await,
            None => self.say(self.picker()).await,
        }
    }
    /// `/here`: jump to right behind the watched subject, or behind another one in this world.
    async fn here(&mut self, name: &str) -> Result<()> {
        if name.is_empty() || self.feed.label().eq_ignore_ascii_case(name) {
            self.set_camera(Camera::Me).await?;
            return self.go_to_subject().await;
        }
        if let Some(pose) = self.companion_named(name).and_then(Self::companion_pose) {
            self.set_camera(Camera::Me).await?;
            return self.go_to(pose.behind()).await;
        }
        match self.feed_named(name).filter(|f| f.world_ready()) {
            Some(feed) => {
                let name = feed.label();
                let line = Text::empty().then(Text::new(format!("{name} is somewhere else.   ")).color("gray")).then(button(
                    "ender_pearl",
                    "Hop",
                    &format!("/hop {name}"),
                    "Watch them instead.",
                ));
                self.say(line).await
            }
            None => self.say(self.picker()).await,
        }
    }
    /// `/inv`: what the watched subject is carrying, or any other live one.
    async fn inventory(&mut self, name: &str) -> Result<()> {
        let feed = if name.is_empty() { Some(self.feed.clone()) } else { self.feed_named(name) };
        match feed {
            Some(feed) if feed.world_ready() => self.open_inventory(&feed).await,
            Some(feed) => self.say(Text::new(format!("{} is offline.", feed.label())).color("gray")).await,
            None => self.say(self.picker()).await,
        }
    }

    /// `/world`, the portal, or the back button: leave the island for the subject's world.
    pub(super) async fn leave_lobby(&mut self) -> Result<()> {
        if self.standing == Standing::Pending {
            return self.say(Text::new("Someone has to let you in first.").color("gray")).await;
        }
        if self.hub.feeds.len() > 1 {
            return self.say(self.picker()).await;
        }
        if !self.feed.world_ready() {
            return self.offline_note().await;
        }
        self.lingering = false;
        self.warp().await
    }
    async fn not_in_world(&mut self) -> Result<()> {
        if self.hub.feeds.len() > 1 && self.standing != Standing::Pending {
            return self.say(self.picker()).await;
        }
        if self.standing != Standing::Pending && self.feed.world_ready() {
            let line = Text::empty().then(Text::new("You're on the island.  ").color("gray")).then(back_button(&self.subject_name()));
            return self.say(line).await;
        }
        self.offline_note().await
    }
    pub(super) async fn offline_note(&mut self) -> Result<()> {
        let name = self.subject_name();
        let why = if self.standing == Standing::Pending { " (and someone has to let you in first)" } else { "" };
        self.say(Text::empty().then(Text::new(name).color("white")).then(Text::new(format!(" isn't here right now{why}.")).color("gray")))
            .await
    }

    // ------------------------------------------------------------ sidebar

    async fn toggle_sidebar(&mut self) -> Result<()> {
        self.sidebar = !self.sidebar;
        if self.sidebar {
            let p = if self.in_hub() { self.hub_sidebar() } else { self.sidebar_packets(true) };
            self.send_all(&p).await
        } else {
            self.send_all(&[pk::display_sidebar(""), pk::objective(SIDEBAR, 1, &Text::empty())]).await
        }
    }

    /// Status lines with icons: vitals, position, dimension, held item, ping.
    pub(super) fn sidebar_packets(&self, create: bool) -> Vec<Pkt> {
        let (subject, status) = {
            let w = self.feed.world.state();
            (w.subject.clone(), w.status.clone())
        };
        let mut out = Vec::new();
        if create {
            let mut title = Text::empty();
            if let Some(s) = &subject {
                title.push(Text::head(s.uuid));
                title.push(Text::new(format!(" {}", s.username)).color("white").bold());
            }
            out.push(pk::objective(SIDEBAR, 0, &title));
            out.push(pk::display_sidebar(SIDEBAR));
        }
        let Some(s) = status else { return out };
        let value = |v: String| Text::new(v).color("white");
        let row = |icon: Text, label: String| Text::empty().then(icon).then(value(format!(" {label}")));
        let mut lines = vec![
            Text::empty()
                .then(Text::gui("hud/heart/full"))
                .then(value(format!(" {:.0}   ", s.health.max(0.0))))
                .then(Text::gui("hud/food_full"))
                .then(value(format!(" {}", s.food))),
            row(Text::item("compass_00").unwrap_or_default(), format!("{:.0}, {:.0}, {:.0}", s.x.floor(), s.y.floor(), s.z.floor())),
        ];
        let (dim_icon, dim) = dimension_label(&s.dimension);
        lines.push(row(dim_icon, dim));
        let mut held = Text::empty();
        match (&s.held, s.held_id.as_deref().and_then(Text::item)) {
            (Some(name), Some(icon)) => held = held.then(icon).then(value(format!(" {name}"))),
            (Some(name), None) => held = held.then(Text::new("✋ ").color("gray")).then(value(name.clone())),
            (None, _) => held = held.then(Text::new("✋ ").color("gray")).then(Text::new("empty hand").color("gray")),
        }
        lines.push(held);
        if let Some(ms) = s.ping {
            lines.push(row(ping_icon(ms), format!("{ms} ms")));
        }
        let n = lines.len() as i32;
        for (i, line) in lines.iter().enumerate() {
            out.push(pk::score_line(&format!("line{i}"), SIDEBAR, n - i as i32, line, None));
        }
        out
    }
}
