//! Primitive wire types: varints, a bounds-checked reader, frame (de)compression and [`Packet`].

use bytes::{BufMut, Bytes, BytesMut};
use std::io::{self, Read, Write};
use std::sync::{Arc, OnceLock};

/// Packets this large or larger are zlib-compressed (the threshold we announce at login).
pub const COMPRESSION_THRESHOLD: usize = 256;
/// The protocol's cap on an uncompressed packet.
const MAX_PACKET: usize = 8 * 1024 * 1024;

/// Writing helpers for the protocol's primitive types.
pub trait WireWrite: BufMut {
    fn put_varint(&mut self, v: i32) {
        let mut u = v as u32;
        while u >= 0x80 {
            self.put_u8(u as u8 | 0x80);
            u >>= 7;
        }
        self.put_u8(u as u8);
    }
    fn put_varlong(&mut self, v: i64) {
        let mut u = v as u64;
        while u >= 0x80 {
            self.put_u8(u as u8 | 0x80);
            u >>= 7;
        }
        self.put_u8(u as u8);
    }
    fn put_string(&mut self, s: &str) {
        self.put_byte_array(s.as_bytes());
    }
    fn put_bool(&mut self, v: bool) {
        self.put_u8(v as u8);
    }
    fn put_uuid(&mut self, u: u128) {
        self.put_u128(u);
    }
    fn put_byte_array(&mut self, b: &[u8]) {
        self.put_varint(b.len() as i32);
        self.put_slice(b);
    }
}
impl<T: BufMut> WireWrite for T {}

/// Pack a block position the way the protocol does (x: 26 bits, z: 26 bits, y: 12 bits).
pub fn block_pos(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FF_FFFF) << 38) | ((z as i64 & 0x3FF_FFFF) << 12) | (y as i64 & 0xFFF)
}

/// A packet ended before a field did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Truncated;
impl std::fmt::Display for Truncated {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("packet is truncated or malformed")
    }
}
impl std::error::Error for Truncated {}

/// A bounds-checked cursor over a packet body.
pub struct Reader<'a> {
    buf: &'a [u8],
    pub pos: usize,
}

macro_rules! read_be {
    ($($name:ident: $t:ty),* $(,)?) => {$(
        pub fn $name(&mut self) -> Result<$t, Truncated> {
            Ok(<$t>::from_be_bytes(self.take(std::mem::size_of::<$t>())?.try_into().unwrap()))
        }
    )*};
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Truncated> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or(Truncated)?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    read_be!(u8: u8, u16: u16, i32: i32, i64: i64, f32: f32, f64: f64, uuid: u128);
    pub fn bool(&mut self) -> Result<bool, Truncated> {
        Ok(self.u8()? != 0)
    }
    pub fn varlong(&mut self) -> Result<i64, Truncated> {
        let mut v = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.u8()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i64);
            }
        }
        Err(Truncated)
    }
    pub fn varint(&mut self) -> Result<i32, Truncated> {
        let mut v = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.u8()?;
            v |= u32::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v as i32);
            }
        }
        Err(Truncated)
    }
    pub fn string(&mut self) -> Result<String, Truncated> {
        Ok(String::from_utf8_lossy(self.byte_array()?).into_owned())
    }
    pub fn byte_array(&mut self) -> Result<&'a [u8], Truncated> {
        let n = usize::try_from(self.varint()?).map_err(|_| Truncated)?;
        self.take(n)
    }
    /// Skip one network-NBT value (root form: a tag type byte, then the payload, no name).
    pub fn skip_nbt(&mut self) -> Result<(), Truncated> {
        match self.u8()? {
            0 => Ok(()),
            tag => self.skip_nbt_payload(tag, 0),
        }
    }
    /// Skip the payload of an NBT value whose tag type was already read.
    pub fn skip_nbt_value(&mut self, tag: u8) -> Result<(), Truncated> {
        self.skip_nbt_payload(tag, 0)
    }
    fn skip_nbt_payload(&mut self, tag: u8, depth: u32) -> Result<(), Truncated> {
        if depth > 512 {
            return Err(Truncated);
        }
        let len = |r: &mut Self| usize::try_from(r.i32()?).map_err(|_| Truncated);
        match tag {
            1 => drop(self.take(1)?),
            2 => drop(self.take(2)?),
            3 | 5 => drop(self.take(4)?),
            4 | 6 => drop(self.take(8)?),
            7 => drop(len(self).and_then(|n| self.take(n))?),
            8 => drop(self.u16().and_then(|n| self.take(n as usize))?),
            9 => {
                let inner = self.u8()?;
                for _ in 0..len(self)? {
                    self.skip_nbt_payload(inner, depth + 1)?;
                }
            }
            10 => loop {
                let inner = self.u8()?;
                if inner == 0 {
                    break;
                }
                let n = self.u16()? as usize;
                self.take(n)?;
                self.skip_nbt_payload(inner, depth + 1)?;
            },
            11 => drop(len(self).and_then(|n| self.take(n * 4))?),
            12 => drop(len(self).and_then(|n| self.take(n * 8))?),
            _ => return Err(Truncated),
        }
        Ok(())
    }
}

/// Split a packet into its id and body.
pub fn split_id(packet: &[u8]) -> Option<(i32, &[u8])> {
    let mut r = Reader::new(packet);
    let id = r.varint().ok()?;
    Some((id, &packet[r.pos..]))
}

// ------------------------------------------------------------------ framing

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::with_capacity(data.len() / 3), flate2::Compression::new(2));
    e.write_all(data).expect("writing to a Vec cannot fail");
    e.finish().expect("writing to a Vec cannot fail")
}

/// Frame a packet (id + body) for the wire.
pub fn frame(packet: &[u8], compressed: bool) -> Bytes {
    let compressed_body;
    let mut prefix = [0u8; 5];
    let mut header = &mut prefix[..];
    let body = if compressed && packet.len() >= COMPRESSION_THRESHOLD {
        header.put_varint(packet.len() as i32);
        compressed_body = zlib(packet);
        &compressed_body[..]
    } else {
        if compressed {
            header.put_u8(0);
        }
        packet
    };
    let used = 5 - header.len();
    let mut out = BytesMut::with_capacity(body.len() + used + 5);
    out.put_varint((body.len() + used) as i32);
    out.put_slice(&prefix[..used]);
    out.put_slice(body);
    out.freeze()
}

/// Undo the compression layer of a received frame body.
pub fn decompress(frame: Bytes) -> io::Result<Bytes> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    let mut r = Reader::new(&frame);
    let size = r.varint().map_err(|_| bad("bad compression header"))?;
    let start = r.pos;
    if size == 0 {
        return Ok(frame.slice(start..));
    }
    let size = usize::try_from(size).ok().filter(|&s| s <= MAX_PACKET).ok_or_else(|| bad("packet too large"))?;
    let mut out = Vec::with_capacity(size);
    flate2::read::ZlibDecoder::new(&frame[start..]).take(size as u64 + 1).read_to_end(&mut out)?;
    if out.len() != size {
        return Err(bad("compressed size mismatch"));
    }
    Ok(Bytes::from(out))
}

// ------------------------------------------------------------------ packets

/// A clientbound packet (id + body). Its compressed frame is computed once and shared by every
/// spectator it's sent to.
pub struct Packet {
    pub raw: Bytes,
    framed: OnceLock<Bytes>,
}
pub type Pkt = Arc<Packet>;

impl Packet {
    pub fn new(raw: Bytes) -> Pkt {
        Arc::new(Packet { raw, framed: OnceLock::new() })
    }
    pub fn id(&self) -> i32 {
        split_id(&self.raw).map_or(-1, |(id, _)| id)
    }
    pub fn body(&self) -> &[u8] {
        split_id(&self.raw).map_or(&[][..], |(_, b)| b)
    }
    /// The compressed frame, ready to write (or encrypt and write).
    pub fn framed(&self) -> &Bytes {
        self.framed.get_or_init(|| frame(&self.raw, true))
    }
}

/// Start building a packet with the given id.
pub fn packet(id: i32) -> BytesMut {
    let mut b = BytesMut::with_capacity(64);
    b.put_varint(id);
    b
}

// ------------------------------------------------------------------ uuids

/// The UUID an offline-mode server gives a name.
pub fn offline_uuid(name: &str) -> u128 {
    let mut d = md5::compute(format!("OfflinePlayer:{name}")).0;
    d[6] = (d[6] & 0x0f) | 0x30;
    d[8] = (d[8] & 0x3f) | 0x80;
    u128::from_be_bytes(d)
}
pub fn format_uuid(u: u128) -> String {
    let h = format!("{u:032x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}
pub fn parse_uuid(s: &str) -> Option<u128> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip() {
        for v in [0, 1, 127, 128, 255, 25565, 2097151, i32::MAX, -1, i32::MIN] {
            let mut b = BytesMut::new();
            b.put_varint(v);
            assert_eq!(Reader::new(&b).varint(), Ok(v));
        }
    }

    #[test]
    fn frames_round_trip() {
        let small = vec![7u8; 10];
        let big: Vec<u8> = (0..5000).map(|i| (i % 7) as u8).collect();
        for p in [small, big] {
            let f = frame(&p, true);
            let mut r = Reader::new(&f);
            let len = r.varint().unwrap() as usize;
            assert_eq!(f.len() - r.pos, len);
            assert_eq!(&decompress(f.slice(f.len() - len..)).unwrap()[..], &p[..]);
        }
    }

    #[test]
    fn uuids() {
        assert_eq!(format_uuid(offline_uuid("FixturePlayer")), "92d74dda-76fe-332c-b669-d0daddfb7952");
        let u = 0xac8d728b55314063baa55a2c16249f08;
        assert_eq!(parse_uuid(&format_uuid(u)), Some(u));
    }

    #[test]
    fn block_positions() {
        assert_eq!(block_pos(-30, -40, 100) as u64, 0xfffff88000064fd8);
    }
}
