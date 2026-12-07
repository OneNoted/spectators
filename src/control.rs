//! A local control socket, so admins can manage the cam from a shell: `spectators ctl approve <player>`.
//! One command per connection: a line of words in, a line of text back.

use crate::hub::Hub;
use anyhow::{Context, Result};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
#[cfg(windows)]
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

pub const HELP: &str = "status | pending | approve <player> | deny <player> | revoke <player> | kick <player> | approved";

#[cfg(unix)]
pub async fn serve(hub: Arc<Hub>, path: &Path) -> Result<()> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    loop {
        let (stream, _) = listener.accept().await?;
        let hub = hub.clone();
        tokio::spawn(async move {
            let _ = handle(&hub, stream).await;
        });
    }
}

#[cfg(windows)]
pub async fn serve(hub: Arc<Hub>, path: &Path) -> Result<()> {
    let mut pipe = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(path)?;
    loop {
        pipe.connect().await?;
        let next = ServerOptions::new().reject_remote_clients(true).create(path)?;
        let client = std::mem::replace(&mut pipe, next);
        let hub = hub.clone();
        tokio::spawn(async move {
            let _ = handle(&hub, client).await;
        });
    }
}

async fn handle(hub: &Hub, stream: impl AsyncRead + AsyncWrite + Unpin) -> Result<()> {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = String::new();
    let mut reader = BufReader::new(read);
    reader.read_line(&mut line).await?;
    let reply = run(hub, line.trim());
    write.write_all(reply.as_bytes()).await?;
    write.write_all(b"\n").await?;
    // Keep the Windows pipe alive until the client has consumed its reply.
    #[cfg(windows)]
    {
        line.clear();
        let _ = reader.read_line(&mut line).await;
    }
    Ok(())
}

fn run(hub: &Hub, line: &str) -> String {
    let mut words = line.split_whitespace();
    let cmd = words.next().unwrap_or("");
    let arg = words.next().unwrap_or("");
    let need = |f: &dyn Fn(&str) -> Result<String>| {
        if arg.is_empty() {
            format!("usage: {cmd} <player>")
        } else {
            f(arg).unwrap_or_else(|e| e.to_string())
        }
    };
    match cmd {
        "status" => {
            let feeds = hub
                .feeds
                .iter()
                .map(|f| format!("{} is {}", f.label(), if f.world_ready() { "live" } else { "offline" }))
                .collect::<Vec<_>>()
                .join(", ");
            let connected = hub.connected();
            let who = if connected.is_empty() { String::new() } else { format!(": {}", connected.join(", ")) };
            let connecting = match hub.connecting() {
                0 => String::new(),
                n => format!(", {n} connecting"),
            };
            let stored = hub.archive().map_or(String::new(), |a| {
                let s = a.stats();
                let lost = match s.dropped {
                    0 => String::new(),
                    n => format!("; WARNING: {n} archive writes dropped because the write queue was full"),
                };
                format!(", {} written to the archive this run{lost}", s.puts)
            });
            format!(
                "{feeds}; {} connected{who}{connecting}; {} chunks loaded{stored}",
                connected.len(),
                hub.feeds.iter().map(|f| f.live_chunks()).sum::<usize>()
            )
        }
        "pending" => match hub.pending() {
            p if p.is_empty() => "nobody is waiting".into(),
            p => format!("waiting: {}", p.join(", ")),
        },
        "approved" => {
            let list: Vec<String> = hub.access.approved().into_iter().map(|a| format!("{} (by {})", a.name, a.by)).collect();
            if list.is_empty() {
                "nobody yet".into()
            } else {
                list.join(", ")
            }
        }
        "approve" => need(&|n| hub.decide(n, true, "console")),
        "deny" => need(&|n| hub.decide(n, false, "console")),
        "revoke" => need(&|n| hub.revoke(n)),
        "kick" => need(&|n| {
            hub.kick(n, "You were kicked from the spectator cam.");
            Ok(format!("kicked {n}"))
        }),
        _ => format!("commands: {HELP}"),
    }
}

/// `spectators ctl ...`: send one command to a running cam and print the answer.
pub async fn client(path: &Path, words: &[String]) -> Result<String> {
    #[cfg(unix)]
    let mut s = UnixStream::connect(path).await.with_context(|| format!("is spectators running? (couldn't reach {})", path.display()))?;
    #[cfg(windows)]
    let mut s = ClientOptions::new().open(path).with_context(|| format!("couldn't open control pipe {}", path.display()))?;
    s.write_all(format!("{}\n", words.join(" ")).as_bytes()).await?;
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).await?;
    Ok(out.trim_end().to_string())
}
