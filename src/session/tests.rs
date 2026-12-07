//! Sessions against a scripted client, over a real socket: what is written around a switch between
//! the configuration and play states, where one packet in the wrong state disconnects a real client.

use super::handle;
use crate::config::{Config, NamedFeed};
use crate::hub::{Hub, Notice};
use crate::net::{FrameReader, FrameWriter};
use crate::protocol::codec::{packet, split_id, WireWrite};
use crate::protocol::ids::{config as C, login as L, play as P, serverbound as S, PROTOCOL};
use crate::protocol::packets as pk;
use crate::protocol::Text;
use anyhow::{ensure, Context, Result};
use bytes::{BufMut, Bytes, BytesMut};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

const OVERWORLD: &str = "minecraft:overworld";

struct Stage {
    _data: tempfile::TempDir,
    hub: Arc<Hub>,
}

impl Stage {
    /// A cam whose feeds are all live. No names: the single unnamed `[feed]`.
    fn new(feeds: &[&str]) -> Result<Self> {
        let data = tempfile::tempdir()?;
        let feeds = feeds.iter().map(|name| NamedFeed { name: name.to_string(), world: None, addr: String::new(), inject: None }).collect();
        let cfg = Config { data_dir: data.path().into(), online_mode: false, feeds, ..Default::default() };
        let hub = Arc::new(Hub::new(&cfg, None, None));
        for feed in &hub.feeds {
            feed.on_hello(
                &json!({"username": feed.name.as_deref().unwrap_or("bot"), "uuid": "00000000-0000-0000-0000-0000000000aa", "entityId": 7}),
            );
            let mut registry = packet(C::REGISTRY_DATA);
            registry.put_string("minecraft:dimension_type");
            registry.put_varint(1);
            registry.put_string(OVERWORLD);
            registry.put_bool(false); // no data: the client's built-in overworld
            feed.on_config(registry.freeze());
            let mut login = packet(P::LOGIN);
            login.put_i32(7);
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
        Ok(Stage { _data: data, hub })
    }

    /// Log a client in, up to where the session starts configuring it.
    async fn join(&self, name: &str) -> Result<Client> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let stream = TcpStream::connect(listener.local_addr()?).await?;
        let (served, _) = listener.accept().await?;
        let permit = Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
        tokio::spawn(handle(self.hub.clone(), served, 1, permit));

        let (read, write) = stream.into_split();
        let mut c = Client { rd: FrameReader::new(read), wr: FrameWriter::new(write) };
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
    assert!(mentions(&welcome, "bot-b") && !mentions(&welcome, "bot-a"));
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
