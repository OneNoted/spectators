//! A spectator in the hub: walking into gates, and keeping the gates and the feed board on their
//! client in step with the feeds.

use super::play::{Place, Session};
use super::{can_watch, commands::SIDEBAR};
use crate::access::Standing;
use crate::lobby::{self, layout, Plaque};
use crate::protocol::ids::sound;
use crate::protocol::packets as pk;
use crate::protocol::{Pkt, Text};
use crate::space::Input;
use anyhow::Result;
use std::time::{Duration, Instant};

/// The sidebar shows at most this many lines.
const BOARD_LINES: usize = 15;

impl Session {
    /// The viewer moved: act once when they step into a gate.
    pub(super) async fn walk_hub(&mut self) -> Result<()> {
        let gate = layout::gate_at(self.hub.feeds.len(), &self.pose);
        let slot = gate.map(|g| g.slot);
        if slot == self.at_gate {
            return Ok(());
        }
        self.at_gate = slot;
        match gate {
            Some(gate) if self.warp_at.is_none() => self.enter_gate(gate).await,
            _ => Ok(()),
        }
    }

    /// Standing in a gate: off to its feed, if it's live and you're allowed.
    async fn enter_gate(&mut self, gate: layout::Gate) -> Result<()> {
        let feed = self.hub.feeds[gate.slot].clone();
        if !feed.world_ready() {
            // a dark gate is only a doorway, for anyone
            return self.hint_now(Text::new(format!("{} is offline", feed.label())).color("gray")).await;
        }
        if self.standing == Standing::Pending {
            // set them back down on the plaza, facing the middle
            let out = gate.front(2.5);
            self.go_to(out).await?;
            self.at_gate = None;
            self.input(Input::Move(out));
            self.send(&out.sound(sound::ENDERMAN_TELEPORT, 0.5, 1.2)).await?;
            return self.hint_now(Text::new("someone has to let you in first").color("gray")).await;
        }
        self.feed = feed;
        self.lingering = false;
        self.warp_at = Some(Instant::now() + Duration::from_millis(400));
        Ok(())
    }

    /// Bring the client's gates and feed board up to date with the feeds.
    pub(super) async fn refresh_hub(&mut self) -> Result<()> {
        let now = lobby::plaques(&self.hub, can_watch(self.standing));
        let mut out = Vec::new();
        let mut lit = None;
        for gate in layout::gates(now.len()) {
            let (was, new) = (&self.plaques[gate.slot], &now[gate.slot]);
            out.extend(lobby::gate_update(&gate, was, new));
            // Whoever stands in a live gate goes through. This is not only for a gate that just lit
            // up: a feed can drop and return between two looks, with someone stepping in meanwhile.
            if new.live && self.at_gate == Some(gate.slot) {
                lit = Some(gate);
            }
        }
        if self.sidebar {
            out.extend(board(&self.plaques, &now));
        }
        out.extend(self.hub_maps());
        self.plaques = now;
        self.send_all(&out).await?;
        // the gate they were waiting in has come alive around them
        match lit {
            Some(gate) if self.warp_at.is_none() => self.enter_gate(gate).await,
            _ => Ok(()),
        }
    }

    /// Bring the maps beside the gates up to date. They show where each subject is, so they are
    /// only for those who may watch.
    pub(super) fn hub_maps(&mut self) -> Vec<Pkt> {
        if !can_watch(self.standing) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for gate in layout::gates(self.hub.feeds.len()) {
            let (picture, marker) = lobby::maps::view(&self.hub.feeds[gate.slot]);
            out.extend(lobby::maps::update(&gate, &mut self.walls[gate.slot], picture, marker));
        }
        out
    }

    /// The feed board, new on the client: every feed, whether it's live and who's watching.
    pub(super) fn hub_sidebar(&self) -> Vec<Pkt> {
        let title = Text::empty().then(Text::new("◉ ").color("aqua")).then(Text::new("Feeds").color("white").bold());
        let mut out = vec![pk::objective(SIDEBAR, 0, &title), pk::display_sidebar(SIDEBAR)];
        out.extend(board(&[], &self.plaques));
        out
    }

    pub(super) fn in_hub(&self) -> bool {
        self.place == Place::Lobby
    }
}

/// The board's lines that differ from what the client shows.
fn board(was: &[Plaque], now: &[Plaque]) -> Vec<Pkt> {
    let n = now.len().min(BOARD_LINES);
    let mut out = Vec::new();
    for (i, p) in now.iter().enumerate().take(n) {
        if was.get(i) == Some(p) {
            continue;
        }
        let (dot, name) = if p.live { (Text::new("● ").color("green"), "white") } else { (Text::new("○ ").color("dark_gray"), "gray") };
        let line = Text::empty().then(dot).then(Text::new(p.name.clone()).color(name));
        let value = match (p.live, p.watchers) {
            (false, _) => Text::new("offline").color("dark_gray"),
            (true, 0) => Text::new("live").color("green"),
            (true, n) => Text::new(format!("{n} watching")).color("aqua"),
        };
        out.push(pk::score_line(&format!("feed{i}"), SIDEBAR, (n - i) as i32, &line, Some(&value)));
    }
    out
}
