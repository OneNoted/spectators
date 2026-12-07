use std::{env, fs, path::PathBuf};

const INDEX_FORMAT: u64 = 2;

fn hash(bytes: &[u8], start: u64) -> u64 {
    bytes.iter().fold(start, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3))
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=crates/atlas/data");
    let mut tables: Vec<_> = fs::read_dir(root.join("crates/atlas/data")).unwrap().map(|f| f.unwrap().path()).collect();
    tables.sort();
    let version = tables.iter().fold(INDEX_FORMAT, |h, p| hash(&fs::read(p).unwrap(), h));
    println!("cargo:rustc-env=MAP_INDEX_VERSION={version:016x}");

    println!("cargo:rerun-if-changed=web/dist");
    let dist = root.join("web/dist");
    let built = ["index.html", "map.js", "map.css", "inter.woff2"].iter().all(|f| dist.join(f).is_file());
    let mut table = String::from("&[\n");
    for (name, mime) in
        [("index.html", "text/html; charset=utf-8"), ("map.js", "text/javascript"), ("map.css", "text/css"), ("inter.woff2", "font/woff2")]
    {
        let path = if built {
            dist.join(name)
        } else if name == "index.html" {
            let path = out.join(name);
            fs::write(&path, "<!doctype html><meta charset=utf-8><title>World map</title><p>The web map wasn't built. Run <code>mise run web:build</code> then rebuild spectators.</p>").unwrap();
            path
        } else {
            continue;
        };
        let etag = format!("\"{:016x}\"", hash(&fs::read(&path).unwrap(), 1));
        table.push_str(&format!("({name:?}, {mime:?}, {etag:?}, include_bytes!({path:?})),\n"));
    }
    fs::write(out.join("map_assets.rs"), table + "]").unwrap();
}
