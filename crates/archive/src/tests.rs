use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Barrier;

use super::*;

fn options() -> Options {
    Options { flush_interval: Duration::from_secs(60), flush_bytes: usize::MAX, sync: false, ..Default::default() }
}

fn open(path: &Path) -> (Archive, Arc<Dimension>) {
    let a = Archive::open(path, options()).unwrap();
    let d = a.dimension("w", "d").unwrap();
    (a, d)
}

fn check(d: &Dimension, x: i32, z: i32, base: &[u8], patches: &[u8], seen: u32, format: u16) {
    let c = d.get(x, z).unwrap().unwrap();
    assert_eq!((&c.base[..], &c.patches[..], c.seen, c.format), (base, patches, seen, format));
    assert!(d.contains(x, z).unwrap());
    assert_eq!(d.seen(x, z).unwrap(), Some(seen));
    let info = d.region(x >> 5, z >> 5).unwrap().unwrap();
    let id = ((z & 31) * 32 + (x & 31)) as usize;
    assert_ne!(info.present[id / 64] & (1 << (id % 64)), 0);
    assert_eq!(info.seen[id], seen);
}

#[test]
fn round_trip_overwrite_patch_clear_and_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    assert!(Arc::ptr_eq(&d, &a.dimension("w", "d").unwrap()));
    assert!(d.region(-1, -2).unwrap().is_none());
    assert_eq!(a.stats().open_regions, 0);
    d.put_patches(-1, -33, "orphan".into(), 1);
    assert!(!d.contains(-1, -33).unwrap());
    assert_eq!(d.seen(-1, -33).unwrap(), None, "updates without a chunk store nothing");
    assert!(d.get(-1, -33).unwrap().is_none());
    a.flush().unwrap();
    assert!(d.regions().unwrap().is_empty());
    d.put(-1, -33, "base".into(), "a".into(), 2, 17);
    d.put_patches(-1, -33, "b".into(), 3);
    check(&d, -1, -33, b"base", b"b", 3, 17);
    a.flush().unwrap();
    check(&d, -1, -33, b"base", b"b", 3, 17);
    d.put_patches(-1, -33, Bytes::new(), 4);
    check(&d, -1, -33, b"base", b"", 4, 17);
    a.flush().unwrap();
    check(&d, -1, -33, b"base", b"", 4, 17);
    d.put(-1, -33, Bytes::new(), "new".into(), 5, 42);
    drop(a);
    drop(d);
    let (_a, d) = open(tmp.path());
    check(&d, -1, -33, b"", b"new", 5, 42);
    assert_eq!(d.regions().unwrap(), [(-1, -2)]);
    assert!(d.region_modified(-1, -2).unwrap().is_some());
    assert!(d.region_modified(0, 0).unwrap().is_none());
}

#[test]
fn clean_header_replays_only_uncommitted_records() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("w/d/r.0.0.spr");
    let (a, d) = open(temp.path());
    d.put(1, 1, "first".into(), Bytes::new(), 1, 1);
    a.flush().unwrap();
    let old = fs::read(&path).unwrap();
    d.put(1, 1, "last".into(), "p".into(), 2, 9);
    drop(a);
    drop(d);
    OpenOptions::new().write(true).open(&path).unwrap().write_all(&old[..disk::HEADER]).unwrap();
    fs::write(path.with_extension("spr.tmp"), b"stale").unwrap();
    let (a, d) = open(temp.path());
    assert_eq!(a.stats().recovered_records, 0);
    check(&d, 1, 1, b"last", b"p", 2, 9);
    assert_eq!(a.stats().recovered_records, 2);
    assert!(!path.with_extension("spr.tmp").exists());
    drop(d);
    drop(a);
    let (a, d) = open(temp.path());
    check(&d, 1, 1, b"last", b"p", 2, 9);
    assert_eq!(a.stats().recovered_records, 0);
}

#[test]
fn torn_and_garbage_tails_stop_at_first_bad_record() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("w/d/r.0.0.spr");
    let (a, d) = open(temp.path());
    d.put(0, 0, "good".into(), Bytes::new(), 1, 1);
    drop(a);
    drop(d);
    let good = fs::read(&path).unwrap();
    let record = &good[disk::HEADER..];
    let mut bad_crc = record.to_vec();
    *bad_crc.last_mut().unwrap() ^= 1;
    for tail in [&record[..3], &record[..record.len() - 1], b"unrecognizable garbage", &bad_crc] {
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(tail).unwrap();
        if tail.len() >= record.len() {
            f.write_all(record).unwrap();
        }
        drop(f);
        let (a, d) = open(temp.path());
        check(&d, 0, 0, b"good", b"", 1, 1);
        assert_eq!(a.stats().recovered_records, 0);
        assert_eq!(fs::metadata(&path).unwrap().len(), good.len() as u64);
    }
}

#[test]
fn corrupt_header_and_magic_rebuild_all_slots() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("w/d/r.0.0.spr");
    let (a, d) = open(temp.path());
    d.put(1, 2, "first".into(), "patch".into(), 1, 123);
    a.flush().unwrap();
    d.put_patches(1, 2, Bytes::new(), 5);
    drop(a);
    drop(d);
    for offset in [24 + 24 * SLOTS, 0] {
        let mut f = OpenOptions::new().write(true).open(&path).unwrap();
        let byte = fs::read(&path).unwrap()[offset] ^ 255;
        f.seek(SeekFrom::Start(offset as u64)).unwrap();
        f.write_all(&[byte]).unwrap();
        drop(f);
        let (a, d) = open(temp.path());
        check(&d, 1, 2, b"first", b"", 5, 123);
        assert_eq!(a.stats().recovered_records, 3);
    }
}

#[test]
fn garbage_files_and_corrupt_live_record() {
    let temp = tempfile::tempdir().unwrap();
    let (a, d) = open(temp.path());
    let path = temp.path().join("w/d/r.0.0.spr");
    drop(a);
    drop(d);
    for size in [0, 1, 100, disk::HEADER, disk::HEADER + 300] {
        fs::write(&path, vec![255; size]).unwrap();
        let (_a, d) = open(temp.path());
        assert!(!d.contains(0, 0).unwrap());
        assert_eq!(fs::metadata(&path).unwrap().len(), disk::HEADER as u64);
    }
    let (a, d) = open(temp.path());
    d.put(0, 0, "base".into(), "patch".into(), 1, 1);
    drop(a);
    drop(d);
    let mut f = OpenOptions::new().write(true).open(&path).unwrap();
    f.seek(SeekFrom::End(-1)).unwrap();
    f.write_all(b"X").unwrap();
    drop(f);
    let (_a, d) = open(temp.path());
    assert!(d.contains(0, 0).unwrap());
    assert!(d.get(0, 0).unwrap().is_none());
}

#[test]
fn eviction_dimensions_and_visit_order() {
    let temp = tempfile::tempdir().unwrap();
    let a = Archive::open(temp.path(), Options { open_regions: 1, cache_bytes: 0, ..options() }).unwrap();
    for i in 0..30 {
        let d = a.dimension("a/b", &format!("d:{i}")).unwrap();
        assert_eq!(d.world(), "a_b");
        assert_eq!(d.name(), format!("d_{i}"));
        for x in [-65, -1, 0, 31, 32, i32::MIN, i32::MAX] {
            d.put(x, 5, Bytes::from(x.to_le_bytes().to_vec()), Bytes::new(), 9, 2);
        }
    }
    a.flush().unwrap();
    assert_eq!(a.dimensions().unwrap().len(), 30);
    assert!(a.stats().open_regions <= 1);
    let d = a.dimension("a/b", "d:1").unwrap();
    for x in [-65, -1, 0, 31, 32, i32::MIN, i32::MAX] {
        check(&d, x, 5, &x.to_le_bytes(), b"", 9, 2);
    }
    d.put(0, 5, "new".into(), "patch".into(), 10, 2);
    a.flush().unwrap();
    let mut rows = Vec::new();
    d.for_each_in_region(0, 0, &mut |x, z, c| rows.push((x, z, c.base, c.patches))).unwrap();
    assert_eq!(rows, [(31, 5, Bytes::from(31i32.to_le_bytes().to_vec()), Bytes::new()), (0, 5, "new".into(), "patch".into())]);
    assert!(a.stats().open_regions <= 1);
}

#[test]
fn compaction_shrinks_file_during_reads() {
    let temp = tempfile::tempdir().unwrap();
    let a = Archive::open(temp.path(), Options { cache_bytes: 0, sync: true, ..options() }).unwrap();
    let d = a.dimension("w", "d").unwrap();
    let size = 768 << 10;
    for x in 0..3 {
        d.put(x, 0, vec![x as u8; size].into(), "p".into(), 1, 21);
    }
    a.flush().unwrap();
    let path = temp.path().join("w/d/r.0.0.spr");
    let before = fs::metadata(&path).unwrap().len();
    let running = AtomicBool::new(true);
    let reads = AtomicUsize::new(0);
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            barrier.wait();
            while running.load(Relaxed) {
                let c = d.get(2, 0).unwrap().unwrap();
                assert_eq!(c.base.len(), size);
                assert!(c.base.iter().all(|&b| b == 2));
                assert_eq!(c.patches.as_ref(), b"p");
                reads.fetch_add(1, Relaxed);
            }
        });
        barrier.wait();
        while reads.load(Relaxed) == 0 {
            thread::yield_now();
        }
        for x in 0..2 {
            d.put(x, 0, "small".into(), "new".into(), 2, 22);
        }
        a.flush().unwrap();
        running.store(false, Relaxed);
    });
    // A Windows reader can veto the first rename. The writer retries after it releases the handle.
    let start = Instant::now();
    while a.stats().compactions == 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.stats().compactions, 1);
    assert!(fs::metadata(&path).unwrap().len() < before / 2);
    drop(d);
    drop(a);
    let (_a, d) = open(temp.path());
    check(&d, 0, 0, b"small", b"new", 2, 22);
    check(&d, 1, 0, b"small", b"new", 2, 22);
    check(&d, 2, 0, &vec![2; size], b"p", 1, 21);
}

#[test]
fn failed_write_stays_visible_and_retries() {
    let temp = tempfile::tempdir().unwrap();
    let (a, d) = open(temp.path());
    let path = temp.path().join("w/d/r.0.0.spr");
    fs::create_dir(&path).unwrap();
    d.put(0, 0, "base".into(), "patch".into(), 1, 0);
    assert!(a.flush().is_err());
    assert!(a.stats().write_errors > 0);
    assert_eq!(a.stats().pending_bytes, 9);
    assert_eq!(d.get(0, 0).unwrap().unwrap().base, "base");
    fs::remove_dir(path).unwrap();
    d.put_patches(0, 0, "updated".into(), 2);
    a.flush().unwrap();
    check(&d, 0, 0, b"base", b"updated", 2, 0);
    assert_eq!(a.stats().pending_bytes, 0);
}

#[test]
fn byte_cache_invalidates_and_evicts() {
    let temp = tempfile::tempdir().unwrap();
    let a = Archive::open(temp.path(), Options { cache_bytes: 6, ..options() }).unwrap();
    let d = a.dimension("w", "d").unwrap();
    for i in 0..3 {
        d.put(i, 0, "abc".into(), Bytes::new(), 1, 1);
    }
    a.flush().unwrap();
    for i in [0, 1, 0, 2, 1] {
        d.get(i, 0).unwrap().unwrap();
    }
    assert_eq!(a.stats().cache_hits, 1);
    d.put_patches(1, 0, "!".into(), 2);
    check(&d, 1, 0, b"abc", b"!", 2, 1);
}

#[test]
fn randomized_model() {
    let temp = tempfile::tempdir().unwrap();
    let (mut a, mut d) = open(temp.path());
    let mut state = 0x9ae6_37b1_d865u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut model = HashMap::<(i32, i32), (Bytes, Bytes, u32, u16)>::new();
    for seen in 0..2500 {
        let x = (next() % 16) as i32 - 8;
        let z = (next() % 8) as i32 - 4;
        match next() % 100 {
            0..=34 => {
                let format = next() as u16;
                let b = Bytes::from(next().to_le_bytes().to_vec());
                let p = Bytes::from(vec![next() as u8; (next() % 4) as usize]);
                model.insert((x, z), (b.clone(), p.clone(), seen, format));
                d.put(x, z, b, p, seen, format);
            }
            35..=65 => {
                let p = Bytes::from(vec![next() as u8; (next() % 8) as usize]);
                if let Some(c) = model.get_mut(&(x, z)) {
                    c.1 = p.clone();
                    c.2 = seen;
                }
                d.put_patches(x, z, p, seen);
            }
            66..=70 => a.flush().unwrap(),
            71..=72 => {
                drop(d);
                drop(a);
                (a, d) = open(temp.path());
            }
            _ => {}
        }
        if let Some((b, p, s, f)) = model.get(&(x, z)) {
            check(&d, x, z, b, p, *s, *f);
        } else {
            assert!(d.get(x, z).unwrap().is_none());
            assert!(!d.contains(x, z).unwrap());
        }
    }
    drop(d);
    drop(a);
    let (_a, d) = open(temp.path());
    for ((x, z), (b, p, s, f)) in model {
        check(&d, x, z, &b, &p, s, f);
    }
}

#[cfg(unix)]
#[test]
fn size_limit_compacts_before_appending_in_multiple_regions() {
    // Set up two nearly full sparse regions without allocating or scanning gigabytes.
    let temp = tempfile::tempdir().unwrap();
    let (a, d) = open(temp.path());
    for x in [0, 32] {
        d.put(x, 0, "old".into(), Bytes::new(), 1, 1);
    }
    drop(d);
    drop(a);
    for rx in [0, 1] {
        let path = temp.path().join(format!("w/d/r.{rx}.0.spr"));
        let mut header = fs::read(&path).unwrap();
        let old = header.len() as u64;
        header.truncate(disk::HEADER);
        let end = (7u64 << 29) - 1;
        header[8..16].copy_from_slice(&end.to_le_bytes());
        header[16..24].copy_from_slice(&(end - old).to_le_bytes());
        let crc_pos = 24 + 24 * SLOTS;
        let crc = crc32fast::hash(&header[..crc_pos]);
        header[crc_pos..crc_pos + 4].copy_from_slice(&crc.to_le_bytes());
        let mut f = OpenOptions::new().write(true).open(path).unwrap();
        f.write_all(&header).unwrap();
        f.set_len(end).unwrap();
    }
    let a = Archive::open(temp.path(), Options { compact: false, ..options() }).unwrap();
    let d = a.dimension("w", "d").unwrap();
    for x in [0, 32] {
        d.put_patches(x, 0, "new".into(), 3);
    }
    a.flush().unwrap();
    assert_eq!(a.stats().compactions, 2);
    for x in [0, 32] {
        check(&d, x, 0, b"old", b"new", 3, 1);
        assert!(fs::metadata(temp.path().join(format!("w/d/r.{}.0.spr", x >> 5))).unwrap().len() < 32 << 10);
    }
}

#[test]
fn archive_lock_is_exclusive_until_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Archive::open(tmp.path(), options()).unwrap();
    let d = a.dimension(".LOCK", "d").unwrap();
    let error = Archive::open(tmp.path(), options()).err().expect("second writer opened");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(error.to_string().contains("another spectators process"));
    drop(a);
    let _next = Archive::open(tmp.path(), options()).unwrap();
    assert!(d.get(0, 0).is_err()); // A stale dimension cannot run recovery under the new writer.
}

#[test]
fn portable_directory_names() {
    for (name, expected) in [
        ("", "_"),
        ("...", "___"),
        ("a. .", "a___"),
        ("CON", "CON_"),
        ("prn", "prn_"),
        ("AuX.txt", "AuX_.txt"),
        ("nul.tar.gz", "nul_.tar.gz"),
        ("CoM1", "CoM1_"),
        ("lpt9.ext", "lpt9_.ext"),
        ("COM0", "COM0"),
        ("LPT10", "LPT10"),
        ("CONsole", "CONsole"),
    ] {
        assert_eq!(sanitize(name), expected);
        assert_eq!(sanitize(expected), expected);
    }
}

#[test]
fn undeletable_stale_tmp_does_not_prevent_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    d.put(1, 0, "base".into(), Bytes::new(), 1, 1);
    drop(d);
    drop(a);
    fs::create_dir(tmp.path().join("w/d/r.0.0.spr.tmp")).unwrap();
    let (_a, d) = open(tmp.path());
    check(&d, 1, 0, b"base", b"", 1, 1);
}

#[test]
fn compaction_salvages_valid_records_and_invalidates_cached_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    d.put(0, 0, "bad-base".into(), Bytes::new(), 1, 1);
    d.put(1, 0, "base".into(), "bad-patch".into(), 2, 2);
    d.put(2, 0, vec![0; 2 << 20].into(), Bytes::new(), 1, 1);
    a.flush().unwrap();
    check(&d, 0, 0, b"bad-base", b"", 1, 1);
    check(&d, 1, 0, b"base", b"bad-patch", 2, 2);
    let path = tmp.path().join("w/d/r.0.0.spr");
    let bytes = fs::read(&path).unwrap();
    let mut f = OpenOptions::new().write(true).open(&path).unwrap();
    for needle in [b"bad-base".as_slice(), b"bad-patch"] {
        let off = bytes.windows(needle.len()).position(|w| w == needle).unwrap();
        f.seek(SeekFrom::Start(off as u64)).unwrap();
        f.write_all(b"X").unwrap();
    }
    drop(f);
    d.put(2, 0, "ok".into(), Bytes::new(), 3, 3);
    a.flush().unwrap();
    assert_eq!(a.stats().compactions, 1);
    let verify = |d: &Dimension| {
        assert!(!d.contains(0, 0).unwrap());
        assert!(d.get(0, 0).unwrap().is_none());
        assert_eq!(d.region(0, 0).unwrap().unwrap().present[0], 6);
        check(d, 1, 0, b"base", b"", 2, 2);
        check(d, 2, 0, b"ok", b"", 3, 3);
    };
    verify(&d);
    drop(d);
    drop(a);
    let (_a, d) = open(tmp.path());
    verify(&d);
}

#[test]
fn torn_header_and_first_bad_record_keep_the_other_49() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    for id in 0..50 {
        d.put(id % 32, id / 32, vec![id as u8; 100].into(), Bytes::new(), 1, 1);
    }
    drop(d);
    drop(a);
    let path = tmp.path().join("w/d/r.0.0.spr");
    let mut bytes = fs::read(&path).unwrap();
    let first = bytes[disk::HEADER + 19] as i32;
    bytes[disk::HEADER + 19] ^= 1;
    bytes[24 + 24 * SLOTS] ^= 1;
    fs::write(&path, &bytes).unwrap();
    let (a, d) = open(tmp.path());
    for id in 0..50 {
        if id == first {
            assert!(!d.contains(id % 32, id / 32).unwrap());
        } else {
            check(&d, id % 32, id / 32, &[id as u8; 100], b"", 1, 1);
        }
    }
    assert_eq!(a.stats().recovered_records, 49);
    assert_eq!(fs::metadata(path).unwrap().len(), bytes.len() as u64);
}

#[test]
fn full_scan_counts_interior_garbage_and_truncates_only_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    d.put(0, 0, "first".into(), Bytes::new(), 1, 1);
    a.flush().unwrap();
    let path = tmp.path().join("w/d/r.0.0.spr");
    let split = fs::metadata(&path).unwrap().len() as usize;
    d.put(1, 0, vec![7; 200_000].into(), Bytes::new(), 2, 1);
    drop(d);
    drop(a);
    let mut bytes = fs::read(&path).unwrap();
    bytes[0] ^= 1;
    // A plausible but false record spans the actual next header, which straddles a scan window.
    let mut garbage = bytes[split..split + 19].to_vec();
    garbage.resize(65535 - (split - disk::HEADER), 0);
    let skipped = garbage.len();
    bytes.splice(split..split, garbage);
    let end = bytes.len();
    bytes.extend_from_within(split..split + 18);
    fs::write(&path, bytes).unwrap();
    let (a, d) = open(tmp.path());
    check(&d, 0, 0, b"first", b"", 1, 1);
    check(&d, 1, 0, &vec![7; 200_000], b"", 2, 1);
    assert_eq!(a.stats().recovered_records, 2);
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len(), end);
    assert_eq!(u64::from_le_bytes(bytes[16..24].try_into().unwrap()), skipped as u64);
}

#[test]
fn retry_does_not_delay_new_flush_sized_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Archive::open(tmp.path(), Options { flush_bytes: 100, ..options() }).unwrap();
    let d = a.dimension("w", "d").unwrap();
    fs::create_dir(tmp.path().join("w/d/r.0.0.spr")).unwrap();
    d.put(0, 0, "x".into(), Bytes::new(), 1, 1);
    assert!(a.flush().is_err());
    d.put(32, 0, vec![7; 100].into(), Bytes::new(), 1, 1);
    let start = Instant::now();
    while a.stats().bytes_written == 0 {
        assert!(start.elapsed() < Duration::from_secs(1), "flush_bytes ignored during retry");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn queue_cap_counts_flight_and_admits_pending_replacements() {
    let tmp = tempfile::tempdir().unwrap();
    let a = Archive::open(tmp.path(), Options { max_pending_bytes: 8, flush_bytes: 8, ..options() }).unwrap();
    let d = a.dimension("w", "d").unwrap();
    let lease = a.shared.region(d.key(0, 0), true).unwrap();
    let disk = lease.handle.write().unwrap();
    d.put(0, 0, "abcd".into(), Bytes::new(), 1, 1);
    d.put_patches(0, 0, "1234".into(), 2);
    let start = Instant::now();
    while a.shared.queue.lock().unwrap().flight_bytes != 8 {
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::yield_now();
    }
    d.put(1, 0, "x".into(), Bytes::new(), 1, 1);
    d.put_patches(2, 0, "x".into(), 1);
    d.put_patches(0, 0, "longer".into(), 3);
    d.put(0, 0, "updated".into(), "ok".into(), 4, 2);
    assert_eq!(a.stats().dropped, 2);
    assert_eq!(a.stats().pending_bytes, 17);
    drop(disk);
    drop(lease);
    a.flush().unwrap();
    assert!(!d.contains(1, 0).unwrap());
    check(&d, 0, 0, b"updated", b"ok", 4, 2);
    d.put(2, 0, "123456789".into(), Bytes::new(), 1, 1);
    assert_eq!(a.stats().dropped, 3);
    d.put(2, 0, "ok".into(), Bytes::new(), 1, 1);
    check(&d, 2, 0, b"ok", b"", 1, 1);
}

#[test]
fn failed_compaction_obeys_backoff_across_flushes() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, d) = open(tmp.path());
    d.put(0, 0, vec![7; 2 << 20].into(), Bytes::new(), 1, 1);
    a.flush().unwrap();
    let stale = tmp.path().join("w/d/r.0.0.spr.tmp");
    fs::create_dir(&stale).unwrap();
    d.put(0, 0, "new".into(), Bytes::new(), 2, 1);
    a.flush().unwrap();
    assert_eq!(a.stats().write_errors, 1);
    for _ in 0..3 {
        a.flush().unwrap();
    }
    assert_eq!(a.stats().write_errors, 1);
    fs::remove_dir(stale).unwrap();
    let start = Instant::now();
    while a.stats().compactions == 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    check(&d, 0, 0, b"new", b"", 2, 1);
}

#[test]
fn compaction_backoff_doubles_per_region_and_resets() {
    let a = Key { dim: 0, rx: 0, rz: 0 };
    let b = Key { rx: 1, ..a };
    let mut retries = Retries::new();
    for seconds in [2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
        compaction_result(&mut retries, a, Err(io::Error::other("busy"))).unwrap_err();
        assert_eq!(retries[&a].delay, Duration::from_secs(seconds));
    }
    compaction_result(&mut retries, b, Err(io::Error::other("busy"))).unwrap_err();
    assert_eq!(retries[&b].delay, RETRY);
    compaction_result(&mut retries, a, Ok(())).unwrap();
    compaction_result(&mut retries, a, Err(io::Error::other("busy"))).unwrap_err();
    assert_eq!(retries[&a].delay, RETRY);
}
