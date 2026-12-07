//! Sessions against a scripted client, over a real socket: what is written around a switch between
//! the configuration and play states, where one packet in the wrong state disconnects a real client.

use super::handle;
use crate::config::{AccessConfig, Config, NamedFeed};
use crate::hub::{Feed, Hub, Notice};
use crate::lobby::{self, layout};
use crate::net::{FrameReader, FrameWriter};
use crate::protocol::codec::{packet, split_id, Reader, WireWrite};
use crate::protocol::ids::{block, config as C, login as L, play as P, serverbound as S, PROTOCOL};
use crate::protocol::packets as pk;
use crate::protocol::Text;
use crate::world::{Pose, Status};
use anyhow::{ensure, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

const OVERWORLD: &str = "minecraft:overworld";

struct Stage {
    _data: tempfile::TempDir,
    hub: Arc<Hub>,
    sessions: AtomicU64,
}

impl Stage {
    /// A cam whose feeds are all live. No names: the single unnamed `[feed]`.
    fn new(feeds: &[&str]) -> Result<Self> {
        Self::with(feeds, AccessConfig::default())
    }
    fn with(feeds: &[&str], access: AccessConfig) -> Result<Self> {
        let data = tempfile::tempdir()?;
        let feeds = feeds.iter().map(|name| NamedFeed { name: name.to_string(), world: None, addr: String::new(), inject: None }).collect();
        let cfg = Config { data_dir: data.path().into(), online_mode: false, feeds, access, ..Default::default() };
        let hub = Arc::new(Hub::new(&cfg, None, None));
        hub.feeds.iter().for_each(|feed| Self::go_live(feed));
        Ok(Stage { _data: data, hub, sessions: AtomicU64::new(1) })
    }
    /// The feed's subject joins its server, and the tap has caught up.
    fn go_live(feed: &Feed) {
        // each feed's subject is its own player: bot-a is entity 7, bot-b is entity 8
        let (uuid, entity) = (format!("00000000-0000-0000-0000-0000000000a{:x}", 10 + feed.id), 7 + feed.id as i32);
        feed.on_hello(&json!({"username": feed.name.as_deref().unwrap_or("bot"), "uuid": uuid, "entityId": entity}));
        let mut registry = packet(C::REGISTRY_DATA);
        registry.put_string("minecraft:dimension_type");
        registry.put_varint(1);
        registry.put_string(OVERWORLD);
        registry.put_bool(false); // no data: the client's built-in overworld
        feed.on_config(registry.freeze());
        let mut login = packet(P::LOGIN);
        login.put_i32(entity);
        login.put_bool(false);
        login.put_varint(1);
        login.put_string(OVERWORLD);
        (0..3).for_each(|_| login.put_varint(8));
        login.put_slice(&[0, 1, 0]);
        login.put_varint(0);
        login.put_string(OVERWORLD);
        login.put_i64(0xaa);
        feed.on_play(login.freeze());
        feed.on_history_done();
    }

    /// Log a client in, up to where the session starts configuring it.
    async fn join(&self, name: &str) -> Result<Client> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let stream = TcpStream::connect(listener.local_addr()?).await?;
        let (served, _) = listener.accept().await?;
        let permit = Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
        tokio::spawn(handle(self.hub.clone(), served, self.sessions.fetch_add(1, Ordering::Relaxed), permit));

        let (read, write) = stream.into_split();
        let capture =
            std::env::var_os("SPECTATORS_CAPTURE").map(|path| std::fs::File::options().create(true).append(true).open(path)).transpose()?;
        let mut c = Client { rd: FrameReader::new(read), wr: FrameWriter::new(write), state: "login", capture };
        let mut handshake = packet(0);
        handshake.put_varint(PROTOCOL);
        handshake.put_string("localhost");
        handshake.put_u16(25565);
        handshake.put_varint(2);
        c.send(handshake).await?;
        let mut hello = packet(S::login::HELLO);
        hello.put_string(name);
        hello.put_uuid(0);
        c.send(hello).await?;
        ensure!(c.next().await?.0 == L::COMPRESSION);
        c.rd.enable_compression();
        c.wr.enable_compression();
        ensure!(c.next().await?.0 == L::FINISHED);
        c.send(packet(S::login::ACKNOWLEDGED)).await?;
        Ok(c)
    }

    /// Half a minute goes by: keep-alives fall due and other spectators chat.
    async fn linger(&self) {
        tokio::time::pause();
        for _ in 0..3 {
            let _ = self.hub.notice_tx.send(Notice::Chat(pk::system_chat(&Text::new("hello"))));
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        tokio::time::resume();
    }
}

struct Client {
    rd: FrameReader,
    wr: FrameWriter,
    /// The protocol state the next packet is read in.
    state: &'static str,
    /// `SPECTATORS_CAPTURE=<file>`: everything the session sends, as `<state> <packet id> <hex>`
    /// lines, for `tools/vanilla/Decode.java` to read back with the game's own codecs.
    capture: Option<std::fs::File>,
}

impl Client {
    async fn send(&mut self, packet: BytesMut) -> Result<()> {
        self.wr.queue_raw(&packet);
        Ok(self.wr.flush().await?)
    }
    async fn command(&mut self, line: &str) -> Result<()> {
        let mut p = packet(S::play::CHAT_COMMAND);
        p.put_string(line);
        self.send(p).await
    }
    async fn next(&mut self) -> Result<(i32, Bytes)> {
        let raw = tokio::time::timeout(Duration::from_secs(20), self.rd.read()).await.context("the session went quiet")??;
        let (id, body) = split_id(&raw).context("an empty packet")?;
        if let Some(file) = &mut self.capture {
            use std::io::Write;
            let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
            writeln!(file, "{} {id} {hex}", self.state)?;
        }
        self.state = match (self.state, id) {
            ("login", L::FINISHED) | ("play", P::START_CONFIGURATION) => "config",
            ("config", C::FINISH_CONFIGURATION) => "play",
            (state, _) => state,
        };
        Ok((id, raw.slice_ref(body)))
    }
    /// Read up to the next packet with this id: the ids that came before it, and its body.
    async fn until(&mut self, id: i32) -> Result<(Vec<i32>, Bytes)> {
        let mut before = Vec::new();
        loop {
            let (next, body) = self.next().await?;
            if next == id {
                return Ok((before, body));
            }
            before.push(next);
        }
    }
    /// Read up to and including the next packet with this id, keeping them all.
    async fn through(&mut self, id: i32) -> Result<Vec<(i32, Bytes)>> {
        let mut seen = Vec::new();
        loop {
            seen.push(self.next().await?);
            if seen.last().is_some_and(|(next, _)| *next == id) {
                return Ok(seen);
            }
        }
    }
    /// Read up to the next packet with this id that mentions `word`: the ids that came before it.
    async fn until_mention(&mut self, id: i32, word: &str) -> Result<Vec<i32>> {
        let mut before = Vec::new();
        loop {
            let (next, body) = self.next().await?;
            if next == id && mentions(&body, word) {
                return Ok(before);
            }
            before.push(next);
        }
    }
    /// Arrive in the hub: finish configuring, and read the scene up to its greeting in chat.
    async fn arrive(&mut self) -> Result<Vec<(i32, Bytes)>> {
        self.until(C::FINISH_CONFIGURATION).await?;
        self.finish().await?;
        self.through(P::SYSTEM_CHAT).await
    }
    /// Follow a reconfiguration through to the next world's `login`.
    async fn switch(&mut self) -> Result<Vec<i32>> {
        let (before, _) = self.until(P::START_CONFIGURATION).await?;
        self.acknowledge().await?;
        self.until(C::FINISH_CONFIGURATION).await?;
        self.finish().await?;
        ensure!(self.next().await?.0 == P::LOGIN);
        Ok(before)
    }
    /// Report standing somewhere, as a client does when its player moves.
    async fn walk(&mut self, to: Pose) -> Result<()> {
        let mut p = packet(S::play::MOVE_PLAYER_POS);
        p.put_f64(to.x);
        p.put_f64(to.y);
        p.put_f64(to.z);
        p.put_u8(1);
        self.send(p).await
    }
    /// Answer `finish_configuration`, as a client does once it has applied the registries.
    async fn finish(&mut self) -> Result<()> {
        self.send(packet(S::config::FINISH_CONFIGURATION)).await
    }
    /// Answer `start_configuration`.
    async fn acknowledge(&mut self) -> Result<()> {
        self.send(packet(S::play::CONFIGURATION_ACKNOWLEDGED)).await
    }
}

fn mentions(body: &[u8], word: &str) -> bool {
    body.windows(word.len()).any(|w| w == word.as_bytes())
}
/// The packets with this id that mention `word`.
fn mentioning<'a>(packets: &'a [(i32, Bytes)], id: i32, word: &str) -> Vec<&'a Bytes> {
    packets.iter().filter(|(i, body)| *i == id && mentions(body, word)).map(|(_, body)| body).collect()
}
/// The block states a run of packets sets, in order.
fn blocks_set(packets: &[(i32, Bytes)]) -> Vec<u32> {
    packets
        .iter()
        .filter(|(id, _)| *id == P::BLOCK_UPDATE)
        .filter_map(|(_, body)| Reader::new(&body[8..]).varint().ok())
        .map(|s| s as u32)
        .collect()
}

#[tokio::test]
async fn nothing_is_written_between_a_terminal_packet_and_its_answer() -> Result<()> {
    let stage = Stage::new(&[])?;
    let mut c = stage.join("viewer").await?;

    // The client reads play packets from `finish_configuration` on, however long it takes to
    // answer: a configuration keep-alive sent meanwhile is read as some play packet.
    assert_eq!(c.until(C::FINISH_CONFIGURATION).await?.0, [C::REGISTRY_DATA]);
    stage.linger().await;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN, "the first thing after finish_configuration is the world");

    // And configuration packets from `start_configuration` on.
    c.command("lobby").await?;
    c.until(P::START_CONFIGURATION).await?;
    stage.linger().await;
    c.acknowledge().await?;
    assert_eq!(c.until(C::FINISH_CONFIGURATION).await?.0, [C::REGISTRY_DATA], "only the registries follow start_configuration");
    stage.linger().await;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN);

    // Back in play, the keep-alives resume.
    stage.linger().await;
    assert!(c.until(P::KEEP_ALIVE).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn viewers_pick_a_feed_in_the_lobby_and_return_there_when_it_drops() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let mut c = stage.join("viewer").await?;
    c.until(C::FINISH_CONFIGURATION).await?;
    c.finish().await?;
    let (_, picker) = c.until(P::SYSTEM_CHAT).await?;
    assert!(mentions(&picker, "/watch bot-a") && mentions(&picker, "/watch bot-b"), "the lobby offers every live feed");
    assert!(stage.hub.feeds.iter().all(|f| f.watchers.state().is_empty()));
    assert_eq!(stage.hub.connected(), ["viewer (in the lobby)"], "someone who is only in the lobby is connected too");

    c.command("watch bot-b").await?;
    c.until(P::START_CONFIGURATION).await?;
    c.acknowledge().await?;
    c.until(C::FINISH_CONFIGURATION).await?;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN);
    let (_, welcome) = c.until(P::SYSTEM_CHAT).await?;
    assert!(mentions(&welcome, " bot-b") && mentions(&welcome, "Hop to bot-a"), "the menu is bot-b's, with a way over to bot-a");
    c.command("menu").await?; // answered once the viewer has fully entered
    c.until(P::SYSTEM_CHAT).await?;
    assert!(stage.hub.feeds[0].watchers.state().is_empty() && !stage.hub.feeds[1].watchers.state().is_empty());
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-b)"]);

    stage.hub.feeds[1].on_feed_lost("the tap closed");
    c.until(P::START_CONFIGURATION).await?;
    c.acknowledge().await?;
    c.until(C::FINISH_CONFIGURATION).await?;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN);
    let (_, picker) = c.until(P::SYSTEM_CHAT).await?;
    assert!(mentions(&picker, "/watch bot-a") && !mentions(&picker, "/watch bot-b"), "only the feed that is still live can be chosen");
    assert!(stage.hub.feeds.iter().all(|f| f.watchers.state().is_empty()));
    Ok(())
}

#[tokio::test]
async fn a_gate_takes_a_viewer_to_its_feed_and_sets_them_down_in_front_of_it() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let mut c = stage.join("viewer").await?;
    c.arrive().await?;
    let gate = layout::gates(2)[1];

    // Walking around the plaza, and up to a gate, goes nowhere.
    c.walk(lobby::SPAWN).await?;
    c.walk(gate.front(1.0)).await?;
    c.command("menu").await?;
    assert!(!c.until(P::SYSTEM_CHAT).await?.0.contains(&P::START_CONFIGURATION));

    // Into the second gate: the second feed.
    c.walk(gate.front(0.0)).await?;
    c.switch().await?;
    let (_, welcome) = c.until(P::SYSTEM_CHAT).await?;
    assert!(mentions(&welcome, " bot-b") && mentions(&welcome, "Hop to bot-a"), "the menu is bot-b's, with a way over to bot-a");
    c.command("menu").await?; // answered once the viewer has fully entered
    c.until(P::SYSTEM_CHAT).await?;
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-b)"]);

    // Back in the hub they step out of the gate they went in by, facing the plaza.
    c.command("lobby").await?;
    c.switch().await?;
    let (_, position) = c.until(P::PLAYER_POSITION).await?;
    let mut r = Reader::new(&position);
    r.varint()?;
    let out = gate.front(2.5);
    assert_eq!((r.f64()?, r.f64()?, r.f64()?), (out.x, out.y, out.z));
    assert_eq!(stage.hub.connected(), ["viewer (in the lobby)"]);
    Ok(())
}

#[tokio::test]
async fn a_dark_gate_is_a_doorway_until_its_feed_comes_back() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    stage.hub.feeds[0].on_feed_lost("the tap closed");
    let mut c = stage.join("viewer").await?;
    let scene = c.arrive().await?;
    // The scene says which gate is which, and which of them is lit.
    assert_eq!(mentioning(&scene, P::SET_ENTITY_DATA, "bot-a").len(), 1);
    assert!(mentions(mentioning(&scene, P::SET_ENTITY_DATA, "bot-a")[0], "offline"));
    assert!(mentions(mentioning(&scene, P::SET_ENTITY_DATA, "bot-b")[0], "live"));
    assert_eq!(mentioning(&scene, P::SET_SCORE, "offline").len(), 1, "the board lists the dark feed");

    // Standing in the dark gate: a word about why, and nothing else.
    let gate = layout::gates(2)[0];
    c.walk(gate.front(0.0)).await?;
    let before = c.until_mention(P::SET_ACTION_BAR_TEXT, "bot-a is offline").await?;
    assert!(!before.contains(&P::START_CONFIGURATION) && !before.contains(&P::PLAYER_POSITION));
    c.command("menu").await?;
    assert!(!c.until(P::SYSTEM_CHAT).await?.0.contains(&P::START_CONFIGURATION));

    // The feed comes back while they stand there: the gate lights up around them, and takes them.
    Stage::go_live(&stage.hub.feeds[0]);
    let lit = c.through(P::START_CONFIGURATION).await?;
    assert_eq!(blocks_set(&lit), [block::NETHER_PORTAL_X; 6]);
    assert_eq!(mentioning(&lit, P::SET_ENTITY_DATA, "live").len(), 1);
    c.acknowledge().await?;
    c.until(C::FINISH_CONFIGURATION).await?;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN);
    c.command("menu").await?;
    c.until_mention(P::SYSTEM_CHAT, "/lobby").await?;
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-a)"]);
    Ok(())
}

#[tokio::test]
async fn the_hub_keeps_up_with_its_feeds() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let doing = |what: &str| Status { health: 20.0, food: 20, doing: Some(what.to_string()), ..Default::default() };
    stage.hub.feeds[0].on_status(doing("mining diamonds"));
    let mut c = stage.join("viewer").await?;
    let scene = c.arrive().await?;
    assert!(mentions(mentioning(&scene, P::SET_ENTITY_DATA, "bot-a")[0], "mining diamonds"));
    assert_eq!(mentioning(&scene, P::SET_SCORE, "live").len(), 2, "the board lists both feeds");

    // What the subject is doing changes: its gate says so.
    stage.hub.feeds[0].on_status(doing("smelting iron"));
    c.until_mention(P::SET_ENTITY_DATA, "smelting iron").await?;

    // Someone starts watching the other feed: its gate and the board count them.
    let mut friend = stage.join("friend").await?;
    friend.arrive().await?;
    friend.command("watch bot-b").await?;
    friend.switch().await?;
    c.until_mention(P::SET_ENTITY_DATA, "1 watching").await?;
    c.until_mention(P::SET_SCORE, "1 watching").await?;

    // A feed drops: its gate goes dark, for someone who is only looking on.
    stage.hub.feeds[0].on_feed_lost("the tap closed");
    let dark = c.through(P::SET_SCORE).await?;
    assert_eq!(blocks_set(&dark), [block::AIR; 6]);
    assert_eq!(mentioning(&dark, P::SET_ENTITY_DATA, "offline").len(), 1);
    assert!(mentions(&dark.last().expect("the board's line").1, "offline"));
    assert_eq!(stage.hub.connected(), ["viewer (in the lobby)", "friend (watching bot-b)"]);
    Ok(())
}

#[tokio::test]
async fn someone_waiting_for_approval_is_turned_back_at_a_gate_and_told_little() -> Result<()> {
    let stage = Stage::with(&["bot-a"], AccessConfig { require_approval: true, ..Default::default() })?;
    stage.hub.access.approve("friend", 0, "test")?;
    let feed = &stage.hub.feeds[0];
    feed.on_status(Status { health: 20.0, food: 20, doing: Some("mining diamonds".into()), ..Default::default() });
    let mut friend = stage.join("friend").await?;
    friend.until(C::FINISH_CONFIGURATION).await?;
    friend.finish().await?;
    assert_eq!(friend.next().await?.0, P::LOGIN, "let straight in to the only feed");
    friend.command("menu").await?;
    friend.until_mention(P::SYSTEM_CHAT, "/lobby").await?;

    // The stranger sees who is behind the gate and that they're online: not what they're doing,
    // nor that anyone is watching.
    let mut c = stage.join("stranger").await?;
    let scene = c.arrive().await?;
    assert_eq!(mentioning(&scene, P::SET_ENTITY_DATA, "bot-a").len(), 2, "the title and the gate");
    assert!(mentioning(&scene, P::SET_ENTITY_DATA, "mining").is_empty() && mentioning(&scene, P::SET_ENTITY_DATA, "watching").is_empty());
    assert!(mentioning(&scene, P::SET_SCORE, "watching").is_empty());
    let told = lobby::plaques(&stage.hub, false);
    assert!(told[0].live && told[0].doing.is_none() && told[0].watchers == 0);
    let approved = lobby::plaques(&stage.hub, true);
    assert_eq!((approved[0].doing.as_deref(), approved[0].watchers), (Some("mining diamonds"), 1));

    // The lit gate sets them back down on the plaza.
    let gate = layout::gates(1)[0];
    c.walk(gate.front(0.0)).await?;
    let (before, position) = c.until(P::PLAYER_POSITION).await?;
    assert!(!before.contains(&P::START_CONFIGURATION));
    let mut r = Reader::new(&position);
    r.varint()?;
    let out = gate.front(2.5);
    assert_eq!((r.f64()?, r.f64()?, r.f64()?), (out.x, out.y, out.z));
    c.until_mention(P::SET_ACTION_BAR_TEXT, "let you in").await?;
    c.command("menu").await?;
    assert!(!c.until(P::SYSTEM_CHAT).await?.0.contains(&P::START_CONFIGURATION));
    assert_eq!(stage.hub.connected(), ["friend (watching bot-a)", "stranger (waiting for approval)"]);

    // A dark gate is a doorway for them as for anyone. When it lights up around them, out they go.
    feed.on_feed_lost("the tap closed");
    c.until(P::BLOCK_UPDATE).await?;
    c.walk(gate.front(0.0)).await?;
    let before = c.until_mention(P::SET_ACTION_BAR_TEXT, "bot-a is offline").await?;
    assert!(!before.contains(&P::PLAYER_POSITION));
    Stage::go_live(feed);
    let (before, _) = c.until(P::PLAYER_POSITION).await?;
    assert!(!before.contains(&P::START_CONFIGURATION));
    c.until_mention(P::SET_ACTION_BAR_TEXT, "let you in").await?;
    Ok(())
}

#[tokio::test]
async fn a_gate_that_flickers_still_takes_whoever_stepped_into_it() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let mut c = stage.join("viewer").await?;
    c.arrive().await?;
    // The feed drops, someone steps into its gate, and it is back before the hub has looked
    // again: the gate never went dark on their client, and it still has to take them.
    let (feed, gate) = (&stage.hub.feeds[0], layout::gates(2)[0]);
    feed.on_feed_lost("the tap closed");
    c.walk(gate.front(0.0)).await?;
    c.until_mention(P::SET_ACTION_BAR_TEXT, "bot-a is offline").await?;
    Stage::go_live(feed);
    c.switch().await?;
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-a)"]);
    Ok(())
}

/// A `map_item_data` packet: which map (counted from the first gate's first), the arrow on it if
/// there is one, and the part of the picture it redraws (its corner, its width and its colours).
type MapData = (usize, Option<(i8, i8, u8)>, Option<((usize, usize), usize, Vec<u8>)>);
fn map_data(body: &[u8]) -> Result<MapData> {
    let mut r = Reader::new(body);
    let map = usize::try_from(r.varint()? - 1_999_000_000)?;
    ensure!((r.u8()?, r.bool()?, r.bool()?) == (0, true, true), "one pixel per block, locked, with its decorations");
    let arrow = match r.varint()? {
        0 => None,
        1 => {
            ensure!(r.varint()? == 0, "a player's arrow");
            let arrow = (r.u8()? as i8, r.u8()? as i8, r.u8()?);
            ensure!(!r.bool()?, "without a name");
            Some(arrow)
        }
        n => anyhow::bail!("{n} arrows on one map"),
    };
    let patch = match r.u8()? {
        0 => None,
        width => {
            let (height, x, y) = (r.u8()?, r.u8()?, r.u8()?);
            let colors = r.byte_array()?.to_vec();
            ensure!(colors.len() == usize::from(width) * usize::from(height));
            Some(((usize::from(x), usize::from(y)), usize::from(width), colors))
        }
    };
    ensure!(r.pos == body.len());
    Ok((map, arrow, patch))
}
/// Lay the map packets in a run over the pictures a client holds (256 pixels square for each gate).
fn redraw(pictures: &mut [Vec<u8>], packets: &[(i32, Bytes)]) -> Result<Vec<MapData>> {
    let mut seen = Vec::new();
    for (_, body) in packets.iter().filter(|(id, _)| *id == P::MAP_ITEM_DATA) {
        let data = map_data(body)?;
        if let (map, _, Some(((x, y), width, colors))) = &data {
            let (left, top) = (map % 2 * 128 + x, map % 4 / 2 * 128 + y);
            for (i, color) in colors.iter().enumerate() {
                pictures[map / 4][(top + i / width) * 256 + left + i % width] = *color;
            }
        }
        seen.push(data);
    }
    Ok(seen)
}

#[tokio::test]
async fn the_maps_beside_the_gates_show_where_each_subject_is() -> Result<()> {
    let stage = Stage::with(&["bot-a", "bot-b"], AccessConfig { require_approval: true, ..Default::default() })?;
    stage.hub.access.approve("friend", 0, "test")?;
    // bot-a's server has sent it some land (the hub's own island will do), and it stands on it.
    let feed = &stage.hub.feeds[0];
    lobby::island::chunks(-64, 24, 0, &[]).iter().for_each(|chunk| feed.on_play(chunk.raw.clone()));
    let stand = |yaw: f32| Pose { x: 0.5, y: 101.0, z: 3.5, yaw, pitch: 0.0, on_ground: true };
    feed.on_pose(stand(90.0));
    let mut painter = lobby::maps::Painter::default();
    painter.paint(feed);
    let drawn = |feed: &Feed| feed.map.lock().unwrap().as_ref().map(|picture| picture.pixels.clone());
    let land = drawn(feed).context("bot-a's map is drawn")?;
    assert!(land.iter().filter(|p| **p != 0).count() > 700, "an island some thirty blocks across");
    assert_eq!(drawn(&stage.hub.feeds[1]), None, "bot-b has no land yet");

    // Someone who may watch finds four maps beside each gate: bot-a's land, with its arrow on the
    // south-east map, and blank ones for bot-b.
    let mut friend = stage.join("friend").await?;
    let scene = friend.arrive().await?;
    let mut held = vec![vec![0; 256 * 256]; 2];
    let maps = redraw(&mut held, &scene)?;
    assert_eq!(maps.iter().map(|(map, ..)| *map).collect::<Vec<_>>(), (0..8).collect::<Vec<_>>());
    assert!(held[0] == land && held[1].iter().all(|p| *p == 0));
    let arrows: Vec<_> = maps.iter().filter_map(|(map, arrow, _)| arrow.map(|a| (*map, a))).collect();
    assert_eq!(arrows, [(3, (-127, -121, 4))]);

    // The subject turns: only its arrow is sent again.
    feed.on_pose(stand(180.0));
    let (before, body) = friend.until(P::MAP_ITEM_DATA).await?;
    assert_eq!(map_data(&body)?, (3, Some((-127, -121, 8)), None));
    assert!(!before.contains(&P::ADD_ENTITY));

    // A block goes up next to it: that pixel and the one south of it (now in its shade), no more.
    feed.on_play(pk::block_update(-3, 101, 3, block::OBSIDIAN).raw.clone());
    painter.paint(feed);
    let changed = [(friend.until(P::MAP_ITEM_DATA).await?.1)].map(|body| (P::MAP_ITEM_DATA, body));
    let sent = redraw(&mut held, &changed)?;
    assert!(matches!(&sent[..], [(2, None, Some(((125, 3), 1, colors)))] if colors.len() == 2), "{sent:?}");
    assert!(held[0] == drawn(feed).unwrap() && held[0] != land);

    // The feed drops: the picture stays, as where it was last seen, and the arrow goes.
    feed.on_feed_lost("the tap closed");
    painter.paint(feed);
    assert_eq!(map_data(&friend.until(P::MAP_ITEM_DATA).await?.1)?, (3, None, None));

    // Someone still waiting to be let in is shown no maps at all.
    let mut stranger = stage.join("stranger").await?;
    let bare = stranger.arrive().await?;
    assert!(bare.iter().all(|(id, _)| *id != P::MAP_ITEM_DATA));
    let frames = |packets: &[(i32, Bytes)]| packets.iter().filter(|(id, _)| *id == P::ADD_ENTITY).count();
    assert_eq!(frames(&scene), frames(&bare) + 8);
    Ok(())
}

#[tokio::test]
async fn right_clicking_a_container_shows_what_the_subject_last_saw_in_it() -> Result<()> {
    let stage = Stage::new(&[])?;
    let mut c = stage.join("viewer").await?;
    c.until(C::FINISH_CONFIGURATION).await?;
    c.finish().await?;
    assert_eq!(c.next().await?.0, P::LOGIN);
    c.command("menu").await?; // answered once the viewer has fully entered
    c.until(P::SYSTEM_CHAT).await?;

    // the subject opened a barrel: 27 slots of its own in a window of 63
    let stone = pk::item_stack(1, 64).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut slots = vec!["00".to_string(); 27];
    slots[4] = stone;
    stage.hub.feeds[0]
        .on_container(&json!({"t": 1000, "at": [3, 70, -2], "block": "barrel", "menu": 2, "size": 63, "title": "Barrel", "slots": slots}));

    let use_on = |x: i32, y: i32, z: i32| {
        let mut p = packet(S::play::USE_ITEM_ON);
        p.put_varint(0);
        p.put_i64(crate::protocol::codec::block_pos(x, y, z));
        p.put_varint(1);
        (0..3).for_each(|_| p.put_f32(0.5));
        p.put_slice(&[0, 0]);
        p.put_varint(7);
        p
    };
    c.send(use_on(3, 71, -2)).await?; // some other block: nothing to show
    c.send(use_on(3, 70, -2)).await?;
    let (_, opened) = c.until(P::OPEN_SCREEN).await?;
    assert!(mentions(&opened, "Barrel") && mentions(&opened, "bot"), "the title says what it is and who saw it");
    let (id, body) = c.next().await?;
    assert_eq!(id, P::CONTAINER_SET_CONTENT);
    let mut r = crate::protocol::codec::Reader::new(&body);
    assert_eq!((r.varint()?, r.varint()? > 0, r.varint()?), (1, true, 63), "the whole window, with the viewer's own empty slots");

    // the view is read-only: a click is answered with the contents as they were
    let mut click = packet(S::play::CONTAINER_CLICK);
    click.put_varint(1);
    c.send(click).await?;
    assert_eq!(c.until(P::CONTAINER_SET_CONTENT).await?.0.iter().filter(|&&id| id == P::OPEN_SCREEN).count(), 0);
    Ok(())
}

/// A feed's subject stands here, with the chunk under it loaded.
fn stand(feed: &Feed, x: f64, z: f64) {
    feed.on_pose(Pose { x, y: 64.0, z, ..Default::default() });
    feed.on_play(pk::chunk((x as i32) >> 4, (z as i32) >> 4, [None].into_iter(), 0).raw.clone());
}
/// The server tells a feed's subject that a block changed.
fn set_block(feed: &Feed, x: i32, z: i32, state: i32) {
    let mut p = packet(P::BLOCK_UPDATE);
    p.put_i64(crate::protocol::codec::block_pos(x, 64, z));
    p.put_varint(state);
    feed.on_play(p.freeze());
}
/// The entity a packet is about, for the packets that start with one.
fn entity(body: &[u8]) -> i32 {
    Reader::new(body).varint().unwrap_or(-1)
}
/// Go from the hub to a feed, and read up to the last line of the world's welcome.
async fn watch(c: &mut Client, feed: &str) -> Result<()> {
    c.arrive().await?;
    c.command(&format!("watch {feed}")).await?;
    c.switch().await?;
    c.until_mention(P::SYSTEM_CHAT, feed).await?;
    Ok(())
}

#[tokio::test]
async fn subjects_in_one_world_are_shown_to_each_others_spectators() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let (a, b) = (&stage.hub.feeds[0], &stage.hub.feeds[1]);
    stand(a, 0.0, 0.0);
    stand(b, 40.0, 0.0);
    b.on_play(pk::chunk(0, 0, [None].into_iter(), 0).raw.clone()); // bot-b has bot-a's chunk loaded too

    let mut c = stage.join("viewer").await?;
    watch(&mut c, "bot-a").await?;
    // bot-b is out of bot-a's sight: its player comes from its own feed, and so does its terrain
    let arrival = c.through(P::LEVEL_CHUNK_WITH_LIGHT).await?;
    assert!(arrival.iter().any(|(id, body)| *id == P::ADD_ENTITY && entity(body) == 8), "bot-b stands in the world");
    assert_eq!(mentioning(&arrival, P::SYSTEM_CHAT, "/hop bot-b").len(), 1, "and the viewer is told how to get to it");
    let mut chunks: Vec<_> = arrival.iter().filter(|(id, _)| *id == P::LEVEL_CHUNK_WITH_LIGHT).map(|(_, body)| body.slice(..8)).collect();
    chunks.push(c.until(P::LEVEL_CHUNK_WITH_LIGHT).await?.1.slice(..8));
    chunks.sort();
    assert_eq!(chunks, [&[0, 0, 0, 0, 0, 0, 0, 0][..], &[0, 0, 0, 2, 0, 0, 0, 0]], "what either subject has loaded");

    // A change where only bot-b is arrives from its feed. Where both are, bot-a's feed tells it
    // once: the same change from bot-b's is left out.
    set_block(b, 40, 0, 5);
    assert_eq!(blocks_set(&c.through(P::BLOCK_UPDATE).await?), [5]);
    set_block(b, 3, 3, 6);
    set_block(a, 3, 3, 6);
    set_block(b, 41, 0, 7);
    let mut changes = c.through(P::BLOCK_UPDATE).await?;
    changes.extend(c.through(P::BLOCK_UPDATE).await?);
    assert_eq!(blocks_set(&changes), [6, 7]);

    // bot-b walks: its feed moves the player we placed
    b.on_pose(Pose { x: 41.0, y: 64.0, z: 0.0, ..Default::default() });
    assert_eq!(entity(&c.until(P::TELEPORT_ENTITY).await?.1), 8);

    // bot-b comes into bot-a's sight: the server's own player replaces ours, and bot-b's feed
    // stops moving it. When it leaves again, ours is back.
    a.on_play(pk::add_entity(8, 0xab, crate::protocol::ids::entity_type::PLAYER, 20.0, 64.0, 0.0, 0.0, 0.0).raw.clone());
    let (before, real) = c.until(P::ADD_ENTITY).await?;
    assert!(before.contains(&P::REMOVE_ENTITIES) && entity(&real) == 8);
    b.on_pose(Pose { x: 21.0, y: 64.0, z: 0.0, ..Default::default() });
    a.on_play(pk::remove_entities(&[8]).raw.clone());
    let (before, ours) = c.until(P::ADD_ENTITY).await?;
    assert!(before.contains(&P::REMOVE_ENTITIES) && !before.contains(&P::TELEPORT_ENTITY) && entity(&ours) == 8);

    // bot-b goes offline: it leaves the world, and the viewer stays with bot-a
    b.on_feed_lost("the tap closed");
    let (_, gone) = c.until(P::REMOVE_ENTITIES).await?;
    assert_eq!(Reader::new(&gone).varint().and(Reader::new(&gone[1..]).varint()), Ok(8));
    c.command("menu").await?;
    assert!(!c.until_mention(P::SYSTEM_CHAT, "bot-a").await?.contains(&P::START_CONFIGURATION));
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-a)"]);
    Ok(())
}

#[tokio::test]
async fn a_hop_goes_straight_to_the_next_subject_and_keeps_the_view() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let mut c = stage.join("viewer").await?;
    watch(&mut c, "bot-a").await?;

    // riding bot-a's camera, hop: the viewer arrives riding bot-b's
    c.command("follow").await?;
    assert_eq!(entity(&c.until(P::SET_CAMERA).await?.1), 7);
    c.command("hop").await?;
    c.switch().await?;
    assert_eq!(entity(&c.until(P::SET_CAMERA).await?.1), 8);
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-b)"]);

    // punching another subject is a hop to it
    let mut punch = packet(S::play::ATTACK);
    punch.put_varint(7);
    c.send(punch).await?;
    c.switch().await?;
    assert_eq!(entity(&c.until(P::SET_CAMERA).await?.1), 7);
    assert_eq!(stage.hub.connected(), ["viewer (watching bot-a)"]);

    // with nobody to hop to, the viewer stays where they are
    stage.hub.feeds[1].on_feed_lost("the tap closed");
    c.command("hop").await?;
    assert!(!c.until_mention(P::SYSTEM_CHAT, "Nobody else").await?.contains(&P::START_CONFIGURATION));
    Ok(())
}

#[tokio::test]
async fn any_live_subjects_inventory_opens_from_where_the_viewer_is() -> Result<()> {
    let stage = Stage::new(&["bot-a", "bot-b"])?;
    let mut c = stage.join("viewer").await?;
    watch(&mut c, "bot-a").await?;
    c.command("menu").await?; // answered once the viewer has fully entered, bot-b's company included
    c.until_mention(P::SYSTEM_CHAT, "/follow").await?;

    let stone = pk::item_stack(1, 64).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let carrying = |n: usize| json!({"slots": (0..46).map(|i| if i < n { stone.clone() } else { "00".into() }).collect::<Vec<_>>()});
    stage.hub.feeds[1].on_inventory(&carrying(1));
    c.command("inv bot-b").await?;
    let (_, opened) = c.until(P::OPEN_SCREEN).await?;
    assert!(mentions(&opened, "bot-b") && !mentions(&opened, "bot-a"));
    let (id, first) = c.next().await?;
    assert_eq!(id, P::CONTAINER_SET_CONTENT);
    // it is live: what bot-b picks up shows while the window is open
    stage.hub.feeds[1].on_inventory(&carrying(12));
    let (before, second) = c.until(P::CONTAINER_SET_CONTENT).await?;
    assert!(!before.contains(&P::OPEN_SCREEN) && second.len() > first.len());
    Ok(())
}
