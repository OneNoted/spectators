use std::{collections::HashMap, sync::OnceLock};

pub struct Blocks {
    names: Vec<&'static str>,
    indices: HashMap<&'static str, u16>,
    first: Vec<u32>,
    blocks: Vec<u16>,
    surface: Vec<u8>,
}

impl Blocks {
    pub fn get() -> &'static Self {
        static TABLE: OnceLock<Blocks> = OnceLock::new();
        TABLE.get_or_init(|| {
            let mut table = Blocks { names: vec![], indices: HashMap::new(), first: vec![], blocks: vec![], surface: vec![] };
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
    pub(crate) fn surface(&self, state: u32) -> u8 {
        self.surface.get(state as usize).copied().unwrap_or(0)
    }
}
