#![forbid(unsafe_code)]
//! Map data from Minecraft Java 26.3 packet bodies.

pub mod blocks;
pub mod chunk;
pub mod placement;
pub mod poi;
pub mod registry;
pub mod summary;
pub mod tile;
mod wire;

pub use chunk::{BlockEntity, ChunkData, DimInfo, Overlay};
pub use wire::Malformed;

fn rows(data: &'static str) -> impl Iterator<Item = std::str::SplitWhitespace<'static>> {
    data.lines().map(|line| line.split('#').next().unwrap().trim()).filter(|line| !line.is_empty()).map(str::split_whitespace)
}
