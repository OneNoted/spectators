use super::{
    dir, live,
    queries::{self as q, bad, missing, Problem, Window},
    seed, send, view, Event, Map,
};
use crate::{
    hub::{Feed, Hub},
    protocol::ids::PROTOCOL,
    terrain::{decode_patches, now},
};
use anyhow::Result;
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, Path, Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    middleware::{self, Next},
    response::{
        sse::{Event as SseEvent, KeepAlive},
        IntoResponse, Response, Sse,
    },
    routing::{get, put},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(Clone)]
struct App {
    map: Arc<Map>,
    hub: Arc<Hub>,
    subject: watch::Receiver<Vec<Option<Value>>>,
    scene: watch::Receiver<Arc<live::Scene>>,
}
struct Error(anyhow::Error);
impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, msg) = if let Some(p) = self.0.downcast_ref::<Problem>() {
            (p.0, p.1.clone())
        } else {
            tracing::warn!("map request failed: {:#}", self.0);
            (StatusCode::INTERNAL_SERVER_ERROR, "map request failed".into())
        };
        (status, Json(json!({"error":msg}))).into_response()
    }
}
type Reply<T> = std::result::Result<T, Error>;
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Reply<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error(e.into()))?.map_err(Error)
}
async fn read(map: Arc<Map>, f: impl FnOnce(&Map, &Connection) -> Result<Value> + Send + 'static) -> Reply<Json<Value>> {
    blocking(move || {
        let mut reader = map.reader.lock().unwrap();
        let tx = reader.transaction()?;
        let v = f(&map, &tx)?;
        tx.commit()?;
        Ok(Json(v))
    })
    .await
}
fn host_part(value: &str) -> Option<&str> {
    let (host, suffix) = if let Some(value) = value.strip_prefix('[') {
        let (host, suffix) = value.split_once(']')?;
        host.parse::<Ipv6Addr>().ok()?;
        (host, suffix)
    } else {
        let at = value.find(':').unwrap_or(value.len());
        let (host, suffix) = value.split_at(at);
        if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')) {
            return None;
        }
        (host, suffix)
    };
    if !suffix.is_empty() {
        let port = suffix.strip_prefix(':')?;
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        port.parse::<u16>().ok()?;
    }
    Some(host)
}
fn host(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::HOST).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    host_part(value)
}
fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}
async fn check_host(State(map): State<Arc<Map>>, req: axum::extract::Request, next: Next) -> Response {
    let valid = host(req.headers()).is_some_and(|host| {
        loopback(host)
            || host_part(&map.cfg.listen)
                .is_some_and(|name| name.eq_ignore_ascii_case(host) && !name.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified()))
            || map.cfg.allowed_hosts.iter().any(|name| {
                name.eq_ignore_ascii_case(host)
                    || name.strip_prefix('[').and_then(|n| n.strip_suffix(']')).is_some_and(|n| n.eq_ignore_ascii_case(host))
            })
    });
    if valid {
        next.run(req).await
    } else {
        (StatusCode::MISDIRECTED_REQUEST, Json(json!({"error":"unrecognised Host; configure [map] allowed_hosts"}))).into_response()
    }
}
fn allowed(map: &Map, headers: &HeaderMap, peer: SocketAddr) -> bool {
    if !same_origin(headers) {
        return false;
    }
    let Some(token) = &map.cfg.edit_token else { return peer.ip().is_loopback() && host(headers).is_some_and(loopback) };
    headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .is_some_and(|s| bool::from(token.as_bytes().ct_eq(s.as_bytes())))
}
fn same_origin(h: &HeaderMap) -> bool {
    h.get(header::ORIGIN).is_none_or(|origin| {
        let Some(uri) = origin.to_str().ok().and_then(|s| s.parse::<Uri>().ok()) else { return false };
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri.authority().zip(h.get(header::HOST)).is_some_and(|(a, b)| b.to_str().is_ok_and(|v| v.eq_ignore_ascii_case(a.as_str())))
    })
}
fn authorize(app: &App, h: &HeaderMap, peer: SocketAddr) -> Reply<()> {
    if allowed(&app.map, h, peer) {
        Ok(())
    } else {
        Err(Error(Problem(StatusCode::FORBIDDEN, "marker editing denied".into()).into()))
    }
}
async fn info(State(a): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap) -> Reply<Json<Value>> {
    let current = a
        .hub
        .feeds
        .iter()
        .filter_map(|feed| {
            let w = feed.world.state();
            w.terrain.world().filter(|_| w.ready).cloned()
        })
        .collect::<Vec<_>>();
    let can_edit = allowed(&a.map, &h, peer);
    read(a.map, move |map, db| q::info(map, db, &current, can_edit)).await
}
async fn biomes(State(a): State<App>, Path(w): Path<String>) -> Reply<Json<Value>> {
    read(a.map, move |_, db| q::biomes(db, &w)).await
}
/// What the subjects found in the containers they opened, in every dimension of a world.
async fn containers(State(a): State<App>, Path(w): Path<String>) -> Json<Value> {
    Json(Value::Array(a.hub.containers.of(&w).iter().map(|c| c.json()).collect()))
}
/// What each subject in a world is carrying right now.
/// Where animals were last seen in a world, the most recent first.
async fn herds(State(a): State<App>, Path(w): Path<String>) -> Json<Value> {
    Json(json!(a.map.herds.lock().unwrap().of(&w)))
}
async fn carried(State(a): State<App>, Path(w): Path<String>) -> Json<Value> {
    Json(carrying(&a.hub).into_iter().filter(|c| c["world"] == *w).collect())
}
fn carrying(hub: &Hub) -> Vec<Value> {
    let one = |feed: &Arc<Feed>| {
        let name = feed.label(); // takes the world lock itself
        let w = feed.world.state();
        let items = crate::containers::contents(w.inventory.as_deref().filter(|_| w.ready)?);
        Some(json!({"name":name,"world":&**w.terrain.world()?,"items":items}))
    };
    hub.feeds.iter().filter_map(one).collect()
}
#[derive(Default, Deserialize)]
struct Filters {
    near: Option<String>,
    bbox: Option<String>,
    limit: Option<usize>,
    set: Option<String>,
    kinds: Option<String>,
}
fn coords<const N: usize>(s: Option<&str>) -> Result<[i32; N]> {
    let nums =
        s.unwrap_or("").split(',').map(|s| s.parse::<i32>().ok().filter(|n| n.unsigned_abs() <= 30_000_000)).collect::<Option<Vec<_>>>();
    nums.and_then(|v| v.try_into().ok()).ok_or_else(|| bad("invalid or missing coordinates"))
}
async fn query(State(a): State<App>, Path((w, d, op)): Path<(String, String, String)>, Query(f): Query<Filters>) -> Reply<Json<Value>> {
    let limit = f.limit.unwrap_or(if op == "explore" { 30 } else { 2000 });
    if op == "structures" {
        return blocking(move || {
            let (reader, cache) = &mut *a.map.clusters.lock().unwrap();
            let tx = reader.transaction()?;
            let id = q::dimension(&tx, &w, &d)?;
            let list = q::structures(&tx, cache, id, coords(f.near.as_deref())?, limit)?;
            tx.commit()?;
            Ok(Json(list))
        })
        .await;
    }
    read(a.map, move |map, db| {
        let id = q::dimension(db, &w, &d)?;
        match op.as_str() {
            "tiles" => q::tile_index(db, id),
            "pois" => q::pois(db, id, coords(f.bbox.as_deref())?, f.kinds.as_deref(), limit),
            "grid" | "explore" => {
                let window = if op == "grid" {
                    Window::Grid(coords(f.bbox.as_deref())?)
                } else {
                    Window::Explore(coords(f.near.as_deref())?, limit)
                };
                q::grid(db, id, f.set.as_deref().unwrap_or(""), seed(&map.cfg, &w), window)
            }
            _ => Err(missing()),
        }
    })
    .await
}
async fn tile(State(a): State<App>, Path((w, d, l, x, z)): Path<(String, String, i32, i32, i32)>) -> Reply<Response> {
    let bytes = blocking(move || {
        q::dimension(&a.map.reader.lock().unwrap(), &w, &d)?;
        q::tile(&a.map.root, &w, &d, l, x, z)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_ENCODING, "gzip"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

/// A chunk as the game sent it, for a viewer that draws the world itself (`view::pack`): as a
/// subject has it loaded right now, or else as the archive keeps it.
async fn chunk(State(a): State<App>, Path((w, d, x, z)): Path<(String, String, i32, i32)>) -> Reply<Response> {
    let loaded = a.hub.feeds.iter().find_map(|feed| {
        let mut s = feed.world.state();
        if !s.ready || dir(&s.dimension) != d || s.terrain.world().is_none_or(|id| **id != *w) {
            return None;
        }
        let dimension = s.dimension.clone();
        s.terrain.get(&dimension, x, z)
    });
    let live = if loaded.is_some() { "1" } else { "0" };
    let body = blocking(move || {
        let (frame, patches) = match loaded {
            Some(chunk) => chunk,
            None => {
                // only a dimension the map knows: asking must not make the archive a new one
                q::dimension(&a.map.reader.lock().unwrap(), &w, &d)?;
                let stored = a.map.archive.dimension(&w, &d)?.get(x, z)?.filter(|c| c.format == PROTOCOL as u16).ok_or_else(missing)?;
                (stored.base, decode_patches(&stored.patches))
            }
        };
        view::pack(&frame, &patches)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_ENCODING, "gzip"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::HeaderName::from_static("x-live"), live),
        ],
        body,
    )
        .into_response())
}
/// Where a feed's subject is, for a viewer: the place (which world, and how tall it is) and the pose.
fn seen_from(feed: &Feed) -> Option<(Value, Value)> {
    let w = feed.world.state();
    let (p, subject) = (w.pose.filter(|_| w.ready)?, w.subject.as_ref()?);
    let height = w.dim_info.map(|d| json!({"min_y":d.min_y,"height":d.height}));
    let place = json!({"world":&**w.terrain.world()?,"dimension":dir(&w.dimension),"limits":height,"name":feed.name.as_ref().unwrap_or(&subject.username),"uuid":live::dashed(subject.uuid)});
    Some((place, json!([p.x, p.y, p.z, p.yaw, p.pitch, p.on_ground])))
}
/// What one feed's world has to tell a viewer, passed on until the viewer has gone: each event
/// as `view::told` puts it, or `None` once the listener fell too far behind to be told one by one.
fn overhear(feed: &Arc<Feed>, tx: mpsc::Sender<(usize, Option<(&'static str, Value)>)>) {
    let (id, mut events) = (feed.id, feed.world.events.subscribe());
    tokio::spawn(async move {
        loop {
            let heard = tokio::select! {
                () = tx.closed() => break,
                event = events.recv() => match event {
                    Ok(event) => match view::told(&event) {
                        Some(told) => Some(told),
                        None => continue,
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => None,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };
            if tx.send((id, heard)).await.is_err() {
                break;
            }
        }
    });
}
/// One feed as a viewer follows it: where its subject is (`place`, then `pose` up to twenty times
/// a second), and what changes around it (`view::told`). `offline` while there is no subject.
/// Subjects in the same world change the same land, so the chunks and blocks of the others are
/// told too.
async fn follow(State(a): State<App>, Path(name): Path<String>) -> Reply<impl IntoResponse> {
    let feed = a.hub.feeds.iter().find(|feed| feed.label() == name).cloned().ok_or_else(missing)?;
    let stream = async_stream::stream! {
        let (tx, mut heard) = mpsc::channel(1024);
        a.hub.feeds.iter().for_each(|feed| overhear(feed, tx.clone()));
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (mut place, mut pose, mut online) = (Value::Null, Value::Null, true);
        let say = |name: &'static str, data: &Value| Ok::<_, Infallible>(SseEvent::default().event(name).data(data.to_string()));
        loop {
            tokio::select! {
                _ = tick.tick() => match seen_from(&feed) {
                    Some((here, now)) => {
                        online = true;
                        if here != place {
                            place = here;
                            yield say("place", &place);
                        }
                        if now != pose {
                            pose = now;
                            yield say("pose", &pose);
                        }
                    }
                    None if online => {
                        (online, place, pose) = (false, Value::Null, Value::Null);
                        yield say("offline", &json!({}));
                    }
                    None => {}
                },
                Some((from, told)) = heard.recv() => {
                    let own = from == feed.id;
                    match told {
                        Some((name, data)) => {
                            let shared = || {
                                let here = feed.world.state().whereabouts();
                                matches!(name, "chunk" | "blocks" | "light") && here.is_some() && here == a.hub.feeds[from].world.state().whereabouts()
                            };
                            if own || shared() {
                                yield say(name, &data);
                            }
                        }
                        // too far behind to catch up change by change: the viewer loads its chunks again
                        None => yield say("moved", &json!({})),
                    }
                }
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20))))
}
/// A file of the site's 3D viewer (`[map] viewer`), the page itself at `view/`.
async fn viewer(State(a): State<App>, uri: Uri, h: HeaderMap) -> Reply<Response> {
    let file = uri.path().strip_prefix("/view/").ok_or_else(missing)?;
    let file = if file.is_empty() { "index.html" } else { file };
    let (folder, mime) = a.map.cfg.viewer.as_ref().filter(|_| view::inside(file)).zip(view::mime(file)).ok_or_else(missing)?;
    let path = folder.join(file);
    let meta = tokio::fs::metadata(&path).await.ok().filter(std::fs::Metadata::is_file).ok_or_else(missing)?;
    let written = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    let tag = format!("\"{:x}-{written:x}\"", meta.len());
    let fresh = h
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|s| s.trim().trim_start_matches("W/") == tag));
    let mut r =
        if fresh { StatusCode::NOT_MODIFIED.into_response() } else { tokio::fs::read(&path).await.map_err(|_| missing())?.into_response() };
    r.headers_mut().insert(header::CONTENT_TYPE, mime.parse().unwrap());
    r.headers_mut().insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    if let Ok(tag) = tag.parse() {
        r.headers_mut().insert(header::ETAG, tag);
    }
    if file == "index.html" {
        // a renderer compiles WebAssembly, and often its packet readers, at run time, and starts
        // workers, some of them from blobs; nothing comes from another site but pictures
        // (skins, heads), from wherever `[map] heads` points
        let heads = a.map.cfg.heads.as_deref().and_then(origin).unwrap_or_default();
        let policy = format!(
            "default-src 'self'; script-src 'self' 'unsafe-eval' blob:; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; \
             connect-src 'self' data: blob: {heads}; img-src 'self' data: blob: {heads}"
        );
        if let Ok(policy) = policy.trim_end().parse() {
            r.headers_mut().insert(header::CONTENT_SECURITY_POLICY, policy);
        }
    }
    Ok(r)
}

#[derive(Deserialize, Serialize)]
struct Draft {
    x: i32,
    y: Option<i32>,
    z: i32,
    label: String,
    color: String,
    note: String,
}
impl Draft {
    fn validate(&self) -> Result<()> {
        if !(1..=60).contains(&self.label.chars().count()) {
            return Err(bad("label must be 1 to 60 characters"));
        }
        if self.note.chars().count() > 400 {
            return Err(bad("note exceeds 400 characters"));
        }
        if self.color.len() != 7 || !self.color.starts_with('#') || !self.color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit) {
            return Err(bad("color must be #rrggbb"));
        }
        if [self.x, self.y.unwrap_or(0), self.z].iter().any(|v| v.unsigned_abs() > 30_000_000) {
            return Err(bad("marker outside world bounds"));
        }
        Ok(())
    }
}
fn marker(r: &Row) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":r.get::<_,i64>(0)?,"x":r.get::<_,i32>(1)?,"y":r.get::<_,Option<i32>>(2)?,"z":r.get::<_,i32>(3)?,"label":r.get::<_,String>(4)?,"color":r.get::<_,String>(5)?,"note":r.get::<_,String>(6)?}),
    )
}
async fn markers(State(a): State<App>, Path((w, d)): Path<(String, String)>) -> Reply<Json<Value>> {
    read(a.map, move |_, db| {
        q::dimension(db, &w, &d)?;
        Ok(Value::Array(q::rows(
            db,
            "SELECT id,x,y,z,label,color,note FROM marker WHERE world=? AND dimension=? ORDER BY id",
            params![w, d],
            marker,
        )?))
    })
    .await
}
enum Change {
    Add(String, String, Draft),
    Update(i64, Draft),
    Delete(i64),
}
pub struct Edit {
    change: Change,
    reply: oneshot::Sender<Result<Value>>,
}
impl Edit {
    pub fn apply(self, db: &mut Connection, events: &broadcast::Sender<Event>) -> Result<()> {
        let result = (|| -> Result<_> {
            let (w, d, id) = match self.change {
                Change::Add(w, d, m) => {
                    q::dimension(db, &w, &d)?;
                    db.execute(
                        "INSERT INTO marker(world,dimension,x,y,z,label,color,note,created) VALUES(?,?,?,?,?,?,?,?,?)",
                        params![w, d, m.x, m.y, m.z, m.label, m.color, m.note, now()],
                    )?;
                    (w, d, Some(db.last_insert_rowid()))
                }
                Change::Update(id, _) | Change::Delete(id) => {
                    let (w, d) = db
                        .query_row("SELECT world,dimension FROM marker WHERE id=?", [id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })
                        .optional()?
                        .ok_or_else(missing)?;
                    if let Change::Update(_, m) = self.change {
                        db.execute(
                            "UPDATE marker SET x=?,y=?,z=?,label=?,color=?,note=? WHERE id=?",
                            params![m.x, m.y, m.z, m.label, m.color, m.note, id],
                        )?;
                        (w, d, Some(id))
                    } else {
                        db.execute("DELETE FROM marker WHERE id=?", [id])?;
                        (w, d, None)
                    }
                }
            };
            let value = if let Some(id) = id {
                db.query_row("SELECT id,x,y,z,label,color,note FROM marker WHERE id=?", [id], marker)?
            } else {
                Value::Null
            };
            Ok((w, d, value))
        })();
        let answer = match result {
            Ok((world, dimension, value)) => {
                db.execute_batch("COMMIT; BEGIN")?;
                send(events, "markers", json!({"world":world,"dimension":dimension}));
                Ok(value)
            }
            Err(e) => {
                db.execute_batch("ROLLBACK; BEGIN")?;
                Err(e)
            }
        };
        let _ = self.reply.send(answer);
        Ok(())
    }
}
async fn edit(a: App, change: Change) -> Reply<Json<Value>> {
    let (reply, rx) = oneshot::channel();
    a.map.edits.send(Edit { change, reply }).map_err(|_| Error(anyhow::anyhow!("map index offline")))?;
    Ok(Json(rx.await.map_err(|e| Error(e.into()))??))
}
fn require_json(h: &HeaderMap) -> Reply<()> {
    if !h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(Error(Problem(StatusCode::UNSUPPORTED_MEDIA_TYPE, "expected application/json".into()).into()));
    }
    Ok(())
}
fn draft(h: &HeaderMap, body: std::result::Result<Json<Draft>, JsonRejection>) -> Reply<Draft> {
    require_json(h)?;
    let Json(m) = body.map_err(|e| Error(Problem(e.status(), e.body_text()).into()))?;
    m.validate()?;
    Ok(m)
}
async fn add(
    State(a): State<App>,
    Path((w, d)): Path<(String, String)>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    body: std::result::Result<Json<Draft>, JsonRejection>,
) -> Reply<Json<Value>> {
    authorize(&a, &h, peer)?;
    edit(a, Change::Add(w, d, draft(&h, body)?)).await
}
async fn update(
    State(a): State<App>,
    Path(id): Path<i64>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    body: std::result::Result<Json<Draft>, JsonRejection>,
) -> Reply<Json<Value>> {
    authorize(&a, &h, peer)?;
    edit(a, Change::Update(id, draft(&h, body)?)).await
}
async fn delete(
    State(a): State<App>,
    Path(id): Path<i64>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    body: bytes::Bytes,
) -> Reply<StatusCode> {
    authorize(&a, &h, peer)?;
    if !body.is_empty() {
        require_json(&h)?;
        serde_json::from_slice::<Value>(&body).map_err(|_| Error(bad("invalid JSON body")))?;
    }
    let _ = edit(a, Change::Delete(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn subject(feed: &Feed) -> Option<Value> {
    let w = feed.world.state();
    if !w.ready {
        return None;
    }
    let p = w.pose?;
    Some(
        json!({"world":&**w.terrain.world()?,"dimension":dir(&w.dimension),"name":feed.name.as_ref().unwrap_or(&w.subject.as_ref()?.username),"uuid":live::dashed(w.subject.as_ref()?.uuid),"x":p.x,"y":p.y,"z":p.z,"yaw":p.yaw,"live":true}),
    )
}
async fn events(State(a): State<App>) -> impl IntoResponse {
    let mut updates = a.map.events.subscribe();
    let mut pose = a.subject;
    let mut scene = a.scene;
    Sse::new(async_stream::stream! {
        let mut previous = Vec::new();
        let mut told = live::Told::default();
        let mut fresh = true; // a new viewer hears the whole scene
        // A word every two seconds whatever else is said: a page that hears nothing for a few
        // seconds knows the connection is dead, however alive it looks, and opens another.
        let mut beat = tokio::time::interval(Duration::from_secs(2));
        loop {
            let values = pose.borrow_and_update().clone();
            if values != previous && values.iter().any(Option::is_some) {
                // Older map clients follow the first feed.
                if values.first() != previous.first() {
                    if let Some(Some(s)) = values.first() {
                        yield Ok::<_,Infallible>(SseEvent::default().event("subject").data(s.to_string()));
                    }
                }
                yield Ok(SseEvent::default().event("subjects").data(json!(values.iter().flatten().collect::<Vec<_>>()).to_string()));
                previous = values;
            }
            if std::mem::take(&mut fresh) {
                let now = scene.borrow_and_update().clone();
                if let Some(delta) = told.delta(&now) {
                    yield Ok(SseEvent::default().event("entities").data(delta.to_string()));
                }
            }
            tokio::select!{
            _=beat.tick()=>yield Ok(SseEvent::default().event("beat").data(json!({"t":crate::terrain::unix_millis()}).to_string())),
            changed=pose.changed()=>{ if changed.is_err(){break} }
            changed=scene.changed()=>{ if changed.is_err(){break} fresh = true; }
            result=updates.recv()=>match result{
                Ok((name,data))=>yield Ok(SseEvent::default().event(name).data(&*data)),
                Err(broadcast::error::RecvError::Lagged(_))=>yield Ok(SseEvent::default().event("resync").data("{}")),
                Err(broadcast::error::RecvError::Closed)=>break,
            },
        }}
    })
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}
/// The most a status file may hold: it is sent to every viewer each time it changes.
const STATUS_LIMIT: u64 = 4 << 20;
/// The most an activity file may hold: it is sent to every viewer about once a second.
const ACTIVITY_LIMIT: usize = 256 << 10;
const ACTIVITY_STALE: Duration = Duration::from_secs(5);
/// What the site's status file (`[map] status`) says, and when it was written. `None` while
/// there is no file, or while it isn't a JSON object of a sensible size: a writer may be halfway.
async fn read_status(path: &std::path::Path) -> Option<(std::time::SystemTime, Value)> {
    let meta = tokio::fs::metadata(path).await.ok().filter(|m| m.is_file() && m.len() <= STATUS_LIMIT)?;
    let value: Value = serde_json::from_slice(&tokio::fs::read(path).await.ok()?).ok()?;
    value.is_object().then_some((meta.modified().ok()?, value))
}
/// The status as viewers are told it: without the rows of its target surface, which are large and
/// seldom change. In their place is a `version` that changes when they do, and the rows are
/// fetched on their own (`/api/status/surface`).
fn lean(mut status: Value) -> Value {
    if let Some(surface) = status.get_mut("surface").and_then(Value::as_object_mut).filter(|s| s.contains_key("rows")) {
        // everything that is one value per column, and the colours they refer to
        let heavy: Vec<_> = ["rows", "tops", "cover", "colours"].into_iter().filter_map(|k| surface.remove(k)).collect();
        let version = json!(heavy).to_string().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        surface.insert("version".into(), json!(format!("{version:016x}")));
    }
    status
}
async fn status(State(a): State<App>) -> Reply<Json<Value>> {
    let path = a.map.cfg.status.as_ref().ok_or_else(missing)?;
    Ok(Json(lean(read_status(path).await.ok_or_else(missing)?.1)))
}
/// What the subjects are doing right now (`[map] activity`), as the site last wrote it.
async fn activity(State(a): State<App>) -> Reply<Json<Value>> {
    let path = a.map.cfg.activity.as_ref().ok_or_else(missing)?;
    // a file nobody has rewritten for a few seconds says what they were doing, not what they are
    let fresh = |written: &std::time::SystemTime| written.elapsed().is_ok_and(|age| age < ACTIVITY_STALE);
    Ok(Json(read_status(path).await.filter(|(written, v)| fresh(written) && v.to_string().len() <= ACTIVITY_LIMIT).ok_or_else(missing)?.1))
}
async fn status_surface(State(a): State<App>) -> Reply<Json<Value>> {
    let path = a.map.cfg.status.as_ref().ok_or_else(missing)?;
    let mut status = read_status(path).await.ok_or_else(missing)?.1;
    Ok(Json(status.get_mut("surface").filter(|s| s["rows"].is_array()).map(Value::take).ok_or_else(missing)?))
}

/// A file of the site's own theme (`[map] theme`): its stylesheet, and the fonts and images beside
/// it. Without a theme the stylesheet is empty, so the page can always ask for it.
async fn theme(State(a): State<App>, Path(file): Path<String>) -> Reply<Response> {
    theme_file(&a, None, file).await
}
/// A file one folder down in the theme (`theme/items/stick.png`): pictures a theme brings along.
async fn theme_in(State(a): State<App>, Path((folder, file)): Path<(String, String)>) -> Reply<Response> {
    theme_file(&a, Some(folder), file).await
}
async fn theme_file(a: &App, folder: Option<String>, file: String) -> Reply<Response> {
    let mime = match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("css") => "text/css",
        Some("woff2") => "font/woff2",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => return Err(missing().into()),
    };
    // one plain file name: nothing that could lead out of the folder
    let plain = |name: &str| !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    let plain = plain(&file) && folder.as_deref().is_none_or(|f| plain(f) && !f.contains('.'));
    let body = match a.map.cfg.theme.as_ref().filter(|_| plain) {
        Some(dir) => tokio::fs::read(folder.iter().fold(dir.clone(), |d, f| d.join(f)).join(&file)).await.map_err(|_| missing())?,
        None if file == "theme.css" && folder.is_none() => Vec::new(),
        None => return Err(missing().into()),
    };
    let mut r = body.into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, mime.parse().unwrap());
    // the stylesheet and its fonts are asked for again each time; a folder of pictures (hundreds of them) is kept for a day
    r.headers_mut().insert(header::CACHE_CONTROL, if folder.is_some() { "max-age=86400" } else { "no-cache" }.parse().unwrap());
    Ok(r)
}

/// The scheme and host of an `https://` or `http://` address, as a content security policy names it.
fn origin(url: &str) -> Option<&str> {
    let after = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = after.split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    host.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        .then(|| &url[..url.len() - after.len() + host.len()])
}

type Asset = (&'static str, &'static str, &'static str, &'static [u8]);
const ASSETS: &[Asset] = include!(concat!(env!("OUT_DIR"), "/map_assets.rs"));
async fn asset(State(a): State<App>, uri: Uri, h: HeaderMap) -> Reply<Response> {
    let name = uri.path().trim_start_matches('/');
    let name = if name.is_empty() { "index.html" } else { name };
    let &(_, mime, tag, data) = ASSETS.iter().find(|f| f.0 == name).ok_or_else(missing)?;
    let mut r = if h
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|s| matches!(s.trim(), "*") || s.trim().trim_start_matches("W/") == tag))
    {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        data.into_response()
    };
    r.headers_mut().insert(header::CONTENT_TYPE, mime.parse().unwrap());
    r.headers_mut().insert(header::ETAG, tag.parse().unwrap());
    r.headers_mut().insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    if name == "index.html" {
        // heads are pictures from wherever `[map] heads` points
        let heads = a.map.cfg.heads.as_deref().and_then(origin).unwrap_or_default();
        let policy = format!("default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: {heads}");
        if let Ok(policy) = policy.trim_end().parse() {
            r.headers_mut().insert(header::CONTENT_SECURITY_POLICY, policy);
        }
    }
    Ok(r)
}
async fn errors(req: axum::extract::Request, next: Next) -> Response {
    let r = next.run(req).await;
    if (r.status().is_client_error() || r.status().is_server_error())
        && r.headers().get(header::CONTENT_TYPE).is_none_or(|v| v != "application/json")
    {
        let status = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 8192).await.unwrap_or_default();
        let msg =
            if bytes.is_empty() { status.canonical_reason().unwrap_or("request failed").into() } else { String::from_utf8_lossy(&bytes) };
        return (status, Json(json!({"error":msg}))).into_response();
    }
    r
}
pub(super) fn router(
    map: Arc<Map>,
    hub: Arc<Hub>,
    subject: watch::Receiver<Vec<Option<Value>>>,
    scene: watch::Receiver<Arc<live::Scene>>,
) -> Router {
    Router::new()
        .route("/", get(asset))
        .route("/map.js", get(asset))
        .route("/map.css", get(asset))
        .route("/theme/{file}", get(theme))
        .route("/theme/{folder}/{file}", get(theme_in))
        .route("/view/", get(viewer))
        .route("/view/{*file}", get(viewer))
        .route("/api/view/{feed}", get(follow))
        .route("/api/w/{world}/{dim}/chunk/{x}/{z}", get(chunk))
        .route("/api/info", get(info))
        .route("/api/events", get(events))
        .route("/api/status", get(status))
        .route("/api/activity", get(activity))
        .route("/api/status/surface", get(status_surface))
        .route("/api/blocks", get(|State(a): State<App>| async move { Json(a.map.blocks.clone()) }))
        .route(
            "/api/palette",
            get(|State(a): State<App>| async move { ([(header::CONTENT_TYPE, "application/octet-stream")], a.map.palette.clone()) }),
        )
        .route("/api/w/{world}/biomes", get(biomes))
        .route("/api/w/{world}/containers", get(containers))
        .route("/api/w/{world}/carried", get(carried))
        .route("/api/w/{world}/herds", get(herds))
        .route("/api/w/{world}/{dim}/markers", get(markers).post(add))
        .route("/api/markers/{id}", put(update).delete(delete))
        .route("/api/w/{world}/{dim}/tile/{level}/{x}/{z}", get(tile))
        .route("/api/w/{world}/{dim}/{op}", get(query))
        .layer(middleware::from_fn(errors))
        .layer(middleware::from_fn_with_state(map.clone(), check_host))
        .with_state(App { map, hub, subject, scene })
}
pub async fn serve(listener: tokio::net::TcpListener, map: Arc<Map>, hub: Arc<Hub>) -> Result<()> {
    let (tx, rx) = watch::channel(Vec::new());
    let (scene, scenes) = watch::channel(Arc::new(live::Scene::new()));
    let app = router(map.clone(), hub.clone(), rx, scenes);
    let poll = async move {
        // ten times a second: where the subjects are is told as often
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut health = map.archive_health();
        let mut tracker = live::Tracker::default();
        let mut ticks = 0u64;
        let (mut filed, mut pockets) = (hub.containers.version(), Vec::new());
        let mut reported = None;
        let mut acted = None;
        loop {
            interval.tick().await;
            // Once a second, whether or not a map is open: who was last seen where is only known
            // if someone was keeping track when they left.
            ticks += 1;
            if ticks.is_multiple_of(10) {
                let next = tracker.scene(&hub, now());
                // where the animals are, for later; written down once a minute
                let watchers: Vec<_> = hub
                    .feeds
                    .iter()
                    .filter_map(|feed| {
                        let w = feed.world.state();
                        let pose = w.pose.filter(|_| w.ready)?;
                        Some((w.terrain.world()?.clone(), Arc::<str>::from(dir(&w.dimension)), pose.x, pose.z))
                    })
                    .collect();
                let mut herds = map.herds.lock().unwrap();
                herds.note(&next, &watchers, now());
                if ticks.is_multiple_of(600) {
                    herds.save();
                }
                drop(herds);
                scene.send_if_modified(|current| {
                    let changed = **current != next;
                    if changed {
                        *current = Arc::new(next);
                    }
                    changed
                });
            }
            if ticks.is_multiple_of(10) && hub.containers.version() != filed {
                filed = hub.containers.version();
                send(&map.events, "containers", json!({}));
            }
            // what the subjects carry changes with every block they mine: every other second will do
            if ticks.is_multiple_of(20) && map.events.receiver_count() > 0 {
                let now = carrying(&hub);
                if now != pockets {
                    send(&map.events, "carried", Value::Array(now.clone()));
                    pockets = now;
                }
            }
            // the site's status file, when it was rewritten (new maps read /api/status)
            if let Some(path) = map.cfg.status.as_ref().filter(|_| ticks.is_multiple_of(10) && map.events.receiver_count() > 0) {
                if let Some((written, value)) = read_status(path).await.filter(|(written, _)| reported != Some(*written)) {
                    reported = Some(written);
                    send(&map.events, "status", lean(value));
                }
            }
            // looked at every tick: a route is only true for a moment. Read only when it was rewritten.
            let rewritten = match map.cfg.activity.as_ref().filter(|_| map.events.receiver_count() > 0) {
                Some(path) => tokio::fs::metadata(path)
                    .await
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .filter(|written| acted != Some(*written))
                    .map(|_| path),
                None => None,
            };
            if let Some(path) = rewritten {
                if let Some((written, value)) = read_status(path).await {
                    acted = Some(written);
                    let text = value.to_string();
                    if text.len() <= ACTIVITY_LIMIT {
                        let _ = map.events.send(("activity", text.into()));
                    }
                }
            }
            // open maps hear about lost archive writes as they happen (new ones read /api/info)
            let now = map.archive_health();
            if now["dropped"] != health["dropped"] || now["write_errors"] != health["write_errors"] {
                send(&map.events, "archive", now.clone());
                health = now;
            }
            let live: Vec<_> = hub.feeds.iter().map(|feed| subject(feed)).collect();
            tx.send_if_modified(|previous| {
                let mut changed = false;
                previous.resize(live.len(), None);
                for (slot, next) in previous.iter_mut().zip(live) {
                    if let Some(next) = next {
                        if slot.as_ref() != Some(&next) {
                            *slot = Some(next);
                            changed = true;
                        }
                    } else if let Some(last) = slot {
                        if last["live"] == true {
                            last["live"] = false.into();
                            changed = true;
                        }
                    }
                }
                changed
            });
        }
    };
    tokio::select! {
        r=axum::serve(listener,app.into_make_service_with_connect_info::<SocketAddr>())=>Ok(r?),
        ()=poll=>Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::origin;

    #[tokio::test]
    async fn a_status_file_is_read_only_when_it_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        assert!(super::read_status(&path).await.is_none(), "no file yet");
        std::fs::write(&path, r#"{"title":"Hill","progress":{"done":2,"total":8}"#).unwrap();
        assert!(super::read_status(&path).await.is_none(), "half written");
        std::fs::write(&path, "[1,2,3]").unwrap();
        assert!(super::read_status(&path).await.is_none(), "not an object");
        std::fs::write(&path, r#"{"title":"Hill","progress":{"done":2,"total":8}}"#).unwrap();
        assert_eq!(super::read_status(&path).await.unwrap().1["progress"]["total"], 8);
        // the rows of a target surface are left for their own request, under a version that follows them
        let with = |rows: &str| serde_json::from_str(&format!(r#"{{"title":"Hill","surface":{{"x0":-8,"z0":4,"rows":{rows}}}}}"#)).unwrap();
        let (a, b): (serde_json::Value, serde_json::Value) =
            (super::lean(with("[[64,null],[65,66]]")), super::lean(with("[[64,null],[65,65]]")));
        assert!(a["surface"]["rows"].is_null() && a["surface"]["x0"] == -8 && a["title"] == "Hill");
        assert!(a["surface"]["version"].is_string() && a["surface"]["version"] != b["surface"]["version"]);
        std::fs::write(&path, format!(r#"{{"title":"{}"}}"#, "x".repeat(super::STATUS_LIMIT as usize))).unwrap();
        assert!(super::read_status(&path).await.is_none(), "too large to send to every viewer");
    }

    #[test]
    fn a_policy_names_only_the_origin_of_where_heads_come_from() {
        assert_eq!(origin("https://heads.example.org/face/{uuid}?width=64"), Some("https://heads.example.org"));
        assert_eq!(origin("http://127.0.0.1:9000/face/{uuid}"), Some("http://127.0.0.1:9000"));
        // nothing that could add a directive of its own, and nothing that isn't a web address
        assert_eq!(origin("https://heads.example.org; script-src *"), None);
        assert_eq!((origin("heads.example.org/face"), origin("https://"), origin("data:image/png;base64,")), (None, None, None));
    }
}
