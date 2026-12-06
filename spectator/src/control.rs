//! A local control socket, so admins can manage the cam from a shell: `mcspectate ctl approve <player>`.
//! One command per connection: a line of words in, a line of text back.

use crate::hub::Hub;
use anyhow::{Context, Result};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub const HELP: &str = "status | pending | approve <player> | deny <player> | revoke <player> | kick <player> | approved";

pub async fn serve(hub: Arc<Hub>, path: &Path) -> Result<()> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    #[cfg(unix)]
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

async fn handle(hub: &Hub, stream: UnixStream) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    BufReader::new(read).read_line(&mut line).await?;
    let reply = run(hub, line.trim());
    write.write_all(reply.as_bytes()).await?;
    write.write_all(b"\n").await?;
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
            let live = if hub.world_ready() { "live" } else { "offline" };
            let watching = hub.watching();
            let who = if watching.is_empty() { String::new() } else { format!(": {}", watching.join(", ")) };
            format!("{} is {live}; {} watching{who}; {} chunks cached", hub.subject_name(), watching.len(), hub.cached_chunks())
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

/// `mcspectate ctl ...`: send one command to a running cam and print the answer.
pub async fn client(path: &Path, words: &[String]) -> Result<String> {
    let mut s = UnixStream::connect(path).await.with_context(|| format!("is mcspectate running? (couldn't reach {})", path.display()))?;
    s.write_all(format!("{}\n", words.join(" ")).as_bytes()).await?;
    let mut out = String::new();
    s.read_to_string(&mut out).await?;
    Ok(out.trim_end().to_string())
}
