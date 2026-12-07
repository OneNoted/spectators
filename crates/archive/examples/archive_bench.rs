//! Exercise the archive through its public API. The OS page cache is shared across reopen.
use std::env;
use std::fs;
use std::hint::black_box;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use spectators_archive::{Archive, Dimension, Options};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn payload(&mut self, mean: usize) -> Bytes {
        let size = mean / 3 + self.next() as usize % (mean * 4 / 3 + 1);
        let mut data = vec![0; size];
        let mut words = data.chunks_exact_mut(8);
        for word in &mut words {
            word.copy_from_slice(&self.next().to_le_bytes());
        }
        let tail = words.into_remainder();
        tail.copy_from_slice(&self.next().to_le_bytes()[..tail.len()]);
        Bytes::from(data)
    }
}

fn spiral(n: usize) -> (i32, i32) {
    if n == 0 {
        return (0, 0);
    }
    let r = n.isqrt().div_ceil(2) as i32;
    let side = 2 * r;
    let i = (n - (side as usize - 1).pow(2)) as i32;
    let step = i % side;
    match i / side {
        0 => (r, 1 - r + step),
        1 => (r - 1 - step, r),
        2 => (-r, r - 1 - step),
        _ => (1 - r + step, -r),
    }
}

fn pace(archive: &Archive, n: usize) {
    if n.is_multiple_of(256) {
        while archive.stats().pending_bytes > 256 << 20 {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn disk_size(root: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(root.join("bench/world"))? {
        total += entry?.metadata()?.len();
    }
    Ok(total)
}

fn latency(label: &str, dim: &Dimension, count: usize) -> io::Result<()> {
    let mut rng = Random(0x1deca7);
    let mut times = Vec::with_capacity(100_000);
    for _ in 0..100_000 {
        let (x, z) = spiral(rng.next() as usize % count);
        let start = Instant::now();
        let chunk = dim.get(x, z)?.ok_or(io::Error::other("missing benchmark chunk"))?;
        times.push(start.elapsed().as_nanos());
        black_box(chunk);
    }
    times.sort_unstable();
    println!(
        "{label} random get (100000, us): p50 {:.2}  p99 {:.2}  max {:.2}",
        times[49_999] as f64 / 1000.,
        times[98_999] as f64 / 1000.,
        times[99_999] as f64 / 1000.
    );
    Ok(())
}

fn open(root: &Path, sync: bool, open_regions: usize) -> io::Result<Archive> {
    Archive::open(root, Options { cache_bytes: 0, max_pending_bytes: usize::MAX, sync, open_regions, ..Default::default() })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut count = 1_000_000;
    let mut mean = 6500;
    let mut dir = None;
    let mut sync = true;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--chunks" => count = args.next().ok_or("missing --chunks")?.parse()?,
            "--payload" => mean = args.next().ok_or("missing --payload")?.parse()?,
            "--dir" => dir = Some(PathBuf::from(args.next().ok_or("missing --dir")?)),
            "--no-sync" => sync = false,
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    if count == 0 || mean == 0 {
        return Err("--chunks and --payload must be positive".into());
    }
    let temp;
    let root = match dir {
        Some(ref path) => {
            fs::create_dir_all(path)?;
            if fs::read_dir(path)?.next().is_some() {
                return Err("--dir must be empty".into());
            }
            path.as_path()
        }
        None => {
            temp = tempfile::tempdir()?;
            temp.path()
        }
    };
    println!("chunks {count}  mean payload {mean} B  sync {sync}");
    let archive = open(root, sync, 128)?;
    let dim = archive.dimension("bench", "world")?;
    let mut rng = Random(0x1bad_f00d_cafe);
    let start = Instant::now();
    let mut payload = 0u64;
    for n in 0..count {
        let (x, z) = spiral(n);
        let data = rng.payload(mean);
        payload += data.len() as u64;
        dim.put(x, z, data, Bytes::new(), 1, 1);
        pace(&archive, n);
    }
    let flush = Instant::now();
    archive.flush()?;
    let flushed = flush.elapsed();
    assert_eq!(archive.stats().dropped, 0);
    let elapsed = start.elapsed().as_secs_f64();
    let size = disk_size(root)?;
    let regions = dim.regions()?;
    println!("ingest to flush: {elapsed:.3} s  {:.0} chunks/s  {:.1} MB/s", count as f64 / elapsed, payload as f64 / 1e6 / elapsed);
    println!("final ingest flush: {:.3} s", flushed.as_secs_f64());
    println!(
        "disk: {size} B  {} regions  {:.2} B/chunk  overhead {:.3}% vs {payload} payload B",
        regions.len(),
        size as f64 / count as f64,
        (size as f64 / payload as f64 - 1.) * 100.
    );
    drop(dim);
    drop(archive);

    let start = Instant::now();
    let archive = open(root, sync, regions.len())?;
    let dim = archive.dimension("bench", "world")?;
    assert!(dim.get(0, 0)?.is_some());
    println!("reopen + first get: {:.3} ms", start.elapsed().as_secs_f64() * 1000.);
    for &(rx, rz) in &regions {
        dim.contains(rx << 5, rz << 5)?;
    }
    latency("warm region handles", &dim, count)?;
    drop(dim);
    drop(archive);

    let archive = open(root, sync, 128)?;
    let dim = archive.dimension("bench", "world")?;
    latency("cold reopen, 128 region handles, OS cache warm", &dim, count)?;
    let start = Instant::now();
    for _ in 0..100 {
        for x in -32..=32 {
            for z in -32..=32 {
                black_box(dim.contains(x, z)?);
            }
        }
    }
    println!("contains (65x65 x 100): {:.0} lookups/s", 422_500. / start.elapsed().as_secs_f64());
    let start = Instant::now();
    let fifth = count / 5;
    for n in 0..2 * fifth {
        let (x, z) = spiral(n);
        if n < fifth {
            dim.put(x, z, rng.payload(mean), Bytes::new(), 2, 1);
        } else {
            dim.put_patches(x, z, rng.payload((mean / 10).max(1)), 3);
        }
        pace(&archive, n);
    }
    archive.flush()?;
    assert_eq!(archive.stats().dropped, 0);
    println!(
        "rewrite {fifth} bases + {fifth} patches: {:.3} s  {} compactions  {} final disk B",
        start.elapsed().as_secs_f64(),
        archive.stats().compactions,
        disk_size(root)?
    );
    let proc = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let rss = proc.lines().find_map(|s| s.strip_prefix("VmHWM:")).map(str::trim).unwrap_or("n/a");
    println!("peak RSS: {rss}");
    Ok(())
}
