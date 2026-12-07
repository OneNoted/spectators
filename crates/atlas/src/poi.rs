use crate::{
    blocks::Blocks,
    chunk::{ChunkData, Overlay, States},
    wire::Reader,
};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Poi {
    pub kind: u16,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub count: u32,
    pub detail: String,
}

#[derive(Default)]
struct Catalog {
    kinds: Vec<String>,
    entities: Vec<Option<u16>>,
    spawner: u32,
    tracked: Vec<u64>,
    state_kinds: Vec<Option<u16>>,
    structures: Vec<String>,
    rules: Vec<(u16, Vec<Condition>)>,
}

enum Condition {
    Count(u16, u32),
    Detail(u16, &'static str),
    Below(i32),
    AtLeast(i32),
}

fn glob(pattern: &str, name: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut tail) = name.strip_prefix(head) else { return false };
    let mut parts = rest.split('*');
    let suffix = parts.next_back().unwrap();
    let Some(middle) = tail.strip_suffix(suffix) else { return false };
    tail = middle;
    for part in parts {
        let Some((_, remaining)) = tail.split_once(part) else { return false };
        tail = remaining;
    }
    true
}

impl Catalog {
    fn get() -> &'static Self {
        static DATA: OnceLock<Catalog> = OnceLock::new();
        DATA.get_or_init(|| {
            let blocks = Blocks::get();
            let types: Vec<_> = crate::rows(include_str!("../data/block-entities-26.3.txt")).map(|mut line| line.next().unwrap()).collect();
            let mut c = Catalog {
                entities: vec![None; types.len()],
                spawner: types.iter().position(|&s| s == "mob_spawner").unwrap() as u32,
                tracked: vec![0; blocks.state_count().div_ceil(64)],
                state_kinds: vec![None; blocks.state_count()],
                ..Self::default()
            };
            for mut row in crate::rows(include_str!("../data/poi.txt")) {
                let kind = c.kinds.len() as u16;
                c.kinds.push(row.next().unwrap().to_owned());
                for source in row {
                    let (category, pattern) = source.split_once(':').unwrap();
                    match category {
                        "entity" => {
                            for (i, name) in types.iter().enumerate() {
                                if glob(pattern, name) {
                                    c.entities[i] = Some(kind);
                                }
                            }
                        }
                        "block" => {
                            for (i, k) in c.state_kinds.iter_mut().enumerate() {
                                if glob(pattern, blocks.name(blocks.block_of(i as u32))) {
                                    *k = Some(kind);
                                    c.tracked[i / 64] |= 1 << (i % 64);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            let kind = |name: &str| c.kinds.iter().position(|s| s == name).unwrap() as u16;
            for mut row in crate::rows(include_str!("../data/structures.txt")) {
                let name = row.next().unwrap();
                let id = c.structures.iter().position(|s| s == name).unwrap_or_else(|| {
                    c.structures.push(name.to_owned());
                    c.structures.len() - 1
                });
                let rule = row
                    .map(|s| {
                        if let Some(y) = s.strip_prefix("y<") {
                            Condition::Below(y.parse().unwrap())
                        } else if let Some(y) = s.strip_prefix("y>=") {
                            Condition::AtLeast(y.parse().unwrap())
                        } else if let Some((k, n)) = s.split_once(">=") {
                            Condition::Count(kind(k), n.parse().unwrap())
                        } else if let Some((k, detail)) = s.split_once('=') {
                            Condition::Detail(kind(k), detail)
                        } else {
                            Condition::Count(kind(s), 1)
                        }
                    })
                    .collect();
                c.rules.push((id as u16, rule));
            }
            c
        })
    }
    fn tracked(&self, state: u32) -> bool {
        self.tracked.get(state as usize / 64).is_some_and(|word| word & (1 << (state % 64)) != 0)
    }
}

pub fn kinds() -> &'static [String] {
    &Catalog::get().kinds
}
pub fn structures() -> &'static [String] {
    &Catalog::get().structures
}

fn spawner(nbt: &[u8]) -> Option<&str> {
    let mut r = Reader(nbt.strip_prefix(&[10])?);
    if r.field(b"SpawnData").ok()? != 10 || r.field(b"entity").ok()? != 10 || r.field(b"id").ok()? != 8 {
        return None;
    }
    let id = std::str::from_utf8(r.nbt_string().ok()?).ok()?;
    Some(id.split_once(':').map_or(id, |(_, name)| name))
}

pub fn scan(chunk: &ChunkData, overlay: Option<&Overlay>) -> Vec<Poi> {
    let c = Catalog::get();
    let mut found = Vec::new();
    for entity in chunk.block_entities() {
        let Some(&Some(kind)) = c.entities.get(entity.type_id as usize) else { continue };
        if let Some(state) = overlay.and_then(|o| o.get(entity.x, entity.y, entity.z)) {
            let blocks = Blocks::get();
            let old = chunk.state((entity.x & 15) as usize, entity.y, (entity.z & 15) as usize);
            if blocks.is_air(state) || blocks.block_of(state) != blocks.block_of(old) {
                continue;
            }
        }
        let detail = if entity.type_id == c.spawner { spawner(entity.nbt).unwrap_or("") } else { "" };
        found.push(Poi { kind, x: entity.x, y: entity.y, z: entity.z, count: 1, detail: detail.to_owned() });
    }

    let mut indices: Vec<Option<usize>> = vec![None; c.kinds.len()];
    for (s, section) in chunk.layers.iter().enumerate() {
        let patches = chunk.patches(overlay, s);
        let mut record = |i: usize, state: u32, count: u32| {
            let Some(&Some(kind)) = c.state_kinds.get(state as usize) else { return };
            let index = *indices[usize::from(kind)].get_or_insert_with(|| {
                found.push(Poi {
                    kind,
                    x: chunk.x * 16 + (i & 15) as i32,
                    y: chunk.dim.min_y + (s * 16 + i / 256) as i32,
                    z: chunk.z * 16 + ((i >> 4) & 15) as i32,
                    count: 0,
                    detail: String::new(),
                });
                found.len() - 1
            });
            found[index].count += count;
        };
        if !section.may_contain(|id| c.tracked(id)) {
            if let Some(patches) = patches {
                // With no base hits, only the patch positions can contribute, in Y/Z/X order.
                let mut hits: Vec<_> = patches.iter().filter(|(_, state)| c.tracked(**state)).collect();
                hits.sort_unstable_by_key(|(&i, _)| i);
                for (&i, &id) in hits {
                    record(usize::from(i), id, 1);
                }
            }
            continue;
        }
        match section.states(patches) {
            States::Single(id) => record(0, id, 4096),
            States::Many(values) => {
                for (i, &id) in values.iter().enumerate() {
                    record(i, id, 1)
                }
            }
        }
    }
    found
}

fn match_rule<'a>(conditions: &[Condition], pois: &[&'a Poi]) -> Option<&'a Poi> {
    let mut first: Option<&Poi> = None;
    for cond in conditions {
        let point = match *cond {
            Condition::Count(kind, min) => {
                let mut matches = pois.iter().copied().filter(|p| p.kind == kind && p.count > 0);
                let p = matches.next()?;
                if matches.fold(p.count, |n, p| n.saturating_add(p.count)) < min {
                    return None;
                }
                p
            }
            Condition::Detail(kind, detail) => pois.iter().copied().find(|p| p.kind == kind && p.count > 0 && p.detail == detail)?,
            Condition::Below(y) => first.filter(|p| p.y < y)?,
            Condition::AtLeast(y) => first.filter(|p| p.y >= y)?,
        };
        first.get_or_insert(point);
    }
    first
}

pub fn infer(pois: &[Poi]) -> Vec<(u16, i32, i32, i32)> {
    let c = Catalog::get();
    let mut chunks: Vec<Vec<&Poi>> = Vec::new();
    let mut indices = HashMap::new();
    for p in pois {
        let i = *indices.entry((p.x >> 4, p.z >> 4)).or_insert_with(|| {
            chunks.push(Vec::new());
            chunks.len() - 1
        });
        chunks[i].push(p);
    }
    let mut found = Vec::new();
    for points in chunks {
        let mut matched = vec![false; c.structures.len()];
        for (structure, rule) in &c.rules {
            if matched[usize::from(*structure)] {
                continue;
            }
            if let Some(p) = match_rule(rule, &points) {
                matched[usize::from(*structure)] = true;
                found.push((*structure, p.x, p.y, p.z));
            }
        }
    }
    found
}
