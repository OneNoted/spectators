use crate::{
    chunk::DimInfo,
    wire::{Malformed, Reader, Result},
};

fn entries<T>(body: &[u8], registry: &str, mut entry: impl FnMut(&str, Option<&[u8]>) -> Result<T>) -> Result<Vec<T>> {
    let mut r = Reader(body);
    if r.string()? != registry {
        return Err(Malformed);
    }
    let count = r.var()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let name = r.string()?;
        let data = match r.byte()? {
            0 => None,
            1 => Some(r.nbt()?),
            _ => return Err(Malformed),
        };
        entries.push(entry(name, data)?);
    }
    if !r.0.is_empty() {
        return Err(Malformed);
    }
    Ok(entries)
}

pub fn biomes(body: &[u8]) -> Option<Vec<String>> {
    entries(body, "minecraft:worldgen/biome", |name, _| Ok(name.to_owned())).ok()
}

fn dimension(nbt: &[u8]) -> Result<DimInfo> {
    let fields = nbt.strip_prefix(&[10]).ok_or(Malformed)?;
    let number = |name: &[u8]| {
        let mut r = Reader(fields);
        match r.field(name)? {
            1 => Ok(i32::from(r.byte()? as i8)),
            2 => Ok(i32::from(r.short()?)),
            3 => r.int(),
            _ => Err(Malformed),
        }
    };
    let dim = DimInfo { min_y: number(b"min_y")?, height: number(b"height")?, has_ceiling: number(b"has_ceiling").unwrap_or(0) != 0 };
    dim.validate()?;
    Ok(dim)
}

pub fn dimension_types(body: &[u8]) -> Option<Vec<(String, Option<DimInfo>)>> {
    entries(body, "minecraft:dimension_type", |name, data| Ok((name.to_owned(), data.map(dimension).transpose()?))).ok()
}

pub fn vanilla_dimension(name: &str) -> Option<DimInfo> {
    let (min_y, height, has_ceiling) = match name.strip_prefix("minecraft:").unwrap_or(name) {
        "overworld" => (-64, 384, false),
        "overworld_caves" => (-64, 384, true),
        "the_nether" => (0, 256, true),
        "the_end" => (0, 256, false),
        _ => return None,
    };
    Some(DimInfo { min_y, height, has_ceiling })
}
