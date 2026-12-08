use super::{colors, seed, tiles, Map};
use anyhow::Result;
use axum::http::StatusCode;
use rusqlite::{params, Connection, OptionalExtension, Params, Row};
use serde::Serialize;
use serde_json::{json, Value};
use spectators_atlas::{
    placement::{sets, StructureSet},
    poi,
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::Path,
    sync::Arc,
};

#[derive(Debug)]
pub struct Problem(pub StatusCode, pub String);
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Problem {}
pub fn bad(s: &str) -> anyhow::Error {
    Problem(StatusCode::BAD_REQUEST, s.into()).into()
}
pub fn missing() -> anyhow::Error {
    Problem(StatusCode::NOT_FOUND, "world, dimension or resource not found".into()).into()
}
pub fn rows<T>(db: &Connection, sql: &str, args: impl Params, f: impl FnMut(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
    Ok(db.prepare_cached(sql)?.query_map(args, f)?.collect::<rusqlite::Result<_>>()?)
}
pub fn dimension(db: &Connection, w: &str, d: &str) -> Result<i64> {
    db.query_row("SELECT id FROM dimension WHERE world=? AND dir=?", params![w, d], |r| r.get(0)).optional()?.ok_or_else(missing)
}
pub fn info(map: &Map, db: &Connection, current: &[Arc<str>], can_edit: bool) -> Result<Value> {
    let mut worlds = vec![];
    for w in rows(db, "SELECT id FROM world ORDER BY id", [], |r| r.get::<_, String>(0))? {
        let dimensions = rows(db, "SELECT dir,name,min_y,height,chunks FROM dimension WHERE world=? ORDER BY name", [&w], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"min_y":r.get::<_,i32>(2)?,"height":r.get::<_,i32>(3)?,"chunks":r.get::<_,i64>(4)?
            }))
        })?;
        worlds.push(json!({"id":w,"current":current.iter().any(|id| id.as_ref() == w),"seed_known":seed(&map.cfg,&w).is_some(),"dimensions":dimensions}));
    }
    let sets: Vec<_> =
        sets().iter().map(|s| json!({"name":s.name,"dimension":s.dimension,"spacing":s.spacing,"separation":s.separation})).collect();
    Ok(
        json!({"worlds":worlds,"version":crate::protocol::ids::VERSION_NAME,"can_edit":can_edit,"kinds":poi::kinds(),"structures":poi::structures(),"sets":sets,"archive":map.archive_health(),"join":map.cfg.join_address,"heads":map.cfg.heads,"items":map.cfg.items,"status":map.cfg.status.is_some(),"activity":map.cfg.activity.is_some(),"viewer":map.cfg.viewer.is_some()}),
    )
}
pub fn biomes(db: &Connection, w: &str) -> Result<Value> {
    let text: String = db.query_row("SELECT biomes FROM world WHERE id=?", [w], |r| r.get(0)).optional()?.ok_or_else(missing)?;
    Ok(colors::biomes(serde_json::from_str(&text)?))
}
pub fn tile_index(db: &Connection, id: i64) -> Result<Value> {
    let tiles =
        rows(db, "SELECT level,x,z,version FROM tile WHERE dim=?", [id], |r| Ok([r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?, r.get(3)?]))?;
    Ok(json!({"tiles":tiles}))
}
pub fn tile(root: &Path, w: &str, d: &str, level: i32, x: i32, z: i32) -> Result<Vec<u8>> {
    let path = tiles::file(&root.join("tiles").join(w).join(d), level, x, z);
    match std::fs::read(path) {
        Ok(b) => Ok(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(missing()),
        Err(e) => Err(e.into()),
    }
}

pub fn pois(db: &Connection, id: i64, b: [i32; 4], kinds: Option<&str>, limit: usize) -> Result<Value> {
    let [x, z, r, s] = b;
    if r < x || s < z || i64::from((r >> 4) - (x >> 4) + 1) * i64::from((s >> 4) - (z >> 4) + 1) > 256 * 256 {
        return Err(bad("POI bbox must cover at most 65536 chunks"));
    }
    let mut ids = vec![];
    if let Some(list) = kinds {
        for k in list.split(',') {
            ids.push(poi::kinds().iter().position(|v| v == k).ok_or_else(|| bad("unknown POI kind"))?);
        }
    }
    let sql = "SELECT kind,x,y,z,count,detail FROM poi INDEXED BY poi_chunk
        WHERE dim=? AND cx BETWEEN ? AND ? AND cz BETWEEN ? AND ? AND x BETWEEN ? AND ? AND z BETWEEN ? AND ?
        AND (? OR kind IN (SELECT value FROM json_each(?))) LIMIT ?";
    Ok(Value::Array(rows(
        db,
        sql,
        params![id, x >> 4, r >> 4, z >> 4, s >> 4, x, r, z, s, ids.is_empty(), serde_json::to_string(&ids)?, limit as i64],
        |row| {
            Ok(json!({
                "kind":poi::kinds()[usize::from(row.get::<_,u16>(0)?)],
                "x":row.get::<_,i32>(1)?, "y":row.get::<_,i32>(2)?, "z":row.get::<_,i32>(3)?,
                "count":row.get::<_,i32>(4)?, "detail":row.get::<_,String>(5)?
            }))
        },
    )?))
}

#[derive(Serialize)]
pub struct Structure {
    kind: String,
    x: i32,
    y: i32,
    z: i32,
    chunks: usize,
    detail: String,
}
type ClusterList = Arc<Vec<Structure>>;
pub type Clusters = HashMap<i64, (i64, ClusterList)>;
fn root(links: &mut [usize], mut i: usize) -> usize {
    while links[i] != i {
        links[i] = links[links[i]];
        i = links[i];
    }
    i
}
fn cluster(db: &Connection, id: i64) -> Result<ClusterList> {
    let hints = rows(db, "SELECT structure,cx,cz,x,y,z,detail FROM hint WHERE dim=? ORDER BY structure,cx,cz", [id], |r| {
        Ok((
            r.get::<_, u16>(0)? as usize,
            r.get::<_, i32>(1)?,
            r.get::<_, i32>(2)?,
            r.get::<_, i32>(3)?,
            r.get::<_, i32>(4)?,
            r.get::<_, i32>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut links: Vec<_> = (0..hints.len()).collect();
    let mut grid = HashMap::new();
    for (i, &(s, cx, cz, ..)) in hints.iter().enumerate() {
        for x in cx - 3..=cx + 3 {
            for z in cz - 3..=cz + 3 {
                if let Some(&j) = grid.get(&(s, x, z)) {
                    let a = root(&mut links, i);
                    links[a] = root(&mut links, j);
                }
            }
        }
        grid.insert((s, cx, cz), i);
    }
    let mut groups = HashMap::new();
    for (i, h) in hints.into_iter().enumerate() {
        groups.entry(root(&mut links, i)).or_insert_with(Vec::new).push(h);
    }
    let mut out = vec![];
    for group in groups.into_values() {
        let n = group.len() as f64;
        let (sx, sz) = group.iter().fold((0., 0.), |(x, z), p| (x + f64::from(p.3), z + f64::from(p.5)));
        let dist = |p: &(_, _, _, i32, _, i32, _)| (f64::from(p.3) - sx / n).powi(2) + (f64::from(p.5) - sz / n).powi(2);
        let p = group.iter().min_by(|a, b| dist(a).total_cmp(&dist(b))).unwrap();
        let mut counts = HashMap::new();
        for h in &group {
            if !h.6.is_empty() {
                *counts.entry(&h.6).or_insert(0usize) += 1;
            }
        }
        let detail = counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0))).map(|(s, _)| s.clone()).unwrap_or_default();
        out.push(Structure { kind: poi::structures()[p.0].clone(), x: p.3, y: p.4, z: p.5, chunks: group.len(), detail });
    }
    Ok(Arc::new(out))
}
fn distance([x, z]: [i32; 2], px: i32, pz: i32) -> i128 {
    (i128::from(x) - i128::from(px)).pow(2) + (i128::from(z) - i128::from(pz)).pow(2)
}
pub fn structures(db: &Connection, cache: &mut Clusters, id: i64, near: [i32; 2], limit: usize) -> Result<Value> {
    let v = db.query_row("SELECT hints_version FROM dimension WHERE id=?", [id], |r| r.get::<_, i64>(0))?;
    let cached = cache.get(&id).filter(|(version, _)| *version == v).map(|p| p.1.clone());
    let list = match cached {
        Some(c) => c,
        None => {
            let c = cluster(db, id)?;
            cache.insert(id, (v, c.clone()));
            c
        }
    };
    let mut sorted: Vec<_> = list.iter().collect();
    sorted.sort_unstable_by_key(|s| (distance(near, s.x, s.z), s.x, s.z, &s.kind));
    sorted.truncate(limit);
    Ok(serde_json::to_value(sorted)?)
}

pub enum Window {
    Grid([i32; 4]),
    Explore([i32; 2], usize),
}
#[derive(Serialize)]
struct Cell {
    cx: i32,
    cz: i32,
    known: u32,
    total: u32,
    found: bool,
    candidate: Option<(i32, i32)>,
    candidate_known: Option<bool>,
}
struct Coverage {
    regions: HashMap<(i32, i32), [u32; 32]>,
    found: HashSet<(i32, i32)>,
}
impl Coverage {
    fn load(db: &Connection, id: i64, set: &StructureSet, [cx, cz, ex, ez]: [i32; 4]) -> Result<Self> {
        let (x, z, r, s) = (cx * set.spacing, cz * set.spacing, (ex + 1) * set.spacing - 1, (ez + 1) * set.spacing - 1);
        let regions = rows(
            db,
            "WITH RECURSIVE band(rx) AS (SELECT ?1 UNION ALL SELECT rx+1 FROM band WHERE rx<?2)
             SELECT r.rx,rz,present FROM band CROSS JOIN region r WHERE dim=?3 AND r.rx=band.rx AND rz BETWEEN ?4 AND ?5",
            params![x >> 5, r >> 5, id, z >> 5, s >> 5],
            |row| {
                let bits: [u8; 128] = row.get(2)?;
                Ok(((row.get(0)?, row.get(1)?), std::array::from_fn(|i| u32::from_le_bytes(bits.as_chunks::<4>().0[i]))))
            },
        )?
        .into_iter()
        .collect();
        let names: &[&str] = match set.name.as_str() {
            "villages" => &["village"],
            "trial_chambers" => &["trial_chamber"],
            "ancient_cities" => &["ancient_city"],
            "nether_complexes" => &["fortress", "bastion"],
            "ocean_monuments" => &["monument"],
            "end_cities" => &["end_city"],
            "ruined_portals" => &["ruined_portal"],
            _ => &[],
        };
        let mut found = HashSet::new();
        for name in names {
            let k = poi::structures().iter().position(|s| s == name).unwrap();
            let cells = rows(
                db,
                "WITH RECURSIVE band(rx) AS (SELECT ?1 UNION ALL SELECT rx+1 FROM band WHERE rx<?2)
                 SELECT cx,cz FROM band CROSS JOIN hint INDEXED BY hint_area
                 WHERE dim=?3 AND structure=?4 AND (cx >> 5)=band.rx AND cz BETWEEN ?5 AND ?6 AND cx BETWEEN ?7 AND ?8",
                params![x >> 5, r >> 5, id, k as i64, z, s, x, r],
                |row| Ok(set.cell_of(row.get(0)?, row.get(1)?)),
            )?;
            found.extend(cells);
        }
        Ok(Self { regions, found })
    }
    fn count(&self, x: i32, z: i32, r: i32, s: i32) -> u32 {
        let mut n = 0;
        for rx in x >> 5..=(r - 1) >> 5 {
            for rz in z >> 5..=(s - 1) >> 5 {
                let Some(rows) = self.regions.get(&(rx, rz)) else { continue };
                let (left, top) = (rx * 32, rz * 32);
                let mask = (u32::MAX << ((x - left).max(0))) & (u32::MAX >> (32 - (r - left).min(32)));
                for row in &rows[(z - top).max(0) as usize..(s - top).min(32) as usize] {
                    n += (row & mask).count_ones();
                }
            }
        }
        n
    }
    fn cell(&self, set: &StructureSet, seed: Option<i64>, cx: i32, cz: i32) -> Cell {
        let ((x, z), (r, s)) = set.candidate_area((cx, cz));
        let candidate = seed.map(|seed| set.candidate(seed, (cx, cz)));
        Cell {
            cx,
            cz,
            known: self.count(x, z, r, s),
            total: ((r - x) * (s - z)) as u32,
            found: self.found.contains(&(cx, cz)),
            candidate,
            candidate_known: candidate.map(|(x, z)| self.count(x, z, x + 1, z + 1) > 0),
        }
    }
}
pub fn grid(db: &Connection, id: i64, name: &str, seed: Option<i64>, window: Window) -> Result<Value> {
    let set = sets().iter().find(|s| s.name == name).ok_or_else(|| bad("unknown structure set"))?;
    let bounds = match window {
        Window::Grid([x, z, r, s]) => {
            let (a, b) = set.cell_of(x, z);
            let (c, d) = set.cell_of(r, s);
            if r < x || s < z || i64::from(c - a + 1) * i64::from(d - b + 1) > 2500 {
                return Err(bad("grid bbox must cover at most 2500 placement cells"));
            }
            [a, b, c, d]
        }
        Window::Explore([x, z], _) => {
            let (a, b) = set.cell_of(x >> 4, z >> 4);
            [a - 24, b - 24, a + 24, b + 24]
        }
    };
    let coverage = Coverage::load(db, id, set, bounds)?;
    let [a, b, c, d] = bounds;
    let mut cells = vec![];
    match window {
        Window::Grid(_) => {
            for cz in b..=d {
                for cx in a..=c {
                    cells.push(coverage.cell(set, seed, cx, cz));
                }
            }
        }
        Window::Explore(near, limit) => {
            let (x, z) = (a + 24, b + 24);
            let span = set.spacing * 16;
            let order = |c: &Cell| {
                let half = (set.spacing - set.separation) * 8;
                let (x, z) = c.candidate.map_or((c.cx * span + half, c.cz * span + half), |(x, z)| (x * 16 + 8, z * 16 + 8));
                (distance(near, x, z), c.cx, c.cz)
            };
            for ring in 0i32..=24 {
                for dz in -ring..=ring {
                    for dx in -ring..=ring {
                        if dx.abs().max(dz.abs()) != ring {
                            continue;
                        }
                        let cell = coverage.cell(set, seed, x + dx, z + dz);
                        if !cell.found && cell.candidate_known != Some(true) && cell.known < cell.total {
                            cells.push(cell);
                        }
                    }
                }
                if cells.len() >= limit {
                    cells.sort_unstable_by_key(order);
                    cells.truncate(limit);
                    if cells.last().is_none_or(|c| order(c).0 < i128::from(ring * span).pow(2)) {
                        break;
                    }
                }
            }
            cells.sort_unstable_by_key(order);
            cells.truncate(limit);
        }
    }
    Ok(json!({"spacing":set.spacing,"separation":set.separation,"cells":cells}))
}
