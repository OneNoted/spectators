use std::{collections::HashMap, sync::OnceLock};

pub struct Blocks {
    names: Vec<&'static str>,
    indices: HashMap<&'static str, u16>,
    first: Vec<u32>,
    blocks: Vec<u16>,
    surface: Vec<u8>,
    spawn: Vec<Spawn>,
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
            let mut table =
                Blocks { names: vec![], indices: HashMap::new(), first: vec![], blocks: vec![], surface: vec![], spawn: vec![] };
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
    pub(crate) fn surface(&self, state: u32) -> u8 {
        self.surface.get(state as usize).copied().unwrap_or(0)
    }
}
