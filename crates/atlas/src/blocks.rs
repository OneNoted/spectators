use std::{collections::HashMap, sync::OnceLock};

pub struct Blocks {
    names: Vec<&'static str>,
    indices: HashMap<&'static str, u16>,
    first: Vec<u32>,
    blocks: Vec<u16>,
    surface: Vec<u8>,
    spawn: Vec<Spawn>,
    map_color: Vec<u8>,
}

/// What a block state means to a monster looking for a place to spawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spawn {
    /// It can't stand on this or be in it.
    No,
    /// It can spawn inside this: air, plants, a dusting of snow.
    Inside,
    /// It can stand on this.
    Floor,
}

impl Blocks {
    pub fn get() -> &'static Self {
        static TABLE: OnceLock<Blocks> = OnceLock::new();
        TABLE.get_or_init(|| {
            let mut table = Blocks {
                names: vec![],
                indices: HashMap::new(),
                first: vec![],
                blocks: vec![],
                surface: vec![],
                spawn: vec![],
                map_color: vec![],
            };
            for mut row in crate::rows(include_str!("../data/blocks-26.3.txt")) {
                let name = row.next().unwrap();
                let count = row.next().unwrap().parse::<usize>().unwrap();
                let index = table.names.len() as u16;
                table.indices.insert(name, index);
                table.names.push(name);
                table.first.push(table.blocks.len() as u32);
                table.blocks.extend(std::iter::repeat_n(index, count));
                let class = match name {
                    "air" | "cave_air" | "void_air" => 0,
                    "water" | "bubble_column" | "seagrass" | "tall_seagrass" | "kelp" | "kelp_plant" => 1,
                    _ => 2,
                };
                table.surface.extend(std::iter::repeat_n(class, count));
            }
            // most blocks are a floor in every state; the table lists the rest
            table.spawn = vec![Spawn::Floor; table.blocks.len()];
            for mut row in crate::rows(include_str!("../data/spawn-26.3.txt")) {
                let block = table.indices[row.next().unwrap()];
                let classes = row.next().unwrap().as_bytes();
                let first = table.first[usize::from(block)] as usize;
                let count = table.blocks[first..].iter().take_while(|&&b| b == block).count();
                assert!(classes.len() == 1 || classes.len() == count);
                for (i, class) in table.spawn[first..first + count].iter_mut().enumerate() {
                    *class = match classes[i % classes.len()] {
                        b'f' => Spawn::Floor,
                        b'o' => Spawn::Inside,
                        _ => Spawn::No,
                    };
                }
            }
            // most blocks that have states are one colour in all of them; the table lists every block that has one
            table.map_color = vec![0; table.blocks.len()];
            for mut row in crate::rows(include_str!("../data/map-colors-26.3.txt")) {
                let block = table.indices[row.next().unwrap()];
                let ids = row.next().unwrap().as_bytes();
                let first = table.first[usize::from(block)] as usize;
                let count = table.blocks[first..].iter().take_while(|&&b| b == block).count();
                assert!(ids.len() == 1 || ids.len() == count);
                for (i, color) in table.map_color[first..first + count].iter_mut().enumerate() {
                    *color = ids[i % ids.len()] - b'0';
                }
            }
            assert!(table.blocks.len() <= usize::from(crate::tile::UNKNOWN));
            table
        })
    }

    pub fn state_count(&self) -> usize {
        self.blocks.len()
    }
    pub fn block_of(&self, state: u32) -> u16 {
        self.blocks.get(state as usize).copied().unwrap_or(0)
    }
    pub fn name(&self, block: u16) -> &str {
        self.names[usize::from(block)]
    }
    pub fn index(&self, name: &str) -> Option<u16> {
        self.indices.get(name.strip_prefix("minecraft:").unwrap_or(name)).copied()
    }
    pub fn first_state(&self, block: u16) -> u32 {
        self.first[usize::from(block)]
    }
    pub fn is_air(&self, state: u32) -> bool {
        self.surface(state) == 0
    }
    pub fn is_water(&self, state: u32) -> bool {
        self.surface(state) == 1
    }
    pub fn spawn(&self, state: u32) -> Spawn {
        self.spawn.get(state as usize).copied().unwrap_or(Spawn::No)
    }
    /// The base colour a map item draws this state in: an id in the game's map colour table,
    /// 0 for none (glass, a torch: the map shows what is underneath).
    pub fn map_color(&self, state: u32) -> u8 {
        self.map_color.get(state as usize).copied().unwrap_or(0)
    }
    pub(crate) fn surface(&self, state: u32) -> u8 {
        self.surface.get(state as usize).copied().unwrap_or(0)
    }
}

#[test]
fn map_colors_come_from_the_game() {
    let b = Blocks::get();
    let color = |name: &str, state: u32| b.map_color(b.first_state(b.index(name).unwrap()) + state);
    assert_eq!([color("air", 0), color("glass", 0), color("torch", 0)], [0, 0, 0]);
    assert_eq!([color("grass_block", 0), color("stone", 0), color("water", 0), color("lava", 0)], [1, 11, 12, 4]);
    // a log shows its bark from the side and its wood from above (axis x, y, z)
    assert_eq!([color("oak_log", 0), color("oak_log", 1), color("oak_log", 2)], [34, 13, 34]);
    assert!(b.map_color.iter().all(|&c| c < 64));
}
