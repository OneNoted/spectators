//! What a 3D viewer in a browser needs from the map server: a chunk as the game sent it, what a
//! feed's subject does and changes as it happens, and the viewer's own files (`[map] viewer`).
//!
//! The server draws nothing here. A viewer is a page of the site's own, built around whichever
//! renderer it likes; these are the game's packets and a few numbers for it to work from.

use crate::{
    hub::WorldEvent,
    protocol::{
        codec::{decompress, split_id, Reader},
        ids::play as P,
        Pkt,
    },
    terrain::split_section,
};
use anyhow::{anyhow, ensure, Result};
use bytes::Bytes;
use serde_json::{json, Value};
use std::io::Write;

/// A chunk for a viewer: `(length: u32, packet)*`, gzipped. The first packet is the
/// `level_chunk_with_light` the server sent, the rest are the updates that came after it, in the
/// order to replay them: block updates, block entity data and one light update.
pub fn pack(frame: &Bytes, patches: &[Pkt]) -> Result<Vec<u8>> {
    let mut r = Reader::new(frame);
    let n = r.varint()?;
    ensure!(n as usize == frame.len() - r.pos, "invalid frame length");
    let raw = decompress(frame.slice(r.pos..))?;
    ensure!(split_id(&raw).is_some_and(|(id, _)| id == P::LEVEL_CHUNK_WITH_LIGHT), "wrong chunk packet");
    let mut out = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 4), flate2::Compression::new(1));
    for packet in std::iter::once(&raw).chain(patches.iter().map(|p| &p.raw)) {
        out.write_all(&u32::try_from(packet.len()).map_err(|_| anyhow!("packet too large"))?.to_be_bytes())?;
        out.write_all(packet)?;
    }
    Ok(out.finish()?)
}

/// A block position as the protocol packs it.
fn unpack(pos: i64) -> [i32; 3] {
    [(pos >> 38) as i32, ((pos << 52) >> 52) as i32, ((pos << 26) >> 38) as i32]
}

/// The blocks an update sets, as `[x, y, z, state]`. Empty for the other kinds of update.
fn blocks(p: &Pkt) -> Vec<[i32; 4]> {
    let one = |p: &Pkt| {
        let mut r = Reader::new(p.body());
        let [x, y, z] = unpack(r.i64().ok()?);
        Some([x, y, z, r.varint().ok()?])
    };
    match p.id() {
        P::BLOCK_UPDATE => one(p).into_iter().collect(),
        P::SECTION_BLOCKS_UPDATE => split_section(p).unwrap_or_default().iter().filter_map(one).collect(),
        _ => Vec::new(),
    }
}

/// What a viewer is told of one event in a subject's world: the event's name and its data.
/// `None` for what it has no use for.
pub fn told(event: &WorldEvent) -> Option<(&'static str, Value)> {
    match event {
        WorldEvent::Chunk(x, z) => Some(("chunk", json!({"x":x,"z":z}))),
        WorldEvent::Forgot(x, z) => Some(("forgot", json!({"x":x,"z":z}))),
        WorldEvent::Patch(x, z, p) => match p.id() {
            // the light of a chunk changed: the chunk, asked for again, has it
            P::LIGHT_UPDATE => Some(("light", json!({"x":x,"z":z}))),
            _ => Some(("blocks", json!(blocks(p)))).filter(|(_, list)| list.as_array().is_some_and(|l| !l.is_empty())),
        },
        // another dimension, or the same one from somewhere else: everything is asked for again
        WorldEvent::Respawned { .. } => Some(("moved", json!({}))),
        _ => None,
    }
}

/// The content type of a viewer's file, by its extension. `None` for what a viewer has no
/// business serving.
pub fn mime(file: &str) -> Option<&'static str> {
    Some(match file.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "bin" => "application/octet-stream",
        _ => return None,
    })
}

/// Whether a path names a file inside the viewer's folder and nothing else: plain names, no
/// hidden files, nothing that climbs out.
pub fn inside(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty() && !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::codec::{block_pos, frame, packet, WireWrite};
    use crate::protocol::Packet;
    use bytes::BufMut;
    use std::io::Read;

    fn update(x: i32, y: i32, z: i32, state: i32) -> Pkt {
        let mut b = packet(P::BLOCK_UPDATE);
        b.put_i64(block_pos(x, y, z));
        b.put_varint(state);
        Packet::new(b.freeze())
    }

    #[test]
    fn a_chunk_is_its_packet_and_then_its_updates() {
        let mut base = packet(P::LEVEL_CHUNK_WITH_LIGHT);
        base.put_i32(-3);
        base.put_i32(7);
        base.put_slice(&[9; 600]); // long enough to be compressed on the wire
        let base = base.freeze();
        let patch = update(-40, -12, 119, 4242);
        let packed = pack(&frame(&base, true), std::slice::from_ref(&patch)).unwrap();
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&packed[..]).read_to_end(&mut plain).unwrap();
        let (first, rest) = plain.split_at(4 + base.len());
        assert_eq!((u32::from_be_bytes(first[..4].try_into().unwrap()) as usize, &first[4..]), (base.len(), &base[..]));
        assert_eq!((u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize, &rest[4..]), (patch.raw.len(), &patch.raw[..]));
        // anything but a chunk packet is refused
        assert!(pack(&frame(&patch.raw, true), &[]).is_err());
    }

    #[test]
    fn a_viewer_hears_of_blocks_where_they_are() {
        let (name, data) = told(&WorldEvent::Patch(-3, 7, update(-40, -12, 119, 4242))).unwrap();
        assert_eq!((name, data), ("blocks", json!([[-40, -12, 119, 4242]])));
        // a section update is its blocks, each in world coordinates
        // section -3, -1, 7: x in the top 22 bits, then z, then y in the low 20
        let mut b = packet(P::SECTION_BLOCKS_UPDATE);
        b.put_i64(((-3i64 & 0x3F_FFFF) << 42) | ((7i64 & 0x3F_FFFF) << 20) | 0xF_FFFF);
        b.put_varint(2);
        b.put_varlong((10 << 12) | (8 << 8) | (7 << 4) | 4); // x 8, z 7, y 4
        b.put_varlong((11 << 12) | (15 << 8) | 15); // x 15, z 0, y 15
        let (name, data) = told(&WorldEvent::Patch(-3, 7, Packet::new(b.freeze()))).unwrap();
        assert_eq!((name, data), ("blocks", json!([[-40, -12, 119, 10], [-33, -1, 112, 11]])));
        assert_eq!(told(&WorldEvent::Chunk(1, -2)).unwrap(), ("chunk", json!({"x":1,"z":-2})));
        assert!(told(&WorldEvent::Inventory).is_none());
    }

    #[test]
    fn a_viewer_serves_only_what_is_in_its_folder() {
        assert!(inside("index.html") && inside("assets/blocks-26.3.png") && inside("mesherWasm.js"));
        for path in ["", "../spectators.toml", "a/../../b", "/etc/passwd", ".env", "a/.git/config", "a//b", "a\\b", "a b"] {
            assert!(!inside(path), "{path}");
        }
        assert_eq!((mime("viewer.js"), mime("mesher.wasm")), (Some("text/javascript"), Some("application/wasm")));
        assert_eq!((mime("notes.toml"), mime("README")), (None, None));
    }
}
