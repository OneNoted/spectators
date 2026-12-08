use super::*;
use crate::{
    protocol::{
        codec::{block_pos, packet, WireWrite},
        ids::{play, PROTOCOL},
    },
    terrain::now,
};
use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    Extension, Router,
};
use bytes::{BufMut, BytesMut};
use flate2::read::GzDecoder;
use rusqlite::params;
use serde_json::json;
use spectators_atlas::{
    placement::{obfuscate_seed, sets},
    registry::vanilla_dimension,
    tile::Tile,
};
use std::{
    fs,
    io::Read,
    net::SocketAddr,
    time::{Duration, UNIX_EPOCH},
};
use tempfile::{tempdir, TempDir};
use tower::ServiceExt;

const NAME: &str = "minecraft:overworld";
const DIR: &str = "minecraft_overworld";
struct Fixture {
    _tmp: TempDir,
    cfg: Config,
    archive: Arc<Archive>,
    world: Arc<str>,
}
impl Fixture {
    fn new() -> Result<Self> {
        let tmp = tempdir()?;
        let cfg = Config { data_dir: tmp.path().into(), map: MapConfig { seed: Some(3), ..Default::default() }, ..Default::default() };
        let archive = Arc::new(Archive::open(&cfg.data_dir.join("world"), Default::default())?);
        Ok(Self { _tmp: tmp, cfg, archive, world: format!("{:016x}", obfuscate_seed(3) as u64).into() })
    }
    fn start(&self) -> Result<(Arc<Map>, mpsc::Sender<Ingest>)> {
        Map::start(&self.cfg, self.archive.clone())
    }
    fn dimension(&self, tx: &mpsc::Sender<Ingest>) -> Result<()> {
        tx.send(Ingest::Dimension {
            world: self.world.clone(),
            dimension: NAME.into(),
            info: vanilla_dimension(NAME).unwrap(),
            biomes: vec!["minecraft:plains".into()],
        })?;
        Ok(())
    }
    fn chunk(&self, tx: Option<&mpsc::Sender<Ingest>>, x: i32, z: i32, feature: u32, patches: Bytes) -> Result<()> {
        let frame = bench::framed(&mut bench::sample(3, feature), x, z);
        self.archive.dimension(&self.world, NAME)?.put(x, z, frame.clone(), patches.clone(), 5, PROTOCOL as u16);
        if let Some(tx) = tx {
            tx.send(Ingest::Chunk { world: self.world.clone(), dimension: NAME.into(), x, z, frame, patches, seen: 5 })?;
        }
        Ok(())
    }
    fn tile(&self, level: i32, x: i32, z: i32) -> Result<Tile> {
        let bytes = queries::tile(&self.cfg.data_dir.join("map"), &self.world, DIR, level, x, z)?;
        let mut data = vec![];
        GzDecoder::new(&bytes[..]).read_to_end(&mut data)?;
        Ok(Tile::decode(&data).unwrap())
    }
    fn db(&self) -> Result<Connection> {
        Ok(Connection::open(self.cfg.data_dir.join("map/index.sqlite"))?)
    }
}
fn patch(x: i32, y: i32, z: i32, state: u32) -> Bytes {
    let mut p = packet(play::BLOCK_UPDATE);
    p.put_i64(block_pos(x, y, z));
    p.put_varint(state as i32);
    let mut b = BytesMut::new();
    b.put_u32(p.len() as u32);
    b.extend_from_slice(&p);
    b.freeze()
}
fn num(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn ingest_replacement_overlay_and_pyramid() -> Result<()> {
    let f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    f.chunk(Some(&tx), -1, -1, 1, Bytes::new())?;
    m.finish()?;
    let db = f.db()?;
    assert_eq!(num(&db, "SELECT count(*) FROM hint"), 1);
    let old = num(&db, "SELECT version FROM tile WHERE level=0");
    let (m, tx) = f.start()?;
    tx.send(Ingest::Chunk {
        world: f.world.clone(),
        dimension: NAME.into(),
        x: 0,
        z: 0,
        frame: Bytes::from_static(&[0xff]),
        patches: Bytes::new(),
        seen: 0,
    })?;
    f.chunk(Some(&tx), -1, -1, 0, patch(-16, 113, -16, bench::state("gold_block")))?;
    tx.send(Ingest::Seen { world: f.world.clone(), dimension: NAME.into(), x: -1, z: -1, seen: 77 })?;
    assert_eq!(m.finish()?.malformed, 1);
    assert_eq!(num(&db, "SELECT chunks FROM dimension"), 1);
    assert_eq!(num(&db, "SELECT count(*) FROM poi"), 0);
    assert_eq!(num(&db, "SELECT count(*) FROM hint"), 0);
    assert_eq!(num(&db, "SELECT count(*) FROM tile"), 8);
    assert!(num(&db, "SELECT version FROM tile WHERE level=0") > old);
    let bits: [u8; 128] = db.query_row("SELECT present FROM region WHERE rx=-1 AND rz=-1", [], |r| r.get(0))?;
    assert_eq!(bits[127], 128);
    assert!(bits[..127].iter().all(|&b| b == 0));
    let t = f.tile(0, -1, -1)?;
    let col = 496 * 512 + 496;
    assert_eq!((t.block[col], t.height[col], t.seen[1023]), (bench::state("gold_block") as u16, 113, 77));
    let parent = f.tile(1, -1, -1)?;
    assert_eq!((parent.block[504 * 512 + 504], parent.seen[1023]), (t.block[col], 77));
    assert_eq!(num(&db, "SELECT value+0 FROM meta WHERE key='clean'"), 1);
    Ok(())
}

#[test]
fn recovery_visits_recent_regions_and_rebuild_keeps_pins() -> Result<()> {
    let f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    f.chunk(Some(&tx), 0, 0, 0, Bytes::new())?;
    f.chunk(Some(&tx), 32, 0, 0, Bytes::new())?;
    m.finish()?;
    drop(m);
    f.chunk(None, 0, 0, 1, Bytes::new())?;
    f.chunk(None, 32, 0, 1, Bytes::new())?;
    f.archive.flush()?;
    let old = f.cfg.data_dir.join("world").join(&*f.world).join(DIR).join("r.1.0.spr");
    fs::File::options().write(true).open(old)?.set_modified(UNIX_EPOCH + Duration::from_secs(u64::from(now()) - 600))?;
    let db = f.db()?;
    db.execute("UPDATE meta SET value='0' WHERE key='clean'", [])?;
    db.execute(
        "INSERT INTO marker(world,dimension,x,z,label,color,note,created) VALUES(?,?,0,0,'pin','#112233','',0)",
        params![&*f.world, DIR],
    )?;
    let (m, _) = f.start()?;
    assert_eq!(m.join()?.chunks, 1);
    drop(m);
    assert_eq!(num(&db, "SELECT count(*) FROM hint"), 1);
    db.execute("UPDATE meta SET value='old' WHERE key='index_version'", [])?;
    let (m, _) = f.start()?;
    assert_eq!(m.join()?.chunks, 2);
    assert_eq!(num(&db, "SELECT count(*) FROM hint"), 2);
    assert_eq!(num(&db, "SELECT chunks FROM dimension"), 2);
    assert_eq!(num(&db, "SELECT count(*) FROM marker"), 1);
    Ok(())
}

#[test]
fn block_and_biome_palettes() -> Result<()> {
    let (registry, b) = colors::blocks(None)?;
    assert_eq!(b.len(), spectators_atlas::blocks::Blocks::get().state_count() * 4);
    let counts = registry["counts"].as_array().unwrap();
    let names = registry["names"].as_array().unwrap();
    let mut offset = 0;
    for (name, n) in names.iter().zip(counts) {
        let size = n.as_u64().unwrap() as usize * 4;
        let rgba = &b[offset..offset + 4];
        assert!(b[offset..offset + size].chunks_exact(4).all(|s| s == rgba));
        match name.as_str().unwrap() {
            "grass_block" => assert_eq!(rgba[3], 1),
            "oak_leaves" => assert_eq!(rgba[3], 2),
            "water" => assert_eq!(rgba[3], 3),
            _ => {}
        }
        offset += size;
    }
    assert_eq!(offset, b.len());
    let tmp = tempdir()?;
    let p = tmp.path().join("colors");
    fs::write(&p, "stone #123456\n")?;
    let (_, custom) = colors::blocks(Some(&p))?;
    assert_eq!(&custom[4..8], &[0x12, 0x34, 0x56, 0]);
    assert_eq!(&b[8..], &custom[8..]);
    let biomes = colors::biomes(vec!["minecraft:plains".into(), "custom:biome".into()]);
    assert_eq!(biomes[0]["water"], "#44aff5");
    assert_eq!(biomes[1]["grass"], "#8eb971");
    Ok(())
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    local: bool,
    headers: &[(&str, &str)],
    body: Value,
) -> Result<(StatusCode, axum::http::HeaderMap, Bytes)> {
    let peer: SocketAddr = if local { "127.0.0.1:1" } else { "192.0.2.1:1" }.parse()?;
    let mut req = Request::builder().method(method).uri(path);
    if !headers.iter().any(|(k, _)| *k == "host") {
        req = req.header(header::HOST, "localhost");
    }
    for &(k, v) in headers {
        req = req.header(k, v);
    }
    let req = req.body(if body.is_null() { Body::empty() } else { Body::from(body.to_string()) })?;
    let r = router.clone().layer(Extension(ConnectInfo(peer))).oneshot(req).await?;
    let (parts, body) = r.into_parts();
    Ok((parts.status, parts.headers, to_bytes(body, 8 << 20).await?))
}
async fn get(router: &Router, path: &str) -> Result<Value> {
    let (s, _, b) = call(router, Method::GET, path, true, &[], Value::Null).await?;
    assert_eq!(s, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&b));
    Ok(serde_json::from_slice(&b)?)
}

#[tokio::test]
async fn read_api_and_marker_auth() -> Result<()> {
    let mut f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    for x in [0, 3, 6, 16] {
        f.chunk(Some(&tx), x, 0, 1, Bytes::new())?;
    }
    let set = sets().iter().find(|s| s.name == "villages").unwrap();
    let (x, z) = set.candidate(3, (1, 0));
    f.chunk(Some(&tx), x, z, 0, Bytes::new())?;
    m.finish()?;
    drop(m);
    let base = format!("/api/w/{}/{DIR}", f.world);
    let pins = format!("{base}/markers");
    let draft = json!({"x":2,"y":null,"z":1,"label":"pin","color":"#abcd01","note":""});
    let json_headers = [("content-type", "application/json")];
    for token in [None, Some("test-token".into())] {
        f.cfg.map.edit_token = token.clone();
        let (m, tx) = f.start()?;
        let hub = Arc::new(Hub::new(&f.cfg, None, None));
        let r = http::router(m.clone(), hub, tokio::sync::watch::channel(vec![]).1, tokio::sync::watch::channel(Default::default()).1);
        let info = get(&r, "/api/info").await?;
        assert_eq!(info["can_edit"], token.is_none());
        assert_eq!(info["archive"]["dropped"], 0, "the map can tell when archive writes were lost");
        assert_eq!(info["worlds"][0]["seed_known"], true);
        assert_eq!(info["worlds"][0]["dimensions"][0]["chunks"], 5);
        let refs = get(&r, &format!("{base}/tiles")).await?;
        assert!(refs["tiles"].as_array().unwrap().len() >= 8);
        let (s, h, b) = call(&r, Method::GET, &format!("{base}/tile/0/0/0?v=1"), true, &[], Value::Null).await?;
        assert_eq!(s, 200);
        assert_eq!(h[header::CONTENT_ENCODING], "gzip");
        assert_eq!(&b[..2], &[0x1f, 0x8b]);
        let found = get(&r, &format!("{base}/structures?near=0,0")).await?;
        assert_eq!(found.as_array().unwrap().len(), 2);
        assert_eq!(found[0]["chunks"], 3);
        assert_eq!(found[0]["x"], 48);
        let pois = get(&r, &format!("{base}/pois?bbox=0,0,63,15&kinds=bell")).await?;
        assert_eq!(pois.as_array().unwrap().len(), 2);
        let grid = get(&r, &format!("{base}/grid?set=villages&bbox=0,0,67,0")).await?;
        assert_eq!(grid["cells"][0]["known"], 4);
        assert_eq!(grid["cells"][0]["found"], true);
        assert_eq!(grid["cells"][1]["candidate"], json!([x, z]));
        assert_eq!(grid["cells"][1]["candidate_known"], true);
        let empty = get(&r, &format!("{base}/explore?set=villages&near=0,0&limit=5")).await?;
        let cells = empty["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 5);
        let mut last = 0;
        for c in cells {
            assert_eq!(c["found"], false);
            assert_eq!(c["candidate_known"], false);
            let d = c["candidate"].as_array().unwrap().iter().map(|n| (n.as_i64().unwrap() * 16 + 8).pow(2)).sum::<i64>();
            assert!(d >= last);
            last = d;
        }
        let (s, _, _) = call(&r, Method::GET, &format!("{base}/grid?set=villages&bbox=0,0,99000,99000"), true, &[], Value::Null).await?;
        assert_eq!(s, 400);
        let (s, _, _) = call(&r, Method::GET, &format!("{base}/pois?bbox=0,0,99000,99000"), true, &[], Value::Null).await?;
        assert_eq!(s, 400);
        let (s, _, _) = call(&r, Method::GET, "/api/w/unknown/biomes", true, &[], Value::Null).await?;
        assert_eq!(s, 404);
        let (s, _, _) = call(&r, Method::GET, "/api/w/unknown/unknown/tile/0/0/0", true, &[], Value::Null).await?;
        assert_eq!(s, 404);
        let (s, h, html) = call(&r, Method::GET, "/", true, &[], Value::Null).await?;
        assert_eq!(s, 200);
        assert_eq!(h[header::CACHE_CONTROL], "no-cache");
        assert!(h.contains_key(header::CONTENT_SECURITY_POLICY));
        assert!(!h.contains_key(header::X_FRAME_OPTIONS));
        let html = std::str::from_utf8(&html)?;
        assert!(html.contains("mise run web:build") || html.contains("map.js"));
        assert_eq!(call(&r, Method::GET, "/", true, &[("if-none-match", h[header::ETAG].to_str()?)], Value::Null).await?.0, 304);
        let (s, _, _) = call(&r, Method::POST, &pins, false, &json_headers, draft.clone()).await?;
        assert_eq!(s, 403);
        if token.is_some() {
            assert_eq!(call(&r, Method::POST, &pins, true, &json_headers, draft.clone()).await?.0, 403);
        }
        let mut headers = json_headers.to_vec();
        if token.is_some() {
            headers.push(("authorization", "Bearer test-token"));
        }
        let local = token.is_none();
        let mut cross = headers.clone();
        cross.push(("origin", "https://elsewhere.test"));
        assert_eq!(call(&r, Method::POST, &pins, local, &cross, draft.clone()).await?.0, 403);
        let unsupported: Vec<_> = headers.iter().copied().filter(|(k, _)| *k != "content-type").collect();
        assert_eq!(call(&r, Method::POST, &pins, local, &unsupported, draft.clone()).await?.0, 415);
        headers.push(("origin", "https://localhost"));
        for (k, v) in [("label", json!("")), ("note", json!("n".repeat(401))), ("color", json!("#xyz123")), ("x", json!(-30_000_001))] {
            let mut invalid = draft.clone();
            invalid[k] = v;
            assert_eq!(call(&r, Method::POST, &pins, local, &headers, invalid).await?.0, 400);
        }
        let mut notifications = m.events.subscribe();
        let (s, _, b) = call(&r, Method::POST, &pins, local, &headers, draft.clone()).await?;
        assert_eq!(s, 200);
        assert_eq!(notifications.try_recv()?.0, "markers");
        let p: Value = serde_json::from_slice(&b)?;
        let path = format!("/api/markers/{}", p["id"]);
        assert_eq!(get(&r, &pins).await?[0], p);
        assert_eq!(call(&r, Method::PUT, &path, local, &headers, draft.clone()).await?.0, 200);
        assert_eq!(call(&r, Method::DELETE, &path, local, &unsupported, draft.clone()).await?.0, 415);
        assert_eq!(call(&r, Method::DELETE, &path, local, &headers, Value::Null).await?.0, 204);
        assert_eq!(call(&r, Method::DELETE, &path, local, &headers, Value::Null).await?.0, 404);
        if token.is_some() {
            f.chunk(Some(&tx), 3, 0, 0, Bytes::new())?;
            m.finish()?;
            let changed = get(&r, &format!("{base}/structures?near=0,0")).await?;
            assert_eq!(changed.as_array().unwrap().len(), 3);
            assert!(changed.as_array().unwrap().iter().all(|s| s["chunks"] == 1));
        } else {
            m.finish()?;
        }
    }
    Ok(())
}

#[test]
fn dirty_evictions_coalesce_and_survive_reopening() -> Result<()> {
    let f = Fixture::new()?;
    let (m, tx) = f.start()?;
    for rx in 0..18 {
        f.chunk(Some(&tx), rx * 32, 0, 0, Bytes::new())?;
    }
    f.chunk(Some(&tx), 0, 1, 1, Bytes::new())?;
    m.finish()?;
    let t = f.tile(0, 0, 0)?;
    assert_eq!(t.seen[0], 5);
    assert_eq!(t.seen[32], 5);
    assert_eq!(num(&f.db()?, "SELECT count(*) FROM tile WHERE level=0"), 18);
    assert!(fs::read_dir(m.root.join("staging"))?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn subject_stream_sends_one_offline_position() -> Result<()> {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
        net::{TcpListener, TcpStream},
        time::timeout,
    };
    async fn pose(lines: &mut Lines<BufReader<TcpStream>>) -> Result<Value> {
        while let Some(line) = lines.next_line().await? {
            if line == "event: subject" {
                let data = lines.next_line().await?.unwrap();
                return Ok(serde_json::from_str(data.strip_prefix("data: ").unwrap())?);
            }
        }
        anyhow::bail!("event stream closed")
    }
    let f = Fixture::new()?;
    let (m, _tx) = f.start()?;
    let hub = Arc::new(Hub::new(&f.cfg, None, None));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(http::serve(listener, m.clone(), hub.clone()));
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_all(b"GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n").await?;
    let mut lines = BufReader::new(stream).lines();
    assert!(timeout(Duration::from_millis(300), pose(&mut lines)).await.is_err());
    {
        let mut w = hub.feeds[0].world.state();
        w.terrain.set_world(f.world.to_string());
        w.dimension = NAME.into();
        w.subject = Some(crate::world::Subject { username: "fixture".into(), uuid: 0, entity_id: 0 });
        w.pose = Some(crate::world::Pose { x: 12., ..Default::default() });
        w.ready = true;
    }
    let live = timeout(Duration::from_secs(3), pose(&mut lines)).await??;
    assert_eq!(live["live"], true);
    assert_eq!(live["dimension"], DIR);
    hub.feeds[0].world.state().reset();
    let mut expected = live;
    expected["live"] = false.into();
    assert_eq!(timeout(Duration::from_secs(3), pose(&mut lines)).await??, expected);
    assert!(timeout(Duration::from_millis(550), pose(&mut lines)).await.is_err());
    server.abort();
    m.finish()?;
    Ok(())
}

#[tokio::test]
async fn entity_stream_introduces_who_is_seen_and_keeps_players_who_left() -> Result<()> {
    use crate::protocol::{ids::entity_type, packets as pk, Text};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
        net::{TcpListener, TcpStream},
        time::timeout,
    };
    async fn entities(lines: &mut Lines<BufReader<TcpStream>>) -> Result<Value> {
        while let Some(line) = timeout(Duration::from_secs(5), lines.next_line()).await?? {
            if line == "event: entities" {
                let data = lines.next_line().await?.unwrap();
                return Ok(serde_json::from_str(data.strip_prefix("data: ").unwrap())?);
            }
        }
        anyhow::bail!("event stream closed")
    }
    let f = Fixture::new()?;
    let (m, _tx) = f.start()?;
    let hub = Arc::new(Hub::new(&f.cfg, None, None));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(http::serve(listener, m.clone(), hub.clone()));
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_all(b"GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n").await?;
    let mut lines = BufReader::new(stream).lines();
    {
        let mut w = hub.feeds[0].world.state();
        w.terrain.set_world(f.world.to_string());
        w.dimension = NAME.into();
        w.subject = Some(crate::world::Subject { username: "fixture".into(), uuid: 1, entity_id: 0 });
        w.ready = true;
        w.apply_play(pk::player_info_add(7, "visitor", &[], 0, &Text::new("visitor")));
        w.apply_play(pk::add_entity(3, 7, entity_type::PLAYER, 5.0, 64.0, -5.25, 0.0, 0.0));
    }
    let seen = entities(&mut lines).await?;
    let visitor = &seen["add"][0];
    assert_eq!((&visitor["name"], &visitor["class"], &visitor["by"]), (&json!("visitor"), &json!("player"), &json!("fixture")));
    assert_eq!((&visitor["world"], &visitor["dimension"]), (&json!(&*f.world), &json!(DIR)));
    assert_eq!((&visitor["x"], &visitor["z"], &visitor["left"]), (&json!(5.0), &json!(-5.3), &Value::Null));

    hub.feeds[0].world.state().apply_play(pk::remove_entities(&[3]));
    let left = entities(&mut lines).await?;
    assert_eq!(left["add"][0]["id"], visitor["id"]);
    assert!(left["add"][0]["left"].as_u64().is_some_and(|t| now() - t as u32 <= 5));
    server.abort();
    m.finish()?;
    Ok(())
}

#[tokio::test]
async fn host_allowlist_covers_reads_streams_assets_and_edits() -> Result<()> {
    let mut f = Fixture::new()?;
    f.cfg.map.listen = "local.map.test:25568".into();
    f.cfg.map.allowed_hosts.push("Public.map.test".into());
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    m.finish()?;
    let (m, _tx) = f.start()?;
    let router = http::router(
        m.clone(),
        Arc::new(Hub::new(&f.cfg, None, None)),
        tokio::sync::watch::channel(vec![]).1,
        tokio::sync::watch::channel(Default::default()).1,
    );
    let pins = format!("/api/w/{}/{DIR}/markers", f.world);
    let peer = ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>()?);
    for (method, path) in [
        (Method::GET, "/api/info"),
        (Method::GET, "/api/events"),
        (Method::GET, "/"),
        (Method::GET, "/api/w/a/b/tile/0/0/0"),
        (Method::POST, &pins),
    ] {
        let req = Request::builder().method(method).uri(path).header("host", "foreign.test:25568").extension(peer).body(Body::empty())?;
        let res = router.clone().oneshot(req).await?;
        assert_eq!(res.status(), 421, "{path}");
        let msg: Value = serde_json::from_slice(&to_bytes(res.into_body(), 1024).await?)?;
        assert!(msg["error"].as_str().unwrap().contains("[map] allowed_hosts"));
    }
    let req = Request::builder().uri("/").version(axum::http::Version::HTTP_10).body(Body::empty())?;
    assert_eq!(router.clone().oneshot(req).await?.status(), 421);
    let draft = json!({"x":1,"z":2,"label":"pin","color":"#000000","note":""});
    for (host, can_edit) in
        [("PUBLIC.map.test:443", false), ("local.map.test", false), ("LocalHost:25568", true), ("127.42.0.2", true), ("[::1]:25568", true)]
    {
        let headers = [("host", host), ("content-type", "application/json")];
        let (s, _, b) = call(&router, Method::GET, "/api/info", true, &headers, Value::Null).await?;
        assert_eq!(s, 200);
        assert_eq!(serde_json::from_slice::<Value>(&b)?["can_edit"], can_edit);
        assert_eq!(call(&router, Method::POST, &pins, true, &headers, draft.clone()).await?.0, if can_edit { 200 } else { 403 });
    }
    m.finish()?;
    Ok(())
}

#[tokio::test]
async fn lagged_stream_requests_resync() -> Result<()> {
    use axum::body::HttpBody;
    let f = Fixture::new()?;
    let (m, _tx) = f.start()?;
    let (_pose, subject) = tokio::sync::watch::channel(vec![]);
    let (_scene, scene) = tokio::sync::watch::channel(Default::default());
    let router = http::router(m.clone(), Arc::new(Hub::new(&f.cfg, None, None)), subject, scene);
    let mut body =
        router.oneshot(Request::builder().uri("/api/events").header("host", "localhost").body(Body::empty())?).await?.into_body();
    for _ in 0..129 {
        m.events.send(("markers", "{}".into()))?;
    }
    let frame = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await.unwrap()?;
    assert_eq!(&frame.into_data().unwrap()[..], b"event: resync\ndata: {}\n\n");
    m.finish()?;
    Ok(())
}

#[test]
fn unchanged_hints_keep_the_cached_version() -> Result<()> {
    let f = Fixture::new()?;
    let mut versions = vec![];
    for feature in [1, 1, 0] {
        let (m, tx) = f.start()?;
        f.chunk(Some(&tx), 0, 0, feature, Bytes::new())?;
        m.finish()?;
        versions.push(num(&f.db()?, "SELECT hints_version FROM dimension"));
    }
    assert_eq!(versions[0], versions[1]);
    assert!(versions[2] > versions[1]);
    Ok(())
}

#[test]
fn truncated_tiles_survive_live_ingest_and_unclean_recovery() -> Result<()> {
    let f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.chunk(Some(&tx), 0, 0, 0, Bytes::new())?;
    m.finish()?;
    let path = tiles::file(&m.root.join("tiles").join(&*f.world).join(DIR), 0, 0, 0);
    fs::write(&path, [])?;
    let (m, tx) = f.start()?;
    for x in [1, 32] {
        f.chunk(Some(&tx), x, 0, 1, Bytes::new())?;
    }
    assert_eq!(m.finish()?.chunks, 2);
    assert_eq!(f.tile(0, 0, 0)?.seen[1], 5);
    assert_eq!(f.tile(0, 1, 0)?.seen[0], 5);
    fs::write(path, [])?;
    f.archive.flush()?;
    let db = f.db()?;
    db.execute("UPDATE meta SET value='0' WHERE key='clean'", [])?;
    let (m, tx) = f.start()?;
    drop(tx);
    // Let background recovery finish before closing the service.
    let metrics = m.join()?;
    assert_eq!(metrics.chunks, 3);
    assert_eq!(num(&db, "SELECT chunks FROM dimension"), 3);
    assert_eq!(f.tile(0, 0, 0)?.seen[..2], [5, 5]);
    assert_eq!(num(&db, "SELECT value+0 FROM meta WHERE key='clean'"), 1);
    Ok(())
}

#[test]
fn stop_interrupts_forced_reindex() -> Result<()> {
    let f = Fixture::new()?;
    for rx in 0..6 {
        for x in 0..3 {
            f.chunk(None, rx * 32 + x, 0, 1, Bytes::new())?;
        }
    }
    f.archive.flush()?;
    // Even old regions must be visited after an interrupted full rebuild.
    for entry in fs::read_dir(f.cfg.data_dir.join("world").join(&*f.world).join(DIR))? {
        fs::File::options().write(true).open(entry?.path())?.set_modified(UNIX_EPOCH + Duration::from_secs(60))?;
    }
    let root = f.cfg.data_dir.join("map");
    fs::create_dir_all(&root)?;
    let index = index::Index::open(&root, &f.cfg.data_dir.join("world"), broadcast::channel(1).0, true)?;
    let (_tx, rx) = mpsc::channel();
    let processed = index.run(f.archive.clone(), rx, mpsc::channel().1, |m| m.chunks >= 4, 1)?.chunks;
    assert_eq!(processed, 4);
    let db = f.db()?;
    assert_eq!(num(&db, "SELECT value+0 FROM meta WHERE key='clean'"), 0);
    assert_eq!(num(&db, "SELECT count(*) FROM replay WHERE next=1024"), 1);
    let (m, tx) = f.start()?;
    drop(tx);
    let rest = m.join()?;
    assert_eq!(processed + rest.chunks, 18);
    assert_eq!(num(&db, "SELECT chunks FROM dimension"), 18);
    assert_eq!(num(&db, "SELECT count(*) FROM hint"), 18);
    assert_eq!(num(&db, "SELECT value+0 FROM meta WHERE key='clean'"), 1);
    let snapshot = || -> Result<Vec<_>> {
        queries::rows(&db, "SELECT level,x,z FROM tile ORDER BY level,x,z", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .into_iter()
            .map(|(level, x, z)| Ok((level, x, z, queries::tile(&root, &f.world, DIR, level, x, z)?)))
            .collect()
    };
    let resumed = snapshot()?;
    let (m, tx) = Map::open(&f.cfg, f.archive.clone(), true)?;
    drop(tx);
    assert_eq!(m.join()?.chunks, 18);
    assert_eq!(snapshot()?, resumed);
    Ok(())
}

#[test]
fn archive_errors_and_colliding_dimensions_skip_only_the_bad_input() -> Result<()> {
    let f = Fixture::new()?;
    f.chunk(None, 0, 0, 1, Bytes::new())?;
    f.chunk(None, 32, 0, 1, Bytes::new())?;
    f.archive.flush()?;
    let world_dir = f.cfg.data_dir.join("world").join(&*f.world);
    fs::create_dir(world_dir.join("bad dimension"))?;
    fs::write(world_dir.join(DIR).join("r.1.0.spr"), b"truncated")?;
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    tx.send(Ingest::Dimension { world: f.world.clone(), dimension: DIR.into(), info: vanilla_dimension(NAME).unwrap(), biomes: vec![] })?;
    drop(tx);
    let result = m.join()?;
    assert_eq!(result.chunks, 1);
    assert_eq!(result.malformed, 3);
    assert!(!world_dir.join("bad_dimension").exists());
    assert_eq!(f.tile(0, 0, 0)?.seen[0], 5);
    Ok(())
}

#[tokio::test]
async fn structures_use_an_independent_reader() -> Result<()> {
    let f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.chunk(Some(&tx), 0, 0, 1, Bytes::new())?;
    m.finish()?;
    let router = http::router(
        m.clone(),
        Arc::new(Hub::new(&f.cfg, None, None)),
        tokio::sync::watch::channel(vec![]).1,
        tokio::sync::watch::channel(Default::default()).1,
    );
    let (ready, locked) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel::<()>();
    let hold = std::thread::spawn(move || {
        let _reader = m.reader.lock().unwrap();
        ready.send(()).unwrap();
        let _ = wait.recv();
    });
    locked.await?;
    let path = format!("/api/w/{}/{DIR}/structures?near=0,0", f.world);
    let result = tokio::time::timeout(Duration::from_secs(2), get(&router, &path)).await;
    drop(release);
    hold.join().unwrap();
    assert_eq!(result??[0]["chunks"], 1);
    Ok(())
}

#[tokio::test]
async fn containers_are_listed_per_world_with_what_they_hold() -> Result<()> {
    use crate::containers::Container;
    let f = Fixture::new()?;
    let (m, _tx) = f.start()?;
    let hub = Arc::new(Hub::new(&f.cfg, None, None));
    let (_pose, subject) = tokio::sync::watch::channel(vec![]);
    let (_scene, scene) = tokio::sync::watch::channel(Default::default());
    let router = http::router(m.clone(), hub.clone(), subject, scene);

    let stack = |item, count| crate::protocol::packets::item_stack(item, count);
    let barrel = Container {
        world: f.world.to_string(),
        dimension: DIR.into(),
        at: [3, 70, -2],
        also: None,
        block: "barrel".into(),
        owner: None,
        title: None,
        menu: 2,
        size: 63,
        slots: vec![stack(1, 64), Bytes::from_static(&[0]), stack(1, 6), stack(2, 1)],
        packed: vec![(2, 128)],
        seen: 5_000,
        by: "bot-a".into(),
    };
    hub.containers.record(barrel.clone());
    hub.containers.record(Container { world: "elsewhere".into(), ..barrel });

    let list = get(&router, &format!("/api/w/{}/containers", f.world)).await?;
    assert_eq!(list.as_array().map(Vec::len), Some(1), "only this world's");
    let c = &list[0];
    assert_eq!((c["x"].as_i64(), c["y"].as_i64(), c["z"].as_i64(), c["dimension"].as_str()), (Some(3), Some(70), Some(-2), Some(DIR)));
    assert_eq!(
        (c["block"].as_str(), c["by"].as_str(), c["seen"].as_u64(), c["slots"].as_u64(), c["used"].as_u64()),
        (Some("barrel"), Some("bot-a"), Some(5), Some(4), Some(3))
    );
    assert_eq!(c["items"], json!([["stone", 70], ["granite", 1]]), "stacks of one item are added up, the most first");
    assert_eq!(c["packed"], json!([["granite", 128]]), "and what is packed inside boxes is listed apart");
    assert_eq!(get(&router, &format!("/api/w/{}/carried", f.world)).await?, json!([]), "nobody is being watched");
    m.finish()?;
    Ok(())
}

#[tokio::test]
async fn a_viewer_reads_chunks_and_follows_a_feed() -> Result<()> {
    use crate::terrain::encode_patches;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
        net::{TcpListener, TcpStream},
        time::timeout,
    };
    async fn event(lines: &mut Lines<BufReader<TcpStream>>, name: &str) -> Result<Value> {
        while let Some(line) = timeout(Duration::from_secs(5), lines.next_line()).await.map_err(|_| anyhow!("no {name} event"))?? {
            if line.strip_prefix("event: ") == Some(name) {
                let data = lines.next_line().await?.unwrap();
                return Ok(serde_json::from_str(data.strip_prefix("data: ").unwrap())?);
            }
        }
        anyhow::bail!("event stream closed")
    }
    /// The packets of a chunk as a viewer gets it.
    fn unpacked(body: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut plain = vec![];
        GzDecoder::new(body).read_to_end(&mut plain)?;
        let (mut packets, mut rest) = (vec![], &plain[..]);
        while let Some((length, more)) = rest.split_first_chunk::<4>() {
            let (packet, more) = more.split_at(u32::from_be_bytes(*length) as usize);
            packets.push(packet.to_vec());
            rest = more;
        }
        Ok(packets)
    }
    let block = |x, y, z, state: i32| {
        let mut p = packet(play::BLOCK_UPDATE);
        p.put_i64(block_pos(x, y, z));
        p.put_varint(state);
        crate::protocol::Packet::new(p.freeze())
    };
    let site = tempdir()?;
    for (name, content) in [("index.html", "<!doctype html>"), ("viewer.js", "export {}"), ("notes.txt", "private")] {
        fs::write(site.path().join(name), content)?;
    }

    let mut f = Fixture::new()?;
    let (m, tx) = f.start()?;
    f.dimension(&tx)?;
    let changed = block(33, 70, 5, 9);
    f.chunk(Some(&tx), 2, 0, 0, encode_patches(std::slice::from_ref(&changed)))?;
    m.finish()?;
    drop(m);

    // a map without a viewer has no such page, and says so to its own
    let (m, _tx) = f.start()?;
    let hub = Arc::new(Hub::new(&f.cfg, None, None));
    let r = http::router(m.clone(), hub, tokio::sync::watch::channel(vec![]).1, tokio::sync::watch::channel(Default::default()).1);
    assert_eq!(get(&r, "/api/info").await?["viewer"], false);
    assert_eq!(call(&r, Method::GET, "/view/", true, &[], Value::Null).await?.0, StatusCode::NOT_FOUND);
    m.finish()?;
    drop((m, r));

    f.cfg.map.viewer = Some(site.path().into());
    let feed = |name: &str, port: u16| crate::config::NamedFeed {
        name: name.into(),
        world: None,
        addr: format!("127.0.0.1:{port}"),
        inject: None,
    };
    f.cfg.feeds = vec![feed("fixture", 1), feed("other", 2)];
    let (m, _tx) = f.start()?;
    let hub = Arc::new(Hub::new(&f.cfg, None, None));
    let r = http::router(m.clone(), hub.clone(), tokio::sync::watch::channel(vec![]).1, tokio::sync::watch::channel(Default::default()).1);
    assert_eq!(get(&r, "/api/info").await?["viewer"], true);

    // the viewer's own files, and nothing else from its folder or above it
    let (s, h, b) = call(&r, Method::GET, "/view/", true, &[], Value::Null).await?;
    assert_eq!((s, &b[..]), (StatusCode::OK, &b"<!doctype html>"[..]));
    assert!(h[header::CONTENT_SECURITY_POLICY].to_str()?.contains("default-src 'self'"));
    let (s, h, _) = call(&r, Method::GET, "/view/viewer.js", true, &[], Value::Null).await?;
    assert_eq!((s, h[header::CONTENT_TYPE].to_str()?), (StatusCode::OK, "text/javascript"));
    let tag = h[header::ETAG].to_str()?.to_owned();
    let (s, _, b) = call(&r, Method::GET, "/view/viewer.js", true, &[("if-none-match", &tag)], Value::Null).await?;
    assert_eq!((s, b.len()), (StatusCode::NOT_MODIFIED, 0));
    for path in ["/view/notes.txt", "/view/missing.js", "/view/..%2Fspectators.toml", "/view/../spectators.toml", "/view/.hidden.js"] {
        assert_eq!(call(&r, Method::GET, path, true, &[], Value::Null).await?.0, StatusCode::NOT_FOUND, "{path}");
    }

    // an archived chunk: the packet the server sent, then what changed in it since
    let base = format!("/api/w/{}/{DIR}/chunk", f.world);
    let (s, h, b) = call(&r, Method::GET, &format!("{base}/2/0"), true, &[], Value::Null).await?;
    assert_eq!((s, h[header::CONTENT_ENCODING].to_str()?, h["x-live"].to_str()?), (StatusCode::OK, "gzip", "0"));
    let packets = unpacked(&b)?;
    assert_eq!(packets.len(), 2);
    assert_eq!((packets[0][0], &packets[0][1..9]), (play::LEVEL_CHUNK_WITH_LIGHT as u8, &[0, 0, 0, 2, 0, 0, 0, 0][..]));
    assert_eq!(packets[1], changed.raw);
    assert_eq!(call(&r, Method::GET, &format!("{base}/9/9"), true, &[], Value::Null).await?.0, StatusCode::NOT_FOUND, "never seen");
    let elsewhere = format!("/api/w/elsewhere/{DIR}/chunk/2/0");
    assert_eq!(call(&r, Method::GET, &elsewhere, true, &[], Value::Null).await?.0, StatusCode::NOT_FOUND);
    assert!(!f.cfg.data_dir.join("world/elsewhere").exists(), "asking for a world must not make one");

    // a feed's subject comes online: where it is, then what it loads and changes
    {
        let mut w = hub.feeds[0].world.state();
        w.terrain.set_world(f.world.to_string());
        w.dimension = NAME.into();
        w.dim_info = vanilla_dimension(NAME);
        w.subject = Some(crate::world::Subject { username: "fixture".into(), uuid: 1, entity_id: 0 });
        w.pose = Some(crate::world::Pose { x: 88.5, y: 70.0, z: 81.5, yaw: 90.0, pitch: 10.0, on_ground: true });
        w.ready = true;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(http::serve(listener, m.clone(), hub.clone()));
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_all(b"GET /api/view/fixture HTTP/1.1\r\nHost: localhost\r\n\r\n").await?;
    let mut lines = BufReader::new(stream).lines();
    let place = event(&mut lines, "place").await?;
    assert_eq!((&place["world"], &place["dimension"], &place["name"]), (&json!(&*f.world), &json!(DIR), &json!("fixture")));
    assert_eq!(place["limits"], json!({"min_y":-64,"height":384}));
    assert_eq!(event(&mut lines, "pose").await?, json!([88.5, 70.0, 81.5, 90.0, 10.0, true]));

    let mut loaded = bench::sample(3, 0);
    loaded[1..5].copy_from_slice(&5i32.to_be_bytes());
    loaded[5..9].copy_from_slice(&5i32.to_be_bytes());
    hub.feeds[0].on_play(loaded.clone().into());
    assert_eq!(event(&mut lines, "chunk").await?, json!({"x":5,"z":5}));
    hub.feeds[0].on_play(block(81, -3, 95, 77).raw.clone());
    assert_eq!(event(&mut lines, "blocks").await?, json!([[81, -3, 95, 77]]));
    // the chunk a subject has loaded is served as it is now, without the archive
    let (s, h, b) = call(&r, Method::GET, &format!("{base}/5/5"), true, &[], Value::Null).await?;
    assert_eq!((s, h["x-live"].to_str()?), (StatusCode::OK, "1"));
    let packets = unpacked(&b)?;
    assert_eq!((packets.len(), &packets[0][..], &packets[1][..]), (2, &loaded[..], &block(81, -3, 95, 77).raw[..]));

    // another subject in the same world works on the same land, so what it loads and changes is
    // told too; what one in another dimension does is not
    {
        let mut w = hub.feeds[1].world.state();
        w.terrain.set_world(f.world.to_string());
        w.dimension = "minecraft:the_nether".into();
        w.subject = Some(crate::world::Subject { username: "other".into(), uuid: 2, entity_id: 0 });
        w.ready = true;
    }
    let at = |x: i32, z: i32| {
        let mut chunk = bench::sample(3, 0);
        chunk[1..5].copy_from_slice(&x.to_be_bytes());
        chunk[5..9].copy_from_slice(&z.to_be_bytes());
        Bytes::from(chunk)
    };
    hub.feeds[1].on_play(at(7, 7));
    tokio::time::sleep(Duration::from_millis(200)).await; // where it is counts when the viewer is told, a moment later
    hub.feeds[1].world.state().dimension = NAME.into();
    hub.feeds[1].on_play(at(6, 5));
    assert_eq!(event(&mut lines, "chunk").await?, json!({"x":6,"z":5}), "the one in the nether was passed over");
    hub.feeds[1].on_play(block(97, 3, 81, 5).raw.clone());
    assert_eq!(event(&mut lines, "blocks").await?, json!([[97, 3, 81, 5]]));

    assert_eq!(call(&r, Method::GET, "/api/view/nobody", true, &[], Value::Null).await?.0, StatusCode::NOT_FOUND);
    // and when the subject leaves, the viewer is told
    hub.feeds[0].world.state().reset();
    event(&mut lines, "offline").await?;
    server.abort();
    m.finish()?;
    Ok(())
}
