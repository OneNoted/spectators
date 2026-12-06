//! A spectator's connection: handshake, server-list ping, login (with optional Mojang verification),
//! then the configuration/play loop in [`play`].

mod commands;
mod play;

use crate::access::Standing;
use crate::hub::Hub;
use crate::net::{FrameReader, FrameWriter};
use crate::protocol::codec::{offline_uuid, split_id, Reader};
use crate::protocol::crypto::{self, Cfb8, Property};
use crate::protocol::ids::{serverbound, PROTOCOL, VERSION_NAME};
use crate::protocol::packets as pk;
use crate::protocol::{Pkt, Text};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

/// Who a spectator is, as other clients see them.
#[derive(Clone, Debug)]
pub struct Identity {
    pub entity_id: i32,
    /// Local UUID (derived from the name, so it never collides with the subject's).
    pub uuid: u128,
    /// The verified account (or the offline UUID).
    pub profile: u128,
    pub name: String,
    /// Skin textures from the session server.
    pub properties: Vec<Property>,
}

impl Identity {
    pub fn tab_entry(&self, game_mode: i32) -> Pkt {
        pk::player_info_add(self.uuid, &self.name, &self.properties, game_mode, &Text::new(self.name.clone()).color("white"))
    }
}

pub async fn handle(hub: Arc<Hub>, stream: TcpStream, sid: u64, permit: tokio::sync::OwnedSemaphorePermit) -> Result<()> {
    stream.set_nodelay(true)?;
    let peer = stream.peer_addr().ok();
    let (read, write) = stream.into_split();
    let (mut rd, mut wr) = (FrameReader::new(read), FrameWriter::new(write));

    let handshake = tokio::time::timeout(Duration::from_secs(10), rd.read()).await??;
    let (id, body) = split_id(&handshake).context("empty packet")?;
    if id != 0 {
        return Ok(());
    }
    let mut r = Reader::new(body);
    let protocol = r.varint()?;
    r.string()?; // address
    r.u16()?; // port
    match r.varint()? {
        1 => return tokio::time::timeout(Duration::from_secs(10), status(&hub, rd, wr)).await?,
        2 | 3 => {}
        _ => return Ok(()),
    }

    let who = match tokio::time::timeout(Duration::from_secs(30), login(&hub, &mut rd, &mut wr, protocol)).await {
        Ok(Ok(Some(who))) => who,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(e)) => {
            tracing::info!("login from {peer:?} failed: {e:#}");
            return Ok(());
        }
        Err(_) => return Ok(()),
    };
    drop(permit);
    let standing = hub.access.standing(&who.name, who.profile);
    if !hub.add_member(sid, &who.name, who.profile, standing) {
        return Ok(());
    }
    tracing::info!("{} joined ({:?}, {} watching)", who.name, standing, hub.members.lock().unwrap().len());
    let name = who.name.clone();
    let result = play::Session::new(hub.clone(), sid, who, standing, wr).run(rd).await;
    hub.remove_member(sid);
    tracing::info!("{name} left ({} watching)", hub.members.lock().unwrap().len());
    result
}

async fn status(hub: &Hub, mut rd: FrameReader, mut wr: FrameWriter) -> Result<()> {
    loop {
        let packet = rd.read().await?;
        match split_id(&packet) {
            Some((0, _)) => wr.queue_raw(&pk::status_response(&hub.status_json())),
            Some((1, body)) => {
                wr.queue_raw(&pk::pong(Reader::new(body).i64().unwrap_or(0)));
                wr.flush().await?;
                return Ok(());
            }
            _ => return Ok(()),
        }
        wr.flush().await?;
    }
}

async fn refuse(wr: &mut FrameWriter, why: Text) -> Result<Option<Identity>> {
    wr.queue_raw(&pk::login_disconnect(&why));
    wr.flush().await?;
    Ok(None)
}

async fn login(hub: &Hub, rd: &mut FrameReader, wr: &mut FrameWriter, protocol: i32) -> Result<Option<Identity>> {
    let hello = rd.read().await?;
    let (id, body) = split_id(&hello).context("empty packet")?;
    if id != serverbound::login::HELLO {
        return Ok(None);
    }
    let claimed: String = Reader::new(body).string()?.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(16).collect();
    if protocol != PROTOCOL {
        return refuse(wr, Text::new(format!("This spectator cam runs Minecraft {VERSION_NAME}.")).color("yellow")).await;
    }
    if hub.members.lock().unwrap().len() >= hub.settings.max_spectators {
        return refuse(wr, Text::new("The spectator cam is full right now.").color("yellow")).await;
    }

    let (name, profile, properties) = if hub.settings.online_mode {
        let key = hub.server_key();
        let mut challenge = [0u8; 4];
        rand::thread_rng().fill_bytes(&mut challenge);
        wr.queue_raw(&pk::encryption_request(&key.public_der, &challenge));
        wr.flush().await?;
        let reply = rd.read().await?;
        let (id, body) = split_id(&reply).context("empty packet")?;
        if id != serverbound::login::KEY {
            bail!("expected an encryption response");
        }
        let Ok(verification) = hub.verifications.clone().try_acquire_owned() else { return Ok(None) };
        let mut r = Reader::new(body);
        let secret = key.decrypt(r.byte_array()?)?;
        if key.decrypt(r.byte_array()?)? != challenge {
            bail!("the client failed the encryption challenge");
        }
        rd.enable_encryption(Cfb8::new(&secret)?);
        wr.enable_encryption(Cfb8::new(&secret)?);
        let hash = crypto::server_hash("", &secret, &key.public_der);
        match crypto::has_joined(&hub.settings.session_server, &claimed, &hash, verification).await {
            Ok(p) => (p.name, p.id, p.properties),
            Err(e) => {
                tracing::info!("couldn't verify {claimed}: {e:#}");
                return refuse(wr, Text::new("Couldn't verify your Minecraft account. Try restarting your game.").color("yellow")).await;
            }
        }
    } else {
        (claimed.clone(), offline_uuid(&claimed), Vec::new())
    };
    let name = if name.is_empty() { "spectator".to_string() } else { name };

    wr.queue_raw(&pk::login_compression(crate::protocol::codec::COMPRESSION_THRESHOLD as i32));
    wr.flush().await?;
    wr.enable_compression();
    rd.enable_compression();
    let who = Identity { entity_id: hub.new_entity_id(), uuid: offline_uuid(&name), profile, name, properties };
    wr.queue_raw(&pk::login_finished(who.uuid, &who.name, &who.properties, rand::random()));
    wr.flush().await?;
    loop {
        let p = rd.read().await?;
        if split_id(&p).map(|(id, _)| id) == Some(serverbound::login::ACKNOWLEDGED) {
            return Ok(Some(who));
        }
    }
}

/// Approval states that let a spectator into the world.
fn can_watch(s: Standing) -> bool {
    matches!(s, Standing::Admin | Standing::Approved)
}
