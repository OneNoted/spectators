//! One world, several subjects. While another feed's subject is in the same world and dimension as
//! the one being watched, its spectators see that subject too, and the terrain it has loaded is as
//! live for them as their own subject's. The entities around it stay with its own feed: `/hop`
//! goes there.

use super::play::{Session, View};
use crate::hub::{Feed, WorldEvent};
use crate::protocol::packets::{self as pk, waypoint};
use crate::protocol::Pkt;
use crate::world::{Pose, Subject};
use anyhow::Result;
use bytes::Bytes;
use std::sync::Arc;
use std::task::Poll;
use tokio::sync::{broadcast, mpsc};

/// A companion's marker colour on the locator bar (the watched subject's is aqua).
const MARKER_COLOR: u32 = 0xFFAA00;
/// How far a spectator may fall behind a companion before starting over with it.
const BACKLOG: usize = 8192;

/// Another feed's subject in the world being watched.
pub(super) struct Companion {
    pub feed: Arc<Feed>,
    pub subject: Subject,
    /// The feed session it was taken in from: a new one starts over.
    generation: u64,
    events: mpsc::Receiver<WorldEvent>,
    _relay: Relay,
    /// Its player on this client is ours, placed from its own feed: the watched subject doesn't
    /// see it right now.
    stand_in: bool,
    /// Where our mark for it is on the locator bar, if the server doesn't show one itself.
    marker: Option<(i32, i32, i32)>,
}

/// The task passing a companion's events on. It ends with the companion.
struct Relay(tokio::task::JoinHandle<()>);
impl Drop for Relay {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Pass on what a companion's feed says about its terrain and about the subject itself. The rest
/// of that feed (the entities around it, its sounds, its chat) belongs to its own spectators. When
/// the spectator can't keep up the channel closes, and they start over with this companion.
fn relay(mut events: broadcast::Receiver<WorldEvent>) -> (mpsc::Receiver<WorldEvent>, Relay) {
    let (tx, rx) = mpsc::channel(BACKLOG);
    let task = tokio::spawn(async move {
        while let Ok(e) = events.recv().await {
            let ours = matches!(
                e,
                WorldEvent::Chunk(..)
                    | WorldEvent::Patch(..)
                    | WorldEvent::Forgot(..)
                    | WorldEvent::Respawned { .. }
                    | WorldEvent::Subject(_)
                    | WorldEvent::Inventory
            );
            if ours && tx.try_send(e).is_err() {
                break;
            }
        }
    });
    (rx, Relay(task))
}

/// What a spectator in a world hears next.
pub(super) enum Heard {
    Feed(Result<WorldEvent, broadcast::error::RecvError>),
    /// From the companion at this index; `None` when its events ended.
    Companion(usize, Option<WorldEvent>),
}

pub(super) async fn next_world_event(view: &mut Option<View>) -> Heard {
    let Some(View { events, companions, .. }) = view else { return std::future::pending().await };
    let companion = std::future::poll_fn(|cx| {
        for (i, c) in companions.iter_mut().enumerate() {
            if let Poll::Ready(e) = c.events.poll_recv(cx) {
                return Poll::Ready((i, e));
            }
        }
        Poll::Pending
    });
    tokio::select! {
        biased;
        e = events.recv() => Heard::Feed(e),
        (i, e) = companion => Heard::Companion(i, e),
    }
}

/// The feeds whose terrain a view shows: the watched one first.
pub(super) fn terrain_feeds(feed: &Arc<Feed>, view: Option<&View>) -> Vec<Arc<Feed>> {
    std::iter::once(feed.clone()).chain(view.into_iter().flat_map(|v| v.companions.iter().map(|c| c.feed.clone()))).collect()
}

/// Whether any of these feeds' subjects has the chunk loaded, in this world and dimension.
pub(super) fn live_in_any(feeds: &[Arc<Feed>], world: &str, dimension: &str, x: i32, z: i32) -> bool {
    feeds.iter().any(|f| {
        let w = f.world.state();
        w.is_in(world, dimension) && w.terrain.has_live(dimension, x, z)
    })
}

impl Session {
    /// The live chunk at a position, from whichever subject has it loaded.
    pub(super) fn live_chunk(&self, x: i32, z: i32) -> Option<(Bytes, Vec<Pkt>)> {
        let (world, dimension) = self.feed.world.state().whereabouts()?;
        terrain_feeds(&self.feed, self.view.as_ref()).iter().find_map(|f| {
            let mut w = f.world.state();
            w.is_in(&world, &dimension).then(|| w.terrain.get(&dimension, x, z)).flatten()
        })
    }
    fn watched_has_live(&self, x: i32, z: i32) -> bool {
        let w = self.feed.world.state();
        w.terrain.has_live(&w.dimension, x, z)
    }

    pub(super) fn companion_named(&self, name: &str) -> Option<&Companion> {
        self.view.as_ref()?.companions.iter().find(|c| c.feed.label().eq_ignore_ascii_case(name))
    }
    pub(super) fn companion_with_entity(&self, entity: i32) -> Option<&Companion> {
        self.view.as_ref()?.companions.iter().find(|c| c.subject.entity_id == entity)
    }
    pub(super) fn companion_with_uuid(&self, uuid: u128) -> Option<&Companion> {
        self.view.as_ref()?.companions.iter().find(|c| c.subject.uuid == uuid)
    }

    /// Keep up with who shares this world: let go of the subjects that left it (or went offline,
    /// or started a new session), and take in the ones that arrived.
    pub(super) async fn refresh_companions(&mut self) -> Result<()> {
        if self.view.is_none() || self.hub.feeds.len() < 2 {
            return Ok(());
        }
        let Some((world, dimension)) = self.feed.world.state().whereabouts() else { return Ok(()) };
        let mut i = 0;
        while let Some(c) = self.view.as_ref().and_then(|v| v.companions.get(i)) {
            let at = {
                let w = c.feed.world.state();
                (w.is_in(&world, &dimension) && w.generation == c.generation).then(|| w.pose.map(|p| p.block()))
            };
            match at {
                None => self.detach(i).await?,
                Some(at) => {
                    if let (Some(at), Some(was), uuid) = (at, c.marker, c.subject.uuid) {
                        if at != was {
                            self.view.as_mut().expect("in a world").companions[i].marker = Some(at);
                            self.send(&pk::waypoint(waypoint::UPDATE, uuid, None, Some(at))).await?;
                        }
                    }
                    i += 1;
                }
            }
        }
        for feed in self.hub.feeds.clone() {
            let known = feed.id == self.feed.id || self.view.as_ref().is_some_and(|v| v.companions.iter().any(|c| c.feed.id == feed.id));
            if !known {
                self.attach(feed, &world, &dimension).await?;
            }
        }
        Ok(())
    }

    async fn attach(&mut self, feed: Arc<Feed>, world: &str, dimension: &str) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        let (subject, generation, events, player, at) = {
            let w = feed.world.state();
            let Some(subject) = w.subject.clone().filter(|_| w.is_in(world, dimension)) else { return Ok(()) };
            // the same player through a second tap is no company
            if subject.uuid == view.subject.uuid || subject.entity_id == view.subject.entity_id {
                return Ok(());
            }
            // Subscribed under the lock its feed broadcasts under: every change to a chunk that is
            // read from here on is either in the chunk already or still to come.
            let events = feed.world.events.subscribe();
            // What this client shows from the archive and this subject has loaded is sent again,
            // live: the next terrain tick finds it missing.
            let stale: Vec<_> = view.stored.keys().copied().filter(|&(x, z)| w.terrain.has_live(dimension, x, z)).collect();
            for pos in stale {
                view.stored.remove(&pos);
                view.loaded.remove(&pos);
                view.held.remove(&pos);
            }
            let player = w.pose.map(|p| w.subject_entity(p, &subject));
            (subject, w.generation, events, player, w.pose.map(|p| p.block()))
        };
        let (events, _relay) = relay(events);
        let stand_in = !view.entities.contains(&subject.entity_id) && player.is_some();
        let marker = at.filter(|_| !self.feed.world.state().tracks_waypoint(subject.uuid));
        let news = view.met.insert(feed.id).then(|| feed.label());
        view.companions.push(Companion { feed, subject: subject.clone(), generation, events, _relay, stand_in, marker });
        if stand_in {
            self.send_all(&player.unwrap_or_default()).await?;
        }
        if let Some(at) = marker {
            self.send(&pk::waypoint(waypoint::TRACK, subject.uuid, Some(MARKER_COLOR), Some(at))).await?;
        }
        if let Some(name) = news {
            self.say(super::commands::company_note(&name, subject.uuid)).await?;
        }
        Ok(())
    }

    /// Let a companion go: its player and its mark leave the client, and the chunks only it had
    /// loaded are as fresh as the archive from here on.
    async fn detach(&mut self, i: usize) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        let c = view.companions.remove(i);
        if c.stand_in {
            self.send(&pk::remove_entities(&[c.subject.entity_id])).await?;
        }
        if c.marker.is_some() {
            self.send(&pk::waypoint(waypoint::UNTRACK, c.subject.uuid, None, None)).await?;
        }
        self.settle_chunks();
        Ok(())
    }
    /// The watched subject respawned: the client's terrain is gone, and with a new dimension its
    /// entities too. Whoever still shares the world is taken in again on the next refresh.
    pub(super) async fn drop_companions(&mut self, entities_gone: bool) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        for c in std::mem::take(&mut view.companions) {
            if c.stand_in && !entities_gone {
                self.send(&pk::remove_entities(&[c.subject.entity_id])).await?;
            }
            if c.marker.is_some() {
                self.send(&pk::waypoint(waypoint::UNTRACK, c.subject.uuid, None, None)).await?;
            }
        }
        Ok(())
    }
    /// Loaded chunks that no subject has loaded any more came from the archive, as of now.
    fn settle_chunks(&mut self) {
        let place = self.feed.world.state().whereabouts();
        let feeds = terrain_feeds(&self.feed, self.view.as_ref());
        let Some(view) = self.view.as_mut() else { return };
        let mut orphans: Vec<_> = view.loaded.iter().copied().filter(|pos| !view.stored.contains_key(pos)).collect();
        if let Some((world, dimension)) = place {
            for feed in &feeds {
                let w = feed.world.state();
                if w.is_in(&world, &dimension) {
                    orphans.retain(|&(x, z)| !w.terrain.has_live(&dimension, x, z));
                }
            }
        }
        let now = crate::terrain::now();
        view.stored.extend(orphans.into_iter().map(|pos| (pos, now)));
    }

    /// A subject unloaded a chunk this client shows. If nobody has it loaded now it is archived
    /// terrain from here on. If the watched subject let go of it and a companion still has it, it
    /// is sent again: the companion's updates for it were left out while the watched subject's
    /// feed was the one telling.
    pub(super) async fn chunk_forgotten(&mut self, x: i32, z: i32, by_watched: bool) -> Result<()> {
        if self.view.as_ref().is_none_or(|v| !v.loaded.contains(&(x, z))) {
            return Ok(());
        }
        let place = self.feed.world.state().whereabouts();
        let feeds = terrain_feeds(&self.feed, self.view.as_ref());
        let live = place.is_some_and(|(world, dimension)| live_in_any(&feeds, &world, &dimension, x, z));
        if !live {
            self.view.as_mut().expect("checked above").stored.insert((x, z), crate::terrain::now());
        } else if by_watched {
            self.reload_chunk(x, z).await?;
        }
        Ok(())
    }

    pub(super) async fn on_companion_event(&mut self, i: usize, e: Option<WorldEvent>) -> Result<()> {
        match e {
            // It fell behind, or its subject respawned: start over with it on the next refresh.
            None | Some(WorldEvent::Respawned { .. }) => self.detach(i).await?,
            // Where the watched subject has the chunk too, its feed is the one telling: the same
            // change from two feeds would be applied twice, the second time out of order.
            Some(WorldEvent::Chunk(x, z)) => {
                if !self.watched_has_live(x, z) {
                    self.reload_chunk(x, z).await?;
                }
            }
            Some(WorldEvent::Patch(x, z, p)) => {
                if !self.watched_has_live(x, z) {
                    self.chunk_patched(x, z, p).await?;
                }
            }
            Some(WorldEvent::Forgot(x, z)) => self.chunk_forgotten(x, z, false).await?,
            Some(WorldEvent::Subject(p)) => {
                if self.view.as_ref().and_then(|v| v.companions.get(i)).is_some_and(|c| c.stand_in) {
                    self.send(&p).await?;
                }
            }
            Some(WorldEvent::Inventory) => {
                let id = self.view.as_ref().and_then(|v| v.companions.get(i)).map(|c| c.feed.id);
                if self.inventory_open && id == Some(self.inventory_of) {
                    self.send_inventory().await?;
                }
            }
            Some(_) => {}
        }
        Ok(())
    }

    /// The watched subject's feed spawned an entity: if it is a companion, the real player takes
    /// the place of ours.
    pub(super) async fn entity_arrived(&mut self, entity: i32) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        view.entities.insert(entity);
        if let Some(c) = view.companions.iter_mut().find(|c| c.subject.entity_id == entity && c.stand_in) {
            c.stand_in = false;
            self.send(&pk::remove_entities(&[entity])).await?;
        }
        Ok(())
    }
    /// The watched subject's feed removed entities: a companion that went out of its sight is
    /// shown from its own feed again.
    pub(super) async fn entities_left(&mut self, entities: &[i32]) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        let mut players = Vec::new();
        for entity in entities {
            view.entities.remove(entity);
            let Some(c) = view.companions.iter_mut().find(|c| c.subject.entity_id == *entity) else { continue };
            let w = c.feed.world.state();
            if let Some(pose) = w.pose.filter(|_| w.generation == c.generation && w.ready) {
                c.stand_in = true;
                players.extend(w.subject_entity(pose, &c.subject));
            }
        }
        self.send_all(&players).await
    }

    /// Where a companion is right now.
    pub(super) fn companion_pose(c: &Companion) -> Option<Pose> {
        c.feed.world.state().pose
    }
}
