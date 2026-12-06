//! A client connection: length-prefixed frames, optionally compressed and encrypted.

use crate::protocol::codec::{decompress, frame, Reader};
use crate::protocol::crypto::Cfb8;
use crate::protocol::Packet;
use bytes::{Bytes, BytesMut};
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

/// Largest frame a client may send us (vanilla's own limit is 2 MiB).
const MAX_FRAME: usize = 2 * 1024 * 1024;
/// Queued output is written out once it grows past this.
const FLUSH_AT: usize = 128 * 1024;

pub struct FrameReader {
    inner: OwnedReadHalf,
    buf: BytesMut,
    cipher: Option<Cfb8>,
    compressed: bool,
}

impl FrameReader {
    pub fn new(inner: OwnedReadHalf) -> Self {
        FrameReader { inner, buf: BytesMut::with_capacity(16 * 1024), cipher: None, compressed: false }
    }
    /// Everything after this point (including bytes already buffered) is encrypted.
    pub fn enable_encryption(&mut self, mut cipher: Cfb8) {
        cipher.decrypt(&mut self.buf);
        self.cipher = Some(cipher);
    }
    pub fn enable_compression(&mut self) {
        self.compressed = true;
    }

    /// The next packet (id + body).
    pub async fn read(&mut self) -> io::Result<Bytes> {
        loop {
            if let Some(frame) = self.next_frame()? {
                return if self.compressed { decompress(frame) } else { Ok(frame) };
            }
            let start = self.buf.len();
            if self.inner.read_buf(&mut self.buf).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if let Some(c) = &mut self.cipher {
                c.decrypt(&mut self.buf[start..]);
            }
        }
    }

    fn next_frame(&mut self) -> io::Result<Option<Bytes>> {
        let mut r = Reader::new(&self.buf);
        let Ok(len) = r.varint() else {
            return if self.buf.len() >= 3 { Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame length")) } else { Ok(None) };
        };
        let len = usize::try_from(len).ok().filter(|&l| (1..=MAX_FRAME).contains(&l));
        let len = len.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
        let header = r.pos;
        if self.buf.len() < header + len {
            return Ok(None);
        }
        let mut f = self.buf.split_to(header + len);
        Ok(Some(f.split_off(header).freeze()))
    }
}

pub struct FrameWriter {
    inner: OwnedWriteHalf,
    out: BytesMut,
    cipher: Option<Cfb8>,
    compressed: bool,
}

impl FrameWriter {
    pub fn new(inner: OwnedWriteHalf) -> Self {
        FrameWriter { inner, out: BytesMut::with_capacity(64 * 1024), cipher: None, compressed: false }
    }
    pub fn enable_encryption(&mut self, cipher: Cfb8) {
        self.cipher = Some(cipher);
    }
    pub fn enable_compression(&mut self) {
        self.compressed = true;
    }

    fn queue_framed(&mut self, frame: &[u8]) {
        let start = self.out.len();
        self.out.extend_from_slice(frame);
        if let Some(c) = &mut self.cipher {
            c.encrypt(&mut self.out[start..]);
        }
    }
    /// Queue a raw packet (id + body); used before the play state.
    pub fn queue_raw(&mut self, packet: &[u8]) {
        let f = frame(packet, self.compressed);
        self.queue_framed(&f);
    }
    pub async fn send(&mut self, p: &Packet) -> io::Result<()> {
        if self.compressed {
            return self.send_framed(p.framed()).await;
        }
        self.queue_raw(&p.raw);
        if self.out.len() >= FLUSH_AT {
            self.flush().await?;
        }
        Ok(())
    }
    pub async fn send_framed(&mut self, framed: &[u8]) -> io::Result<()> {
        self.queue_framed(framed);
        if self.out.len() >= FLUSH_AT {
            self.flush().await?;
        }
        Ok(())
    }
    pub async fn flush(&mut self) -> io::Result<()> {
        if !self.out.is_empty() {
            self.inner.write_all(&self.out).await?;
            self.out.clear();
        }
        Ok(())
    }
}
