//! The feed: a TCP link to a tap inside the subject's client, carrying the exact packets the server
//! sends it plus a little live state. See `feeders/` and README.md for the wire format.
//!
//! Frames (both directions): `[u32 length][u8 type][payload]`.

use crate::config::{FeedConfig, InjectConfig};
use crate::hub::Feed;
use crate::world::{Pose, Status};
use anyhow::{bail, Result};
use bytes::Bytes;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Messages from the tap.
mod kind {
    pub const HELLO: u8 = 1;
    pub const CONFIG: u8 = 2;
    pub const PLAY: u8 = 3;
    pub const POSE: u8 = 4;
    pub const STATUS: u8 = 5;
    pub const CHAT: u8 = 6;
    pub const HISTORY_DONE: u8 = 7;
    pub const POSITIONS: u8 = 8;
    pub const SWING: u8 = 9;
    pub const DIG: u8 = 10;
    pub const EQUIPMENT: u8 = 11;
    pub const OFFLINE: u8 = 12;
    pub const INVENTORY: u8 = 13;
    pub const TIME: u8 = 14;
    pub const CONTAINER: u8 = 15;
}
/// Requests to the tap.
pub const REQUEST_POSITIONS: u8 = 0x81;

const MAX_FRAME: usize = 64 * 1024 * 1024;

pub async fn run(hub: Arc<Feed>, cfg: FeedConfig) {
    let mut last_inject: Option<Instant> = None;
    loop {
        match TcpStream::connect(&cfg.addr).await {
            Ok(stream) => {
                tracing::info!("connected to the feed at {}", cfg.addr);
                let reason = match session(&hub, stream).await {
                    Ok(()) => "the feed closed".to_string(),
                    Err(e) => format!("feed error: {e}"),
                };
                tracing::info!("{reason}; reconnecting");
                hub.on_feed_lost(&reason);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(_) => {
                if let Some(inject) = &cfg.inject {
                    if last_inject.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                        last_inject = Some(Instant::now());
                        if let Err(e) = install_tap(inject, &cfg.addr).await {
                            tracing::debug!("couldn't install the tap yet: {e}");
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

async fn session(hub: &Arc<Feed>, stream: TcpStream) -> Result<()> {
    stream.set_nodelay(true)?;
    let (read, mut write) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Bytes>();
    hub.on_feed_connected(tx);
    let writer = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if write.write_all(&frame).await.is_err() {
                break;
            }
        }
    });
    let result = read_loop(hub, BufReader::with_capacity(1 << 20, read)).await;
    writer.abort();
    result
}

async fn read_loop(hub: &Arc<Feed>, mut r: BufReader<tokio::net::tcp::OwnedReadHalf>) -> Result<()> {
    loop {
        let len = match r.read_u32().await {
            Ok(n) => n as usize,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if len == 0 || len > MAX_FRAME {
            bail!("bad frame length {len}");
        }
        let kind = r.read_u8().await?;
        let mut buf = vec![0u8; len - 1];
        r.read_exact(&mut buf).await?;
        let payload = Bytes::from(buf);
        let json = || serde_json::from_slice::<serde_json::Value>(&payload).unwrap_or_default();
        match kind {
            kind::HELLO => hub.on_hello(&json()),
            kind::CONFIG => hub.on_config(payload),
            kind::PLAY => hub.on_play(payload),
            kind::POSE => {
                if let Some(p) = parse_pose(&payload) {
                    hub.on_pose(p);
                }
            }
            kind::STATUS => hub.on_status(parse_status(&json())),
            kind::CHAT => hub.on_chat(&json()),
            kind::HISTORY_DONE => hub.on_history_done(),
            kind::POSITIONS => hub.on_positions(&json()),
            kind::SWING => hub.on_swing(),
            kind::DIG => hub.on_dig(&json()),
            kind::EQUIPMENT => hub.on_equipment(&json()),
            kind::INVENTORY => hub.on_inventory(&json()),
            kind::CONTAINER => hub.on_container(&json()),
            kind::TIME => {
                if let Some(millis) = payload.get(..8).map(|b| u64::from_be_bytes(b.try_into().expect("eight bytes"))) {
                    hub.on_time(millis);
                }
            }
            kind::OFFLINE => hub.on_subject_offline(json()["reason"].as_str().unwrap_or("disconnected")),
            _ => {}
        }
    }
}

fn parse_pose(p: &[u8]) -> Option<Pose> {
    let mut r = crate::protocol::codec::Reader::new(p);
    Some(Pose { x: r.f64().ok()?, y: r.f64().ok()?, z: r.f64().ok()?, yaw: r.f32().ok()?, pitch: r.f32().ok()?, on_ground: r.bool().ok()? })
}

fn parse_status(v: &serde_json::Value) -> Status {
    Status {
        health: v["health"].as_f64().unwrap_or(20.0) as f32,
        food: v["food"].as_i64().unwrap_or(20) as i32,
        x: v["x"].as_f64().unwrap_or(0.0),
        y: v["y"].as_f64().unwrap_or(0.0),
        z: v["z"].as_f64().unwrap_or(0.0),
        dimension: v["dim"].as_str().unwrap_or_default().to_string(),
        held: v["held"].as_str().map(str::to_string),
        held_id: v["heldId"].as_str().map(str::to_string),
        ping: v["ping"].as_i64(),
        doing: v["doing"].as_str().and_then(short_line),
    }
}

/// A line of someone else's text, made safe to show: one line, no control or formatting
/// characters, and short enough for a label.
fn short_line(s: &str) -> Option<String> {
    const MAX: usize = 48;
    let words: Vec<&str> = s.split(|c: char| c.is_whitespace() || c.is_control() || c == '§').filter(|w| !w.is_empty()).collect();
    let line = words.join(" ");
    match line.chars().count() {
        0 => None,
        n if n > MAX => Some(format!("{}…", line.chars().take(MAX - 1).collect::<String>().trim_end())),
        _ => Some(line),
    }
}

#[test]
fn a_tap_can_say_what_its_subject_is_doing() {
    let status = |json: &str| parse_status(&serde_json::from_str(json).unwrap());
    assert_eq!(status(r#"{"health": 20}"#).doing, None, "older taps say nothing");
    assert_eq!(status(r#"{"doing": "mining diamonds"}"#).doing.as_deref(), Some("mining diamonds"));
    assert_eq!(status(r#"{"doing": "  "}"#).doing, None);
    assert_eq!(status(r#"{"doing": 7}"#).doing, None);
    // it ends up in a label next to other people's text: one plain line, and not a long one
    assert_eq!(status(r#"{"doing": "a\nb\u0007 §4c\t d"}"#).doing.as_deref(), Some("a b 4c d"));
    let long = status(&format!(r#"{{"doing": "{}"}}"#, "word ".repeat(40))).doing.unwrap();
    assert_eq!(long.chars().count(), 48);
    assert!(long.starts_with("word word") && long.ends_with("wo…"));
}

/// Ask a mineflayer bot's control panel to (re)load the tap. Harmless if it isn't ready yet.
async fn install_tap(cfg: &InjectConfig, addr: &str) -> Result<()> {
    let script = serde_json::to_string(&cfg.script.display().to_string())?;
    let port: u16 = addr
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse().ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| anyhow::anyhow!("feed address must include its tap port"))?;
    let code = format!(
        "const m = process.mainModule; const p = {script}; try {{ globalThis.spec?.close() }} catch {{}} delete m.constructor._cache[p]; globalThis.spec = m.require(p)(bot, {{ port: {port}, log }}); return \"tap loaded\""
    );
    let body = format!("js {code}");
    let request = format!(
        "POST /cmd HTTP/1.1\r\nHost: {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        cfg.control_panel,
        body.len()
    );
    let response = tokio::time::timeout(Duration::from_secs(10), async {
        let mut s = TcpStream::connect(&cfg.control_panel).await?;
        s.write_all(request.as_bytes()).await?;
        let mut out = Vec::new();
        s.read_to_end(&mut out).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&out).into_owned())
    })
    .await??;
    if response.contains("tap loaded") {
        tracing::info!("installed the tap in the bot");
        Ok(())
    } else {
        bail!("{}", response.split("\r\n\r\n").nth(1).unwrap_or("").trim())
    }
}
