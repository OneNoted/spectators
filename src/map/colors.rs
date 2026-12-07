use anyhow::{anyhow, bail, ensure, Result};
use bytes::Bytes;
use serde_json::{json, Value};
use spectators_atlas::blocks::Blocks;
use std::path::Path;

const PALETTE: &str = include_str!("../../assets/palette.txt");
const BIOMES: &str = include_str!("../../assets/biomes.txt");

fn matches(pattern: &str, name: &str) -> bool {
    let Some((prefix, rest)) = pattern.split_once('*') else { return pattern == name };
    let mut parts = rest.rsplitn(2, '*');
    let suffix = parts.next().unwrap();
    let Some(mut middle) = name.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else { return false };
    for part in parts.flat_map(|p| p.split('*')) {
        let Some((_, tail)) = middle.split_once(part) else { return false };
        middle = tail;
    }
    true
}
fn rows(s: &str) -> impl Iterator<Item = Vec<&str>> {
    s.lines().map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('#')).map(|s| s.split_whitespace().collect())
}
fn palette(s: &str) -> Result<Vec<(&str, [u8; 4])>> {
    rows(s)
        .map(|row| {
            let [pattern, color, tint @ ..] = row.as_slice() else { bail!("invalid palette row {row:?}") };
            ensure!(color.len() == 7 && color.starts_with('#'), "invalid palette color {color}");
            let rgb = u32::from_str_radix(&color[1..], 16)?.to_be_bytes();
            let tint = match tint {
                [] => 0,
                ["grass"] => 1,
                ["foliage"] => 2,
                ["water"] => 3,
                _ => bail!("invalid tint {tint:?}"),
            };
            Ok((*pattern, [rgb[1], rgb[2], rgb[3], tint]))
        })
        .collect()
}
pub fn blocks(path: Option<&Path>) -> Result<(Value, Bytes)> {
    let custom = path.map(std::fs::read_to_string).transpose()?.unwrap_or_default();
    let mut colors = palette(&custom)?;
    colors.extend(palette(PALETTE)?);
    let b = Blocks::get();
    let mut names = vec![];
    let mut counts = vec![];
    let mut bytes = Vec::with_capacity(b.state_count() * 4);
    let mut state = 0;
    while state < b.state_count() {
        let id = b.block_of(state as u32);
        let name = b.name(id);
        let end = if id == b.block_of(b.state_count() as u32 - 1) { b.state_count() } else { b.first_state(id + 1) as usize };
        let rgba = colors.iter().find(|(p, _)| matches(p, name)).ok_or_else(|| anyhow!("no palette color for {name}"))?.1;
        names.push(name);
        counts.push(end - state);
        for _ in state..end {
            bytes.extend_from_slice(&rgba);
        }
        state = end;
    }
    Ok((json!({"names":names,"counts":counts}), bytes.into()))
}
pub fn biomes(names: Vec<String>) -> Value {
    let colors: Vec<_> = rows(BIOMES).collect();
    Value::Array(
        names
            .into_iter()
            .map(|name| {
                let row = colors
                    .iter()
                    .find(|r| matches(r[0], name.strip_prefix("minecraft:").unwrap_or(&name)))
                    .expect("built-in biome wildcard");
                json!({"name":name,"grass":row[1],"foliage":row[2],"water":row[3]})
            })
            .collect(),
    )
}
