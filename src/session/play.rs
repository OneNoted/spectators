//! A spectator after login: configuration, then either the subject's world or the lobby, moving
//! between them by reconfiguring the client. Nothing a spectator sends goes anywhere else.

use super::shared::{self, Companion, Heard};
use super::{can_watch, Identity};
use crate::access::Standing;
use crate::containers::Container;
use crate::hub::{Feed, Hub, Notice, WorldEvent, BOSS_BAR};
use crate::lobby::{self, layout, Plaque};
use crate::net::{FrameReader, FrameWriter};
use crate::protocol::codec::{split_id, Reader};
use crate::protocol::ids::{config as C, play as P, serverbound::config as SC, serverbound::play as SP, sound};
use crate::protocol::packets as pk;
use crate::protocol::{Packet, Pkt, Text};
use crate::space::{Input, PlayerEvent, PlayerSpace};
use crate::world::{health_bar, Pose, Registries, Subject};
use anyhow::Result;
use bytes::Bytes;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

/// Chunks sent per streaming tick (4 ticks a second).
const CHUNKS_PER_TICK: usize = 48;
/// How long the client gets to apply fresh chunks' light before their updates follow.
const SETTLE: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Place {
    Nowhere,
    Lobby,
    World,
}

/// Which protocol state the connection is in. The client switches decoders at the terminal packet
/// itself (`start_configuration`, `finish_configuration`), not when its answer reaches us: whatever
/// follows a terminal packet is read in the new state. So from a terminal packet until its answer
/// nothing else is written, and the answer is the only packet we act on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Link {
    /// The client reads configuration packets; the registries are on their way.
    Configuring,
    /// `finish_configuration` is out: the client reads play packets from here on, and answers with
    /// its own `finish_configuration`.
    Finishing,
    Play,
    /// `start_configuration` is out: the client reads configuration packets from here on, and
    /// answers with `configuration_acknowledged`.
    Leaving,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Camera {
    Me,
    Subject,
    Entity(i32),
}

/// A spectator's view of the subject's world.
pub(super) struct View {
    pub subject: Subject,
    pub(super) events: broadcast::Receiver<WorldEvent>,
    skip_bundle: bool,
    bundle_open: bool,
    pub camera: Camera,
    pub(super) loaded: HashSet<(i32, i32)>,
    center: Option<(i32, i32)>,
    /// Cached updates for loaded chunks, held back until their neighbours are in: the client
    /// relights a changed block itself, but only into chunks it already has.
    pub(super) held: HashMap<(i32, i32), Vec<Pkt>>,
    last_frame: Option<Instant>,
    /// Loaded chunks that came from the archive, not from what a subject has loaded now, and
    /// when one last saw them.
    pub(super) stored: HashMap<(i32, i32), u32>,
    /// The archive may still have chunks around the viewer that haven't been sent.
    stored_pending: bool,
    /// The entities the watched subject's feed has put on this client.
    pub(super) entities: HashSet<i32>,
    /// The other subjects in this world and dimension (see `shared`).
    pub(super) companions: Vec<Companion>,
    /// The feeds whose subject this viewer has been told is here.
    pub(super) met: HashSet<usize>,
}

pub(crate) struct Session {
    pub(super) hub: Arc<Hub>,
    pub(super) feed: Arc<Feed>,
    pub(super) sid: u64,
    pub(super) who: Identity,
    pub(super) standing: Standing,
    out: FrameWriter,
    link: Link,
    pub(super) place: Place,
    pub(super) view: Option<View>,
    pub(super) pose: Pose,
    teleport_id: i32,
    target_generation: Option<u64>,
    /// Chose the island over the world (/lobby): don't warp them back on our own.
    pub(super) lingering: bool,
    pub(super) warp_at: Option<Instant>,
    registries: Registries,
    pub(super) inventory_open: bool,
    /// The feed whose subject's inventory is open.
    pub(super) inventory_of: usize,
    inventory_state: i32,
    /// Ride the next subject's camera on arrival (a hop keeps the view you had).
    pub(super) arrive_following: bool,
    /// The container whose last seen contents are on the viewer's screen.
    looking_in: Option<Container>,
    pub(super) sidebar: bool,
    crouching: bool,
    hint: String,
    last_heard: Instant,
    chat_times: std::collections::VecDeque<Instant>,
    /// The other players where you are: on the island, or watching the world with you.
    space_events: broadcast::Receiver<PlayerEvent>,
    /// Where the other watchers see you while you follow someone (your client stops reporting).
    shown_at: Option<Pose>,
    /// The hub's gates as this client shows them.
    pub(super) plaques: Vec<Plaque>,
    /// The maps beside the gates as this client shows them.
    pub(super) walls: Vec<Option<lobby::maps::Shown>>,
    /// The gate they're standing in.
    pub(super) at_gate: Option<usize>,
    /// The feed they were watching just before: back in the hub, they step out of its gate.
    pub(super) came_from: Option<usize>,
}

async fn sleep_until(t: Option<Instant>) {
    match t {
        Some(t) => tokio::time::sleep_until(t.into()).await,
        None => std::future::pending().await,
    }
}

impl Session {
    pub fn new(hub: Arc<Hub>, sid: u64, who: Identity, standing: Standing, out: FrameWriter) -> Self {
        Session {
            space_events: hub.lobby.events.subscribe(),
            shown_at: None,
            plaques: Vec::new(),
            walls: Vec::new(),
            at_gate: None,
            came_from: None,
            chat_times: Default::default(),
            feed: hub.feeds[0].clone(),
            lingering: hub.feeds.len() > 1,
            hub,
            sid,
            who,
            standing,
            out,
            link: Link::Configuring,
            place: Place::Nowhere,
            view: None,
            pose: lobby::SPAWN,
            teleport_id: 10,
            target_generation: None,
            warp_at: None,
            registries: Registries::default(),
            inventory_open: false,
            inventory_of: 0,
            inventory_state: 0,
            arrive_following: false,
            looking_in: None,
            sidebar: true,
            crouching: false,
            hint: String::new(),
            last_heard: Instant::now(),
        }
    }

    /// Send a play packet. While the client is switching states it is dropped: read as a
    /// configuration packet it would end the connection, and whatever it described is rebuilt by
    /// the scene that follows the switch.
    pub(super) async fn send(&mut self, p: &Packet) -> Result<()> {
        if self.link == Link::Play {
            self.out.send(p).await?;
        }
        Ok(())
    }
    pub(super) async fn send_all(&mut self, ps: &[Pkt]) -> Result<()> {
        for p in ps {
            self.send(p).await?;
        }
        Ok(())
    }
    pub(super) async fn say(&mut self, t: Text) -> Result<()> {
        self.send(&pk::system_chat(&t)).await
    }
    pub(super) async fn hint_now(&mut self, t: Text) -> Result<()> {
        self.hint = t.plain();
        self.send(&pk::action_bar(&t)).await
    }
    async fn kick(&mut self, why: Text) -> Result<()> {
        self.close_bundle().await?;
        // in the state the client reads it in, which a terminal packet has already changed
        let p = match self.link {
            Link::Play | Link::Finishing => pk::disconnect(&why),
            Link::Configuring | Link::Leaving => pk::disconnect_config(&why),
        };
        self.out.send(&p).await?;
        self.out.flush().await?;
        Ok(())
    }
    /// The feed may be halfway through a bundle. The client holds a bundle back until it closes,
    /// and refuses a terminal packet inside one.
    async fn close_bundle(&mut self) -> Result<()> {
        if self.view.as_mut().is_some_and(|v| std::mem::take(&mut v.bundle_open)) {
            self.send(&pk::bundle_delimiter()).await?;
        }
        Ok(())
    }
    pub(super) fn subject_name(&self) -> String {
        self.view.as_ref().map_or_else(|| self.feed.subject_name(), |v| v.subject.username.clone())
    }

    pub async fn run(mut self, mut rd: FrameReader) -> Result<()> {
        let (tx, mut client) = mpsc::channel::<Bytes>(512);
        let reader = tokio::spawn(async move {
            while let Ok(p) = rd.read().await {
                if tx.send(p).await.is_err() {
                    break;
                }
            }
        });
        let result = self.event_loop(&mut client).await;
        reader.abort();
        result
    }

    async fn event_loop(&mut self, client: &mut mpsc::Receiver<Bytes>) -> Result<()> {
        let mut notices = self.hub.notice_tx.subscribe();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let mut ticks: u64 = 0;
        self.configure().await?;
        self.out.flush().await?;
        loop {
            tokio::select! {
                p = client.recv() => {
                    let Some(p) = p else { return Ok(()) };
                    self.last_heard = Instant::now();
                    if !self.on_client(p).await? {
                        return Ok(());
                    }
                }
                e = shared::next_world_event(&mut self.view) => match e {
                    Heard::Feed(e) => self.on_world_event(e).await?,
                    Heard::Companion(i, e) => self.on_companion_event(i, e).await?,
                },
                n = notices.recv() => match n {
                    Ok(n) => if !self.on_notice(n).await? { return Ok(()) },
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                },
                e = self.space_events.recv() => if let Ok(PlayerEvent { from, packet }) = e {
                    if self.place != Place::Nowhere && from != self.sid {
                        self.on_space_event(packet).await?;
                    }
                },
                _ = sleep_until(self.warp_at) => {
                    self.warp_at = None;
                    self.warp().await?;
                }
                _ = tick.tick() => {
                    ticks += 1;
                    if self.last_heard.elapsed() > Duration::from_secs(60) {
                        anyhow::bail!("timed out");
                    }
                    if ticks.is_multiple_of(40) {
                        self.send(&pk::keep_alive(ticks as i64)).await?;
                    }
                    if self.place == Place::World {
                        if ticks.is_multiple_of(4) {
                            self.refresh_companions().await?;
                        }
                        self.stream_terrain().await?;
                        self.show_follower();
                    }
                    if self.place == Place::Lobby && ticks.is_multiple_of(2) {
                        self.refresh_hub().await?;
                    }
                    if ticks.is_multiple_of(8) {
                        self.refresh_hint().await?;
                    }
                }
            }
            self.out.flush().await?;
        }
    }

    // ------------------------------------------------------------ configuration & moving around

    /// The client is configuring: send the registries for wherever it's headed.
    pub(super) async fn configure(&mut self) -> Result<()> {
        self.leave_place();
        self.link = Link::Configuring;
        let world = {
            let w = self.feed.world.state();
            (w.ready && can_watch(self.standing) && !self.lingering).then(|| (w.config.clone(), w.generation))
        };
        let saved = || self.hub.saved.lock().unwrap().as_ref().map(|s| s.config.iter().cloned().map(Packet::new).collect::<Vec<_>>());
        let (config, generation) = match world {
            Some((c, generation)) => (c, Some(generation)),
            None => (saved().unwrap_or_default(), None),
        };
        if config.is_empty() {
            return self.kick(Text::new("There's nothing to watch yet: the cam hasn't seen a world so far.").color("yellow")).await;
        }
        self.registries = Registries::parse(&config);
        self.target_generation = generation;
        for p in config.iter().filter(|p| p.id() != C::FINISH_CONFIGURATION) {
            self.out.send(p).await?;
        }
        self.out.send(&pk::finish_configuration()).await?;
        self.link = Link::Finishing;
        Ok(())
    }
    /// Leave the current world by reconfiguring the client.
    pub(super) async fn warp(&mut self) -> Result<()> {
        if self.link != Link::Play {
            return Ok(());
        }
        self.warp_at = None;
        self.came_from = (self.place == Place::World).then_some(self.feed.id);
        if self.view.is_some() {
            self.close_bundle().await?;
            self.send(&pk::set_camera(self.who.entity_id)).await?;
            self.send(&pk::boss_remove(BOSS_BAR)).await?;
        }
        self.leave_place();
        self.send(&pk::start_configuration()).await?;
        self.link = Link::Leaving;
        Ok(())
    }
    fn leave_place(&mut self) {
        if let Some(space) = self.space() {
            space.leave(self.sid);
        }
        self.place = Place::Nowhere;
        self.at_gate = None;
        self.shown_at = None;
        self.view = None;
        self.inventory_open = false;
        self.looking_in = None;
        self.hint.clear();
        self.crouching = false;
    }
    async fn configured(&mut self) -> Result<()> {
        self.link = Link::Play;
        if let Some(generation) = self.target_generation.take() {
            if self.enter_world(generation).await? {
                return Ok(());
            }
            self.lingering = self.hub.feeds.len() > 1;
        }
        self.enter_lobby().await
    }

    async fn enter_world(&mut self, generation: u64) -> Result<bool> {
        let Some(join) = self.feed.join_world(self.who.clone(), generation).await else { return Ok(false) };
        let started = Instant::now();
        let n = join.snapshot.len();
        self.send_all(&join.snapshot).await?;
        let entities =
            join.snapshot.iter().filter(|p| p.id() == P::ADD_ENTITY).filter_map(|p| Reader::new(p.body()).varint().ok()).collect();
        let pose = self.feed.world.state().pose.unwrap_or_default();
        self.pose = pose.behind();
        self.view = Some(View {
            subject: join.subject,
            events: join.events,
            skip_bundle: join.in_bundle,
            bundle_open: false,
            camera: Camera::Me,
            loaded: HashSet::new(),
            center: None,
            held: HashMap::new(),
            last_frame: None,
            stored: HashMap::new(),
            stored_pending: true,
            entities,
            companions: Vec::new(),
            met: HashSet::new(),
        });
        self.place = Place::World;
        let welcome = self.world_welcome();
        self.send_all(&welcome).await?;
        if self.sidebar {
            let lines = self.sidebar_packets(true);
            self.send_all(&lines).await?;
        }
        let (others, events) = self.feed.watchers.enter(self.sid, &self.who, self.pose);
        self.space_events = events;
        self.send_all(&others).await?;
        self.refresh_companions().await?;
        self.stream_terrain().await?;
        if std::mem::take(&mut self.arrive_following) {
            self.set_camera(Camera::Subject).await?;
        }
        tracing::info!("{} is watching ({n} packets in {} ms)", self.who.name, started.elapsed().as_millis());
        Ok(true)
    }

    /// The players around you: watchers in the world, the island crowd, or (until someone
    /// lets you in) the waiting room.
    fn space(&self) -> Option<&PlayerSpace> {
        match self.place {
            Place::World => Some(&self.feed.watchers),
            Place::Lobby if can_watch(self.standing) => Some(&self.hub.lobby),
            Place::Lobby => Some(&self.hub.waiting),
            Place::Nowhere => None,
        }
    }
    pub(super) fn input(&self, input: Input) {
        if let Some(space) = self.space() {
            space.input(self.sid, input);
        }
    }
    async fn on_space_event(&mut self, packet: Pkt) -> Result<()> {
        let lost = self
            .view
            .as_ref()
            .is_some_and(|v| matches!(v.camera, Camera::Entity(e) if packet.id() == P::REMOVE_ENTITIES && removes(&packet, e)));
        self.send(&packet).await?;
        if lost {
            self.set_camera(Camera::Me).await?;
            self.hint_now(Text::new("they left").color("gray")).await?;
        }
        Ok(())
    }
    /// While you follow the subject, the other watchers see your head just behind them.
    fn show_follower(&mut self) {
        if self.view.as_ref().is_none_or(|v| v.camera != Camera::Subject) {
            return;
        }
        let Some(at) = self.feed.world.state().pose.map(|p| p.behind()) else { return };
        let moved = self
            .shown_at
            .is_none_or(|s| (s.x - at.x).abs() + (s.y - at.y).abs() + (s.z - at.z).abs() > 0.05 || (s.yaw - at.yaw).abs() > 2.0);
        if moved {
            self.shown_at = Some(at);
            self.input(Input::Move(at));
        }
    }

    async fn enter_lobby(&mut self) -> Result<()> {
        self.lingering |= self.hub.feeds.len() > 1;
        self.arrive_following = false;
        let commands = self.command_tree(Place::Lobby);
        let back = self.hub.feeds.len() == 1 && self.lingering && self.feed.world_ready();
        // Whoever comes back from a feed steps out of its gate.
        let gates = layout::gates(self.hub.feeds.len());
        let at = self.came_from.take().and_then(|feed| gates.get(feed)).map_or(lobby::SPAWN, |gate| gate.front(2.5));
        self.plaques = lobby::plaques(&self.hub, can_watch(self.standing));
        let Some(scene) = lobby::scene(&self.hub, &self.who, &self.registries, commands, back, at, &self.plaques) else {
            return self.kick(Text::new("The lobby isn't available right now.").color("yellow")).await;
        };
        self.send_all(&scene).await?;
        self.pose = at;
        self.place = Place::Lobby;
        self.walls = self.hub.feeds.iter().map(|_| None).collect();
        let maps = self.hub_maps();
        self.send_all(&maps).await?;
        if self.sidebar {
            let board = self.hub_sidebar();
            self.send_all(&board).await?;
        }
        let space = self.space().expect("in the lobby");
        let (others, events) = space.enter(self.sid, &self.who, self.pose);
        self.space_events = events;
        self.send_all(&others).await?;
        let subject = self.feed.subject_name();
        let line = match self.standing {
            Standing::Pending => {
                self.hub.request_access(&self.who.name);
                Text::empty()
                    .then(Text::new("Hi! ").color("white"))
                    .then(Text::new("Someone needs to let you in. Hang out until then.").color("gray"))
            }
            _ if self.hub.feeds.len() > 1 => self.picker(),
            _ if back => {
                Text::empty().then(Text::new("Stay as long as you like.  ").color("gray")).then(super::commands::back_button(&subject))
            }
            _ if self.feed.world_ready() => Text::new("Warping you in…").color("gray"),
            _ => Text::empty()
                .then(Text::new(subject).color("white"))
                .then(Text::new(" is offline. You'll join them as soon as they're back.").color("gray")),
        };
        self.say(line).await?;
        if self.standing == Standing::Admin {
            self.show_pending().await?;
        }
        if can_watch(self.standing) && self.feed.world_ready() && !self.lingering {
            self.warp_at = Some(Instant::now() + Duration::from_millis(800));
        }
        Ok(())
    }

    fn world_welcome(&self) -> Vec<Pkt> {
        let (name, uuid, status) = {
            let w = self.feed.world.state();
            let s = self.view.as_ref().expect("entering world").subject.clone();
            (s.username, s.uuid, w.status.clone().unwrap_or_default())
        };
        let (progress, color) = health_bar(status.health);
        let title = Text::empty().then(Text::head(uuid)).then(Text::new(format!(" {name}")).color("white"));
        let hop = if self.hub.feeds.len() > 1 { "/hop   " } else { "" };
        vec![
            pk::boss_add(BOSS_BAR, &title, progress, color),
            self.command_tree(Place::World),
            pk::tab_list(
                &Text::empty().then(Text::new("\n")).then(Text::head(uuid)).then(Text::new(format!(" {name}\n")).color("white")),
                &Text::new(format!("\n/follow   /free   /here   /inv   {hop}/status   /lobby\n")).color("dark_gray"),
            ),
            pk::titles_animation(6, 30, 14),
            pk::title(&Text::new(name.clone()).color("white")),
            pk::subtitle(&Text::new("spectating").color("gray")),
            self.pose.sound(sound::AMETHYST_CHIME, 0.8, 1.2),
            pk::system_chat(&super::commands::menu(&name, uuid, self.standing, Place::World, self.next_feed().map(|f| f.label()))),
        ]
    }

    // ------------------------------------------------------------ terrain

    fn viewer_chunk(&self) -> (i32, i32) {
        match self.view.as_ref().map(|v| v.camera) {
            Some(Camera::Me) | None => self.pose.chunk(),
            Some(_) => self.feed.world.state().pose.map_or(self.pose.chunk(), |p| p.chunk()),
        }
    }

    /// Load terrain around the viewer, nearest first, and unload what's out of range. What the subject
    /// has loaded right now comes from memory; everywhere else it has ever been comes from the archive.
    async fn stream_terrain(&mut self) -> Result<()> {
        let radius = self.hub.settings.view_distance;
        let center = self.viewer_chunk();
        let place = self.feed.world.state().whereabouts();
        let feeds = shared::terrain_feeds(&self.feed, self.view.as_ref());
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        let mut out: Vec<Pkt> = Vec::new();
        if view.center != Some(center) {
            view.center = Some(center);
            view.stored_pending = true;
            out.push(pk::chunk_cache_center(center.0, center.1));
            let View { loaded, held, stored, .. } = view;
            loaded.retain(|&(x, z)| {
                let near = (x - center.0).abs() <= radius + 1 && (z - center.1).abs() <= radius + 1;
                if !near {
                    out.push(pk::forget_chunk(x, z));
                    held.remove(&(x, z));
                    stored.remove(&(x, z));
                }
                near
            });
        }
        for p in &out {
            self.out.send(p).await?;
        }
        // Every subject in this world and dimension has terrain loaded: the watched one's first.
        let Some((world, dimension)) = place else { return Ok(()) };
        let neighbours = |(x, z): (i32, i32)| (-1..=1).flat_map(move |dx| (-1..=1).map(move |dz| (x + dx, z + dz)));
        let (mut frames, mut store) = (Vec::new(), None);
        for feed in &feeds {
            let mut w = feed.world.state();
            if w.is_in(&world, &dimension) {
                frames.extend(w.terrain.live_near(&dimension, center, radius, &mut view.loaded, CHUNKS_PER_TICK - frames.len()));
                store = store.or_else(|| w.terrain.store(&dimension));
            }
        }
        let settled = frames.is_empty() && view.last_frame.is_none_or(|t| t.elapsed() >= SETTLE);
        let mut ready: Vec<_> = if settled && !view.stored_pending { view.held.keys().copied().collect() } else { Vec::new() };
        if !ready.is_empty() {
            // the archive has nothing more to send here, so a neighbour that isn't live will never arrive
            for feed in &feeds {
                let w = feed.world.state();
                if w.is_in(&world, &dimension) {
                    ready.retain(|&c| neighbours(c).all(|(x, z)| view.loaded.contains(&(x, z)) || !w.terrain.has_live(&dimension, x, z)));
                }
            }
        }
        let store = store.filter(|_| view.stored_pending && frames.len() < CHUNKS_PER_TICK);
        if store.is_none() && frames.len() < CHUNKS_PER_TICK {
            view.stored_pending = false;
        }
        if !frames.is_empty() {
            view.last_frame = Some(Instant::now());
        }
        let budget = CHUNKS_PER_TICK - frames.len();
        for (pos, frame, patches) in frames {
            view.stored.remove(&pos);
            self.out.send_framed(&frame).await?;
            if !patches.is_empty() {
                view.held.insert(pos, patches);
            }
        }
        if let Some(store) = store {
            // Disk reads happen here, off the runtime and outside the world lock: the feed never waits for them.
            let skip = view.loaded.clone();
            let (mut stored, more) =
                tokio::task::spawn_blocking(move || crate::terrain::stored_near(&store, center, radius, &skip, budget)).await?;
            view.stored_pending = more;
            // Live wins: skip whatever a subject loaded in the meantime (those arrive as live chunks).
            if self.feed.world.state().is_in(&world, &dimension) {
                stored.retain(|c| !shared::live_in_any(&feeds, &world, &dimension, c.pos.0, c.pos.1));
            } else {
                stored.clear(); // the watched subject went elsewhere while the disk was read
            }
            if !stored.is_empty() {
                view.last_frame = Some(Instant::now());
            }
            for chunk in stored {
                view.loaded.insert(chunk.pos);
                view.stored.insert(chunk.pos, chunk.seen);
                self.out.send_framed(&chunk.frame).await?;
                if !chunk.patches.is_empty() {
                    view.held.insert(chunk.pos, chunk.patches);
                }
            }
        }
        for pos in ready {
            if let Some(patches) = view.held.remove(&pos) {
                for p in &patches {
                    self.out.send(p).await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn reload_chunk(&mut self, x: i32, z: i32) -> Result<()> {
        let radius = self.hub.settings.view_distance;
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        let Some(c) = view.center else { return Ok(()) };
        if (x - c.0).abs() > radius || (z - c.1).abs() > radius {
            // just outside the view: what the client has there is out of date now, so let it go
            if view.loaded.remove(&(x, z)) {
                view.held.remove(&(x, z));
                view.stored.remove(&(x, z));
                self.send(&pk::forget_chunk(x, z)).await?;
            }
            return Ok(());
        }
        let chunk = self.live_chunk(x, z);
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        match chunk {
            Some((frame, patches)) => {
                view.loaded.insert((x, z));
                view.stored.remove(&(x, z)); // live now
                view.held.remove(&(x, z)); // a fresh base from the server, lit by it
                self.out.send_framed(&frame).await?;
                self.send_all(&patches).await?;
            }
            // Unloaded again before we got here: the newest copy is in the archive.
            None => {
                view.loaded.remove(&(x, z));
                view.held.remove(&(x, z));
                view.stored.remove(&(x, z));
                view.stored_pending = true;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ events

    async fn on_world_event(&mut self, e: Result<WorldEvent, broadcast::error::RecvError>) -> Result<()> {
        match e {
            Ok(WorldEvent::Packet(p) | WorldEvent::Subject(p)) => {
                let Some(view) = self.view.as_mut() else { return Ok(()) };
                if view.skip_bundle {
                    view.skip_bundle = p.id() != P::BUNDLE_DELIMITER;
                    return Ok(());
                }
                if p.id() == P::BUNDLE_DELIMITER {
                    view.bundle_open = !view.bundle_open;
                }
                let lost_camera = matches!(view.camera, Camera::Entity(e) if p.id() == P::REMOVE_ENTITIES && removes(&p, e));
                if p.id() == P::ADD_ENTITY {
                    if let Ok(entity) = Reader::new(p.body()).varint() {
                        self.entity_arrived(entity).await?;
                    }
                }
                self.send(&p).await?;
                if p.id() == P::REMOVE_ENTITIES {
                    self.entities_left(&removed(&p)).await?;
                }
                if lost_camera {
                    self.view.as_mut().expect("checked above").camera = Camera::Me;
                    self.send(&pk::set_camera(self.who.entity_id)).await?;
                    self.hint_now(Text::new("it's gone").color("gray")).await?;
                }
            }
            Ok(WorldEvent::Chunk(x, z)) => self.reload_chunk(x, z).await?,
            Ok(WorldEvent::Patch(x, z, p)) => self.chunk_patched(x, z, p).await?,
            Ok(WorldEvent::Forgot(x, z)) => self.chunk_forgotten(x, z, true).await?,
            Ok(WorldEvent::Respawned { dimension_changed }) => {
                self.drop_companions(dimension_changed).await?;
                // the client starts a new level on every respawn: its terrain is gone either way
                if let Some(v) = self.view.as_mut() {
                    if dimension_changed {
                        v.entities.clear();
                    }
                    v.loaded.clear();
                    v.held.clear();
                    v.stored.clear();
                    v.center = None;
                }
                if let Some(v) = self.view.as_mut().filter(|_| dimension_changed) {
                    v.camera = Camera::Me;
                    // the client dropped every entity, the other watchers too
                    let others = self.feed.watchers.others(self.sid);
                    self.send_all(&others).await?;
                }
            }
            Ok(WorldEvent::Relocate(pose)) => {
                self.go_to(pose.behind()).await?;
                self.send(&pk::chunks_load_start()).await?;
                if let Some(v) = self.view.as_ref().filter(|v| v.camera == Camera::Subject) {
                    let id = v.subject.entity_id;
                    self.send(&pk::set_camera(id)).await?;
                }
            }
            Ok(WorldEvent::Inventory) => {
                if self.inventory_open && self.inventory_of == self.feed.id {
                    self.send_inventory().await?;
                }
            }
            Ok(WorldEvent::Status) => {
                if self.sidebar {
                    let lines = self.sidebar_packets(false);
                    self.send_all(&lines).await?;
                }
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::info!("{} fell {n} events behind; re-syncing", self.who.name);
                self.warp().await?;
            }
            Err(broadcast::error::RecvError::Closed) => self.view = None,
        }
        Ok(())
    }

    /// An update for a chunk, from a feed whose subject has it loaded.
    pub(super) async fn chunk_patched(&mut self, x: i32, z: i32, p: Pkt) -> Result<()> {
        let Some(view) = self.view.as_mut() else { return Ok(()) };
        if let Some(held) = view.held.get_mut(&(x, z)) {
            held.push(p); // keep the order
        } else if view.loaded.contains(&(x, z)) {
            self.send(&p).await?;
        }
        Ok(())
    }

    /// Returns false when the session should end.
    async fn on_notice(&mut self, n: Notice) -> Result<bool> {
        match n {
            Notice::Chat(packet) if can_watch(self.standing) => self.send(&packet).await?,
            // With several feeds the gates show who comes and goes; chat only says who is new.
            Notice::WorldReady(id) if self.hub.feeds.len() > 1 && self.place == Place::Lobby && can_watch(self.standing) => {
                let name = self.hub.feeds[id].label();
                self.say(super::commands::live_note(&name)).await?;
            }
            Notice::WorldReady(id) if id == self.feed.id && self.place == Place::Lobby && can_watch(self.standing) => {
                let name = self.feed.subject_name();
                self.send_all(&[
                    pk::titles_animation(5, 30, 10),
                    pk::title(&Text::new(name).color("white")),
                    pk::subtitle(&Text::new("is back").color("aqua")),
                    self.pose.sound(sound::LEVELUP, 0.7, 1.3),
                ])
                .await?;
                if self.lingering {
                    let back = super::commands::back_button(&self.feed.subject_name());
                    self.say(back).await?;
                } else {
                    self.warp_at = Some(Instant::now() + Duration::from_millis(1600));
                }
            }
            Notice::WorldGone(id) if id == self.feed.id && self.place == Place::World => {
                let name = self.subject_name();
                self.lingering = self.hub.feeds.len() > 1;
                self.say(Text::new(format!("{name} went offline. Returning to the lobby.")).color("gray")).await?;
                self.warp().await?;
            }
            // another subject came or went: it may share this world
            Notice::WorldReady(_) | Notice::WorldGone(_) if self.place == Place::World => self.refresh_companions().await?,
            Notice::AccessRequest { name } if self.standing == Standing::Admin => {
                let prompt = super::commands::access_prompt(&name);
                self.say(prompt).await?;
                self.send(&self.pose.sound(sound::ORB_PICKUP, 0.6, 1.4)).await?;
            }
            Notice::Decision { name, approved } if name.eq_ignore_ascii_case(&self.who.name) => {
                if !approved {
                    self.kick(Text::new("Not this time, sorry!").color("yellow")).await?;
                    return Ok(false);
                }
                let move_lobby = self.place == Place::Lobby && self.standing == Standing::Pending;
                if move_lobby {
                    self.leave_place();
                }
                self.standing = Standing::Approved;
                if self.link != Link::Play {
                    return Ok(true); // the scene after the switch is built for the new standing
                }
                let cmds = self.command_tree(self.place);
                self.send_all(&[
                    cmds,
                    pk::titles_animation(5, 30, 10),
                    pk::title(&Text::new("You're in").color("white")),
                    pk::subtitle(&Text::new("enjoy the show").color("aqua")),
                ])
                .await?;
                self.send(&self.pose.sound(sound::LEVELUP, 0.7, 1.3)).await?;
                if move_lobby || (!self.lingering && self.feed.world_ready()) {
                    self.warp_at = Some(Instant::now() + Duration::from_millis(1500));
                }
            }
            Notice::Decision { name, approved } if self.standing == Standing::Admin => {
                let verb = if approved { "is in" } else { "was turned away" };
                self.say(Text::empty().then(Text::new(name).color("white")).then(Text::new(format!(" {verb}")).color("gray"))).await?;
            }
            Notice::Kick { name, reason } if name.eq_ignore_ascii_case(&self.who.name) && self.standing != Standing::Admin => {
                self.kick(Text::new(reason).color("yellow")).await?;
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    /// Returns false when the session should end.
    async fn on_client(&mut self, packet: Bytes) -> Result<bool> {
        let Some((id, body)) = split_id(&packet) else { return Ok(true) };
        let mut r = Reader::new(body);
        match self.link {
            Link::Play => {}
            Link::Finishing if id == SC::FINISH_CONFIGURATION => return self.configured().await.map(|()| true),
            Link::Leaving if id == SP::CONFIGURATION_ACKNOWLEDGED => return self.configure().await.map(|()| true),
            // mid-switch, the client is still sending packets of the state it is leaving
            Link::Configuring | Link::Finishing | Link::Leaving => return Ok(true),
        }
        match id {
            SP::CHAT_COMMAND | SP::CHAT_COMMAND_SIGNED => {
                let cmd = r.string().unwrap_or_default();
                self.command(cmd.trim()).await?;
            }
            SP::COMMAND_SUGGESTION => {
                if let (Ok(id), Ok(text)) = (r.varint(), r.string()) {
                    self.suggest(id, &text).await?;
                }
            }
            SP::CHAT => self.chat(r.string().unwrap_or_default()),
            SP::MOVE_PLAYER_POS | SP::MOVE_PLAYER_POS_ROT | SP::MOVE_PLAYER_ROT => self.on_move(id, &mut r).await?,
            SP::PLAYER_INPUT => {
                let sneaking = r.u8().unwrap_or(0) & 0x20 != 0;
                self.on_sneak(sneaking).await?;
            }
            SP::PUNCH if self.place == Place::Lobby => self.input(Input::Swing),
            SP::ATTACK => {
                if let Ok(target) = r.varint() {
                    match self.place {
                        Place::Lobby => self.input(Input::Attack(target)),
                        Place::World => self.watch_entity(target).await?,
                        Place::Nowhere => {}
                    }
                }
            }
            SP::TELEPORT_TO_ENTITY => {
                if let Ok(u) = r.uuid() {
                    self.teleport_to_player(u).await?;
                }
            }
            SP::CONTAINER_CLICK if self.inventory_open => self.send_inventory().await?, // view only: undo the client's guess
            SP::CONTAINER_CLICK if self.looking_in.is_some() => self.send_container().await?,
            SP::CONTAINER_CLOSE => {
                self.inventory_open = false;
                self.looking_in = None;
            }
            SP::USE_ITEM_ON if self.place == Place::World => {
                let _hand = r.varint();
                if let Ok(v) = r.i64() {
                    self.open_container([(v >> 38) as i32, ((v << 52) >> 52) as i32, ((v << 26) >> 38) as i32]).await?;
                }
            }
            _ => {}
        }
        Ok(true)
    }

    async fn on_move(&mut self, id: i32, r: &mut Reader<'_>) -> Result<()> {
        if id != SP::MOVE_PLAYER_ROT {
            let (Ok(x), Ok(y), Ok(z)) = (r.f64(), r.f64(), r.f64()) else { return Ok(()) };
            (self.pose.x, self.pose.y, self.pose.z) = (x, y, z);
        }
        if id != SP::MOVE_PLAYER_POS {
            let (Ok(yaw), Ok(pitch)) = (r.f32(), r.f32()) else { return Ok(()) };
            (self.pose.yaw, self.pose.pitch) = (yaw, pitch);
        }
        self.pose.on_ground = r.u8().is_ok_and(|f| f & 1 != 0);
        match self.place {
            Place::World if self.view.as_ref().is_some_and(|v| v.camera == Camera::Me) => {
                self.input(Input::Move(self.pose));
                return Ok(());
            }
            Place::Lobby => {}
            _ => return Ok(()),
        }
        if self.pose.y < layout::VOID {
            self.pose = lobby::SPAWN;
            self.go_to(lobby::SPAWN).await?;
            self.send(&self.pose.sound(sound::MIRROR_MOVE, 0.6, 1.2)).await?;
            self.hint_now(Text::new("whoops").color("gray")).await?;
        }
        self.input(Input::Move(self.pose));
        self.walk_hub().await
    }

    async fn on_sneak(&mut self, sneaking: bool) -> Result<()> {
        if self.place == Place::Lobby && sneaking != self.crouching {
            self.crouching = sneaking;
            self.input(Input::Crouch(sneaking));
        }
        if sneaking && self.view.as_ref().is_some_and(|v| v.camera != Camera::Me) {
            self.release_camera().await?;
        }
        Ok(())
    }

    fn chat(&mut self, msg: String) {
        let msg: String = msg.chars().filter(|c| !c.is_control()).take(256).collect();
        if msg.trim().is_empty() {
            return;
        }
        let now = Instant::now();
        self.chat_times.retain(|t| now.duration_since(*t) < Duration::from_secs(5));
        if self.chat_times.len() >= 3 {
            return;
        }
        self.chat_times.push_back(now);
        let line = Text::empty()
            .then(Text::new(self.who.name.clone()).color("aqua"))
            .then(Text::new(": ").color("dark_gray"))
            .then(Text::new(msg).color("gray"))
            .on_hover(Text::new("spectator chat: only spectators see this").color("gray"));
        let packet = pk::system_chat(&line);
        if can_watch(self.standing) {
            let _ = self.hub.notice_tx.send(Notice::Chat(packet));
        } else if self.place == Place::Lobby {
            self.hub.waiting.emit(0, packet);
        }
    }

    // ------------------------------------------------------------ camera & movement

    pub(super) async fn go_to(&mut self, p: Pose) -> Result<()> {
        self.teleport_id += 1;
        self.pose = p;
        self.send(&pk::player_position(self.teleport_id, p.x, p.y, p.z, p.yaw, p.pitch)).await
    }
    pub(super) async fn go_to_subject(&mut self) -> Result<()> {
        let pose = self.feed.world.state().pose;
        if let Some(p) = pose {
            self.go_to(p.behind()).await?;
        }
        Ok(())
    }
    pub(super) async fn set_camera(&mut self, camera: Camera) -> Result<()> {
        let id = match camera {
            Camera::Me => self.who.entity_id,
            Camera::Subject => self.view.as_ref().map_or(-1, |v| v.subject.entity_id),
            Camera::Entity(e) => e,
        };
        if let Some(v) = self.view.as_mut() {
            v.camera = camera;
        }
        self.hint.clear();
        self.send(&pk::set_camera(id)).await?;
        self.refresh_hint().await
    }
    pub(super) async fn release_camera(&mut self) -> Result<()> {
        let was = self.view.as_ref().map_or(Camera::Me, |v| v.camera);
        self.set_camera(Camera::Me).await?;
        match was {
            Camera::Subject => self.go_to_subject().await?,
            Camera::Entity(e) => {
                if let Some((p, _)) = self.feed.positions().await.and_then(|s| s.entities.get(&e).copied()) {
                    self.go_to(Pose { y: p.y + 1.5, pitch: 20.0, ..p }).await?;
                }
            }
            Camera::Me => {}
        }
        self.hint_now(Text::new("free camera").color("gray")).await
    }
    async fn watch_entity(&mut self, target: i32) -> Result<()> {
        // another subject: go and watch it, through its eyes
        if let Some(feed) = self.companion_with_entity(target).map(|c| c.feed.clone()) {
            return self.switch_to(feed, true).await;
        }
        let Some(v) = self.view.as_ref() else { return Ok(()) };
        let camera = if target == v.subject.entity_id { Camera::Subject } else { Camera::Entity(target) };
        self.set_camera(camera).await
    }
    async fn teleport_to_player(&mut self, uuid: u128) -> Result<()> {
        let Some(v) = self.view.as_ref() else { return Ok(()) };
        if v.subject.uuid == uuid {
            return self.go_to_subject().await;
        }
        if let Some(pose) = self.companion_with_uuid(uuid).and_then(Self::companion_pose) {
            return self.go_to(pose.behind()).await;
        }
        let found = self.feed.positions().await.and_then(|s| s.by_uuid.get(&uuid).and_then(|id| s.entities.get(id)).map(|(p, _)| *p));
        match found {
            Some(p) => self.go_to(Pose { y: p.y + 1.0, pitch: 10.0, ..p }).await,
            None => {
                let name = self.subject_name();
                self.hint_now(Text::new(format!("too far from {name} to see")).color("gray")).await
            }
        }
    }

    /// The quiet action-bar line for what you're doing.
    async fn refresh_hint(&mut self) -> Result<()> {
        let line = match (self.place, &self.view) {
            (Place::Lobby, _) if self.standing == Standing::Pending => Some(Text::new("waiting for someone to let you in").color("gray")),
            (Place::World, Some(v)) => match v.camera {
                Camera::Subject => Some(
                    Text::empty()
                        .then(Text::new("following ").color("gray"))
                        .then(Text::new(v.subject.username.clone()).color("white"))
                        .then(Text::new("  ·  sneak to stop").color("dark_gray")),
                ),
                Camera::Entity(_) => {
                    Some(Text::empty().then(Text::new("watching").color("gray")).then(Text::new("  ·  sneak to stop").color("dark_gray")))
                }
                Camera::Me => {
                    let subject = self.feed.world.state().pose;
                    let radius = f64::from(self.hub.settings.view_distance * 16);
                    let far = subject.is_some_and(|s| (self.pose.x - s.x).hypot(self.pose.z - s.z) > radius);
                    // terrain from the archive is as old as the subject's last visit: say so
                    match v.stored.get(&self.pose.chunk()) {
                        Some(&seen) => Some(
                            Text::empty()
                                .then(Text::new("from the archive").color("gray"))
                                .then(Text::new(format!("  ·  last seen {}", crate::terrain::age(seen))).color("dark_gray"))
                                .then(Text::new("  ·  /here").color("dark_gray")),
                        ),
                        None => far.then(|| {
                            Text::empty()
                                .then(Text::new(format!("far from {}", v.subject.username)).color("gray"))
                                .then(Text::new("  ·  /here").color("dark_gray"))
                        }),
                    }
                }
            },
            _ => None,
        };
        match line {
            Some(t) => {
                self.hint = t.plain();
                self.send(&pk::action_bar(&t)).await?;
            }
            None if !self.hint.is_empty() => {
                self.hint.clear();
                self.send(&pk::action_bar(&Text::new(""))).await?;
            }
            None => {}
        }
        Ok(())
    }

    // ------------------------------------------------------------ inventory

    /// Open a subject's inventory: the watched one's, or any other live feed's.
    pub(super) async fn open_inventory(&mut self, feed: &Feed) -> Result<()> {
        let Some(subject) = feed.world.state().subject.clone() else { return Ok(()) };
        let title = Text::empty().then(Text::head(subject.uuid)).then(Text::new(format!(" {}", subject.username)).color("dark_gray"));
        self.send(&pk::open_screen(1, crate::protocol::ids::MENU_GENERIC_9X5, &title)).await?;
        self.inventory_open = true;
        self.inventory_of = feed.id;
        self.looking_in = None;
        self.send_inventory().await
    }
    /// A subject's inventory as a read-only chest: armor + off hand on top, then main, then hotbar.
    pub(super) async fn send_inventory(&mut self) -> Result<()> {
        let Some(feed) = self.hub.feeds.get(self.inventory_of) else { return Ok(()) };
        let inv = feed.world.state().inventory.clone().unwrap_or_default();
        let empty = Bytes::from_static(&[0]);
        let slot = |i: usize| inv.get(i).cloned().unwrap_or_else(|| empty.clone());
        let mut view = vec![empty.clone(); 45];
        for (to, from) in [(0, 5), (1, 6), (2, 7), (3, 8), (8, 45)] {
            view[to] = slot(from);
        }
        for (i, item) in view.iter_mut().enumerate().skip(9) {
            *item = slot(i);
        }
        self.inventory_state = (self.inventory_state + 1) & 0x7fff;
        self.send(&pk::container_content(1, self.inventory_state, &view)).await
    }

    // ------------------------------------------------------------ containers

    /// Right-clicking a container shows what a subject found in it the last time one looked.
    /// Nobody's game is touched: the window is ours, filled from the record.
    async fn open_container(&mut self, at: [i32; 3]) -> Result<()> {
        let place = {
            let w = self.feed.world.state();
            w.terrain.world().map(|world| (world.clone(), spectators_archive::sanitize(&w.dimension)))
        };
        let Some(c) = place.and_then(|(world, dimension)| self.hub.containers.at(&world, &dimension, at)) else { return Ok(()) };
        let name = c.title.clone().unwrap_or_else(|| c.block.replace('_', " "));
        let seen = format!("  seen {} by {}", ago(crate::terrain::unix_millis().saturating_sub(c.seen) / 1000), c.by);
        let title = Text::new(name).then(Text::new(seen).color("dark_gray"));
        self.send(&pk::open_screen(1, c.menu, &title)).await?;
        self.inventory_open = false;
        self.looking_in = Some(c);
        self.send_container().await
    }
    async fn send_container(&mut self) -> Result<()> {
        let Some(c) = &self.looking_in else { return Ok(()) };
        let mut view = c.slots.clone();
        view.resize(c.size.max(view.len()), Bytes::from_static(&[0]));
        self.inventory_state = (self.inventory_state + 1) & 0x7fff;
        self.send(&pk::container_content(1, self.inventory_state, &view)).await
    }
}

/// How long ago, in the words of a chest's title bar.
fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..172_800 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

fn removes(p: &Pkt, target: i32) -> bool {
    removed(p).contains(&target)
}
/// The entities a `remove_entities` packet removes.
fn removed(p: &Pkt) -> Vec<i32> {
    let mut r = Reader::new(p.body());
    let n = r.varint().unwrap_or(0);
    (0..n.max(0)).map_while(|_| r.varint().ok()).collect()
}
