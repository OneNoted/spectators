use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use crc32fast::Hasher;

use crate::{Change, Chunk};

pub(crate) const SLOTS: usize = 1024;
const CRC: usize = 24 + 24 * SLOTS;
pub(crate) const HEADER: usize = (CRC + 4).next_multiple_of(4096);
const RECORD: usize = 19;
const LIMIT: u64 = 7 << 29;
const BASE: u8 = 1;
const PATCHES: u8 = 2;

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn create_tree(path: &Path, sync: bool) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        create_tree(parent, sync)?;
    }
    create_dir(path, sync)
}

pub(crate) fn create_dir(path: &Path, sync: bool) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) if sync => sync_dir(path.parent().unwrap()),
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(e) => Err(e),
    }
}

fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        #[cfg(unix)]
        let result = std::os::unix::fs::FileExt::read_at(file, buf, offset);
        #[cfg(windows)]
        let result = std::os::windows::fs::FileExt::seek_read(file, buf, offset);
        match result {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                offset += n as u64;
                buf = &mut buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// False headers can claim overlapping multi-gigabyte payloads. Keep one prefix CRC per
// 64 KiB (at most 224 KiB of checkpoints) so each candidate needs at most two partial blocks.
struct ScanCrc<'a> {
    file: &'a File,
    origin: u64,
    prefixes: Vec<u32>,
    buf: Vec<u8>,
}

impl ScanCrc<'_> {
    fn prefix(&mut self, pos: u64) -> io::Result<u32> {
        let block = self.buf.len() as u64;
        let index = ((pos - self.origin) / block) as usize;
        while self.prefixes.len() <= index {
            let previous = self.prefixes.len() - 1;
            read_at(self.file, &mut self.buf, self.origin + previous as u64 * block)?;
            let mut crc = Hasher::new_with_initial(self.prefixes[previous]);
            crc.update(&self.buf);
            self.prefixes.push(crc.finalize());
        }
        let start = self.origin + index as u64 * block;
        let tail = &mut self.buf[..(pos - start) as usize];
        read_at(self.file, tail, start)?;
        let mut crc = Hasher::new_with_initial(self.prefixes[index]);
        crc.update(tail);
        Ok(crc.finalize())
    }

    fn matches(&mut self, h: &[u8], start: u64, size: usize) -> io::Result<bool> {
        let header = crc32fast::hash(&h[..15]);
        let crc = if size <= self.buf.len() {
            let data = &mut self.buf[..size];
            read_at(self.file, data, start)?;
            let mut crc = Hasher::new_with_initial(header);
            crc.update(data);
            crc.finalize()
        } else {
            // Replace the file prefix before the payload with the record header. CRC
            // combination shifts their XOR by the payload length before XORing the end CRC.
            let mut crc = Hasher::new_with_initial(self.prefix(start)? ^ header);
            crc.combine(&Hasher::new_with_initial_len(self.prefix(start + size as u64)?, size as u64));
            crc.finalize()
        };
        Ok(crc == u32_at(h, 15))
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Slot {
    pub base_off: u32,
    base_len: u32,
    patch_off: u32,
    patch_len: u32,
    pub seen: u32,
    pub format: u16,
    flags: u16,
}

impl Slot {
    fn live_len(self) -> u64 {
        let base = if self.base_off != 0 { RECORD as u64 + self.base_len as u64 } else { 0 };
        base + self.patch_size()
    }

    fn patch_size(self) -> u64 {
        if self.patch_off != 0 {
            RECORD as u64 + self.patch_len as u64
        } else {
            0
        }
    }
}

#[derive(Clone)]
pub(crate) struct Disk {
    pub file: Arc<File>,
    writer: Arc<File>,
    pub slots: Box<[Slot; SLOTS]>,
    end: u64,
    dead: u64,
    pub sync_parent: bool,
}

impl Disk {
    fn empty(file: File, path: &Path) -> io::Result<Self> {
        let writer = Arc::new(file);
        // Windows positional reads also move the handle's cursor. Give the writer its own handle.
        #[cfg(windows)]
        let reader = Arc::new(File::open(path)?);
        #[cfg(not(windows))]
        let reader = {
            let _ = path;
            writer.clone()
        };
        Ok(Self { writer, file: reader, slots: Box::new([Slot::default(); SLOTS]), end: HEADER as u64, dead: 0, sync_parent: true })
    }

    pub fn open(path: &Path, create: bool, sync: bool) -> io::Result<(Option<Self>, u64)> {
        let tmp = path.with_extension("spr.tmp");
        match fs::remove_file(&tmp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => tracing::debug!(?tmp, %e, "could not remove stale archive temp file"),
            _ => {}
        }
        let file = match OpenOptions::new().read(true).write(true).create(create).open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok((None, 0)),
            file => file?,
        };
        let len = file.metadata()?.len();
        let mut disk = Self::empty(file, path)?;
        if len < HEADER as u64 {
            disk.writer.set_len(HEADER as u64)?;
            disk.header()?;
            return Ok((Some(disk), 0));
        }

        let mut h = vec![0; HEADER];
        read_at(&disk.file, &mut h, 0)?;
        let valid = disk.decode(&h, len);
        let mut recovered = 0;
        if !valid || disk.end != len {
            recovered = disk.recover(len.min(LIMIT), !valid)?;
            disk.writer.set_len(disk.end)?;
            if sync {
                disk.writer.sync_data()?;
            }
            disk.header()?;
        }
        Ok((Some(disk), recovered))
    }

    fn recover(&mut self, limit: u64, resync: bool) -> io::Result<u64> {
        let file = self.writer.clone();
        let mut reader = io::BufReader::with_capacity(64 << 10, &*file);
        let source = self.file.clone();
        let mut crc = ScanCrc { file: &source, origin: self.end, prefixes: vec![0], buf: vec![0; 64 << 10] };
        let mut pos = self.end;
        reader.seek(SeekFrom::Start(pos))?;
        let mut count = 0;
        while pos + RECORD as u64 <= limit {
            if resync {
                let buf = reader.fill_buf()?;
                if buf.is_empty() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let skip = buf.iter().position(|&b| b == b'C').unwrap_or(buf.len());
                if skip != 0 {
                    reader.consume(skip);
                    pos += skip as u64;
                    continue;
                }
            }
            let mut h = [0; RECORD];
            reader.read_exact(&mut h)?;
            let size = u32_at(&h, 11);
            let start = pos + RECORD as u64;
            let id = u16_at(&h, 3) as usize;
            if u16_at(&h, 0) == 0x5243
                && matches!(h[2], BASE | PATCHES)
                && id < SLOTS
                && start + size as u64 <= limit
                && crc.matches(&h, start, size as usize)?
            {
                self.dead += pos - self.end;
                self.end = pos;
                self.apply(id, h[2], u16_at(&h, 5), u32_at(&h, 7), size);
                count += 1;
                pos = self.end;
                reader.seek_relative(size as i64)?;
            } else if resync {
                pos += 1;
                reader.seek_relative(1 - RECORD as i64)?;
            } else {
                break;
            }
        }
        Ok(count)
    }

    fn decode(&mut self, h: &[u8], len: u64) -> bool {
        let end = u64_at(h, 8);
        let dead = u64_at(h, 16);
        if &h[..4] != b"SPRG"
            || u16_at(h, 4) != 1
            || !(HEADER as u64..=len.min(LIMIT)).contains(&end)
            || dead > end - HEADER as u64
            || crc32fast::hash(&h[..CRC]) != u32_at(h, CRC)
        {
            return false;
        }
        for (i, b) in h[24..CRC].chunks_exact(24).enumerate() {
            let slot = Slot {
                base_off: u32_at(b, 0),
                base_len: u32_at(b, 4),
                patch_off: u32_at(b, 8),
                patch_len: u32_at(b, 12),
                seen: u32_at(b, 16),
                format: u16_at(b, 20),
                flags: u16_at(b, 22),
            };
            for (off, size) in [(slot.base_off, slot.base_len), (slot.patch_off, slot.patch_len)] {
                if (off == 0 && size != 0) || (off != 0 && (off < (HEADER + RECORD) as u32 || off as u64 + size as u64 > end)) {
                    self.slots.fill(Slot::default());
                    return false;
                }
            }
            self.slots[i] = slot;
        }
        self.end = end;
        self.dead = dead;
        true
    }

    fn header(&self) -> io::Result<()> {
        let mut h = vec![0; HEADER];
        h[..4].copy_from_slice(b"SPRG");
        h[4..6].copy_from_slice(&1u16.to_le_bytes());
        h[8..16].copy_from_slice(&self.end.to_le_bytes());
        h[16..24].copy_from_slice(&self.dead.to_le_bytes());
        for (s, b) in self.slots.iter().zip(h[24..CRC].chunks_exact_mut(24)) {
            b[..4].copy_from_slice(&s.base_off.to_le_bytes());
            b[4..8].copy_from_slice(&s.base_len.to_le_bytes());
            b[8..12].copy_from_slice(&s.patch_off.to_le_bytes());
            b[12..16].copy_from_slice(&s.patch_len.to_le_bytes());
            b[16..20].copy_from_slice(&s.seen.to_le_bytes());
            b[20..22].copy_from_slice(&s.format.to_le_bytes());
            b[22..24].copy_from_slice(&s.flags.to_le_bytes());
        }
        let crc = crc32fast::hash(&h[..CRC]);
        h[CRC..CRC + 4].copy_from_slice(&crc.to_le_bytes());
        let mut f = &*self.writer;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&h)
    }

    fn apply(&mut self, id: usize, kind: u8, format: u16, seen: u32, len: u32) {
        let off = (self.end + RECORD as u64) as u32;
        self.end += RECORD as u64 + len as u64;
        let slot = &mut self.slots[id];
        if kind == BASE {
            self.dead += slot.live_len();
            *slot = Slot { base_off: off, base_len: len, format, seen, ..Default::default() };
        } else if slot.base_off != 0 {
            self.dead += slot.patch_size();
            slot.patch_off = off;
            slot.patch_len = len;
            slot.seen = seen;
        } else {
            self.dead += RECORD as u64 + len as u64;
        }
    }

    fn record(&mut self, out: &mut impl Write, id: usize, kind: u8, format: u16, seen: u32, data: &[u8]) -> io::Result<()> {
        let mut h = [0; RECORD];
        h[..2].copy_from_slice(&0x5243u16.to_le_bytes());
        h[2] = kind;
        h[3..5].copy_from_slice(&(id as u16).to_le_bytes());
        h[5..7].copy_from_slice(&format.to_le_bytes());
        h[7..11].copy_from_slice(&seen.to_le_bytes());
        h[11..15].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let mut crc = Hasher::new();
        crc.update(&h[..15]);
        crc.update(data);
        h[15..].copy_from_slice(&crc.finalize().to_le_bytes());
        out.write_all(&h)?;
        out.write_all(data)?;
        self.apply(id, kind, format, seen, data.len() as u32);
        Ok(())
    }

    fn append_len(&self, id: usize, change: &Change) -> u64 {
        match &change.base {
            Some((b, _)) => (RECORD + b.len() + if change.patches.is_empty() { 0 } else { RECORD + change.patches.len() }) as u64,
            None if self.slots[id].base_off != 0 => (RECORD + change.patches.len()) as u64,
            None => 0,
        }
    }

    pub fn needs_space(&self, changes: &crate::Changes) -> bool {
        self.end + changes.iter().map(|(&id, c)| self.append_len(id, c)).sum::<u64>() > LIMIT
    }

    pub fn append(&mut self, changes: &crate::Changes, parent: &Path, sync: bool) -> io::Result<(u64, Vec<usize>)> {
        let file = self.writer.clone();
        let mut f = &*file;
        f.seek(SeekFrom::Start(self.end))?;
        let mut out = io::BufWriter::with_capacity(64 * 1024, f);
        let start = self.end;
        let mut rejected = Vec::new();
        for (&id, change) in changes {
            let size = self.append_len(id, change);
            if self.end + size > LIMIT {
                rejected.push(id);
                continue;
            }
            if let Some((b, format)) = &change.base {
                self.record(&mut out, id, BASE, *format, change.seen, b)?;
                if change.patches.is_empty() {
                    continue;
                }
            }
            if self.slots[id].base_off != 0 {
                self.record(&mut out, id, PATCHES, self.slots[id].format, change.seen, &change.patches)?;
            }
        }
        out.flush()?;
        // A failed previous append can leave a longer, uncommitted tail.
        if file.metadata()?.len() > self.end {
            file.set_len(self.end)?;
        }
        if sync {
            file.sync_data()?;
            // Also covers a new file, or a rename whose directory sync failed before eviction.
            if self.sync_parent {
                sync_dir(parent)?;
                self.sync_parent = false;
            }
        }
        self.header()?;
        Ok((self.end - start, rejected))
    }

    pub fn eligible(&self) -> bool {
        self.dead > (1 << 20).max((self.end - HEADER as u64).saturating_sub(self.dead) / 2)
    }

    pub fn compact_to(&self, tmp: &Path) -> io::Result<(Self, Vec<usize>)> {
        let result = (|| {
            let file = OpenOptions::new().create(true).truncate(true).write(true).read(true).open(tmp)?;
            let mut dst = Self::empty(file, tmp)?;
            let f = dst.writer.clone();
            let mut out = io::BufWriter::with_capacity(64 * 1024, &*f);
            out.seek(SeekFrom::Start(HEADER as u64))?;
            let mut ids: Vec<_> = (0..SLOTS).filter(|&i| self.slots[i].base_off != 0).collect();
            ids.sort_unstable_by_key(|&i| self.slots[i].base_off);
            let mut damaged = Vec::new();
            for id in ids {
                let s = self.slots[id];
                let base = read_payload(&self.file, id, s, false)?;
                let patches = read_payload(&self.file, id, s, true)?;
                if base.is_none() || patches.is_none() {
                    damaged.push(id);
                }
                if let Some(base) = base {
                    dst.record(&mut out, id, BASE, s.format, s.seen, &base)?;
                    if let Some(p) = patches.filter(|p| !p.is_empty()) {
                        dst.record(&mut out, id, PATCHES, s.format, s.seen, &p)?;
                    }
                }
            }
            out.flush()?;
            dst.header()?;
            f.sync_all()?;
            Ok((dst, damaged))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

pub(crate) fn read_payload(file: &File, id: usize, s: Slot, patch: bool) -> io::Result<Option<Bytes>> {
    let (off, len, kind) = if patch { (s.patch_off, s.patch_len, PATCHES) } else { (s.base_off, s.base_len, BASE) };
    if off == 0 {
        return Ok(Some(Bytes::new()));
    }
    let mut data = vec![0; RECORD + len as usize];
    match read_at(file, &mut data, off as u64 - RECORD as u64) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(e),
        Ok(()) => {
            let mut crc = Hasher::new();
            crc.update(&data[..15]);
            crc.update(&data[RECORD..]);
            if u16_at(&data, 0) == 0x5243
                && data[2] == kind
                && u16_at(&data, 3) as usize == id
                && u16_at(&data, 5) == s.format
                && u32_at(&data, 11) == len
                && u32_at(&data, 15) == crc.finalize()
            {
                return Ok(Some(Bytes::from(data).slice(RECORD..)));
            }
        }
    }
    tracing::warn!(id, off, "corrupt archive record");
    Ok(None)
}

pub(crate) fn read_chunk(file: &File, id: usize, s: Slot) -> io::Result<Option<Chunk>> {
    let Some(base) = read_payload(file, id, s, false)? else { return Ok(None) };
    let Some(patches) = read_payload(file, id, s, true)? else { return Ok(None) };
    Ok(Some(Chunk { base, patches, seen: s.seen, format: s.format }))
}

impl Disk {
    /// Stream bases in file order. Gather each window's patches in offset order to bound scratch space.
    pub fn visit(&self, mut f: impl FnMut(usize, Chunk)) -> io::Result<()> {
        let mut ids: Vec<_> = (0..SLOTS).filter(|&i| self.slots[i].base_off != 0).collect();
        ids.sort_unstable_by_key(|&i| self.slots[i].base_off);
        let mut remaining = &ids[..];
        let mut patches = vec![None; SLOTS];
        while !remaining.is_empty() {
            let mut bytes = 0;
            let mut count = 0;
            for &id in remaining {
                let size = self.slots[id].patch_len as u64;
                if count > 0 && bytes + size > 1 << 20 {
                    break;
                }
                count += 1;
                bytes += size;
            }
            let (window, rest) = remaining.split_at(count);
            remaining = rest;
            let mut order = window.to_vec();
            order.sort_unstable_by_key(|&id| self.slots[id].patch_off);
            for id in order {
                patches[id] = read_payload(&self.file, id, self.slots[id], true)?;
            }
            for &id in window {
                let s = self.slots[id];
                if let (Some(patches), Some(base)) = (patches[id].take(), read_payload(&self.file, id, s, false)?) {
                    f(id, Chunk { base, patches, seen: s.seen, format: s.format });
                }
            }
        }
        Ok(())
    }
}
