//! Packet and registry ids for Minecraft 26.3 (protocol 777), from the server jar's generated reports.
//! A reference table: not every entry is used everywhere.
#![allow(dead_code)]

pub const PROTOCOL: i32 = 777;
pub const VERSION_NAME: &str = "26.3";

/// Clientbound, play state.
pub mod play {
    pub const BUNDLE_DELIMITER: i32 = 0;
    pub const ADD_ENTITY: i32 = 1;
    pub const ANIMATE: i32 = 2;
    pub const BLOCK_DESTRUCTION: i32 = 5;
    pub const BLOCK_ENTITY_DATA: i32 = 6;
    pub const BLOCK_EVENT: i32 = 7;
    pub const BLOCK_UPDATE: i32 = 8;
    pub const BOSS_EVENT: i32 = 9;
    pub const CHANGE_DIFFICULTY: i32 = 10;
    pub const CHUNKS_BIOMES: i32 = 13;
    pub const COMMAND_SUGGESTIONS: i32 = 15;
    pub const COMMANDS: i32 = 16;
    pub const CONTAINER_SET_CONTENT: i32 = 18;
    pub const DAMAGE_EVENT: i32 = 25;
    pub const DISCONNECT: i32 = 32;
    pub const DISGUISED_CHAT: i32 = 33;
    pub const ENTITY_EVENT: i32 = 34;
    pub const ENTITY_POSITION_SYNC: i32 = 35;
    pub const EXPLODE: i32 = 36;
    pub const ADD_TRANSIENT_BLOCK: i32 = 37;
    pub const FORGET_LEVEL_CHUNK: i32 = 38;
    pub const GAME_EVENT: i32 = 39;
    pub const GAME_RULE_VALUES: i32 = 40;
    pub const HURT_ANIMATION: i32 = 43;
    pub const INITIALIZE_BORDER: i32 = 44;
    pub const KEEP_ALIVE: i32 = 45;
    pub const LEVEL_CHUNK_WITH_LIGHT: i32 = 46;
    pub const LEVEL_EVENT: i32 = 47;
    pub const LEVEL_PARTICLES: i32 = 48;
    pub const LIGHT_UPDATE: i32 = 49;
    pub const LOGIN: i32 = 50;
    pub const MAP_ITEM_DATA: i32 = 52;
    pub const MOVE_ENTITY_POS: i32 = 54;
    pub const MOVE_ENTITY_POS_ROT: i32 = 55;
    pub const MOVE_MINECART_ALONG_TRACK: i32 = 56;
    pub const MOVE_ENTITY_ROT: i32 = 57;
    pub const OPEN_SCREEN: i32 = 60;
    pub const PLAYER_ABILITIES: i32 = 65;
    pub const PLAYER_INFO_REMOVE: i32 = 70;
    pub const PLAYER_INFO_UPDATE: i32 = 71;
    pub const PLAYER_POSITION: i32 = 73;
    pub const REMOVE_ENTITIES: i32 = 78;
    pub const REMOVE_MOB_EFFECT: i32 = 79;
    pub const RESET_SCORE: i32 = 80;
    pub const RESPAWN: i32 = 84;
    pub const ROTATE_HEAD: i32 = 85;
    pub const SECTION_BLOCKS_UPDATE: i32 = 86;
    pub const SERVER_DATA: i32 = 88;
    pub const SET_ACTION_BAR_TEXT: i32 = 89;
    pub const SET_BORDER_CENTER: i32 = 90;
    pub const SET_BORDER_LERP_SIZE: i32 = 91;
    pub const SET_BORDER_SIZE: i32 = 92;
    pub const SET_BORDER_WARNING_DELAY: i32 = 93;
    pub const SET_BORDER_WARNING_DISTANCE: i32 = 94;
    pub const SET_CAMERA: i32 = 95;
    pub const SET_CHUNK_CACHE_CENTER: i32 = 96;
    pub const SET_CHUNK_CACHE_RADIUS: i32 = 97;
    pub const SET_DEFAULT_SPAWN_POSITION: i32 = 99;
    pub const SET_DISPLAY_OBJECTIVE: i32 = 100;
    pub const SET_ENTITY_DATA: i32 = 101;
    pub const SET_ENTITY_LINK: i32 = 102;
    pub const SET_ENTITY_MOTION: i32 = 103;
    pub const SET_EQUIPMENT: i32 = 104;
    pub const SET_HEALTH: i32 = 106;
    pub const SET_OBJECTIVE: i32 = 108;
    pub const SET_PASSENGERS: i32 = 109;
    pub const SET_PLAYER_TEAM: i32 = 111;
    pub const SET_SCORE: i32 = 112;
    pub const SET_SIMULATION_DISTANCE: i32 = 113;
    pub const SET_SUBTITLE_TEXT: i32 = 114;
    pub const SET_TIME: i32 = 115;
    pub const SET_TITLE_TEXT: i32 = 116;
    pub const SET_TITLES_ANIMATION: i32 = 117;
    pub const SOUND_ENTITY: i32 = 118;
    pub const SOUND: i32 = 119;
    pub const START_CONFIGURATION: i32 = 120;
    pub const STOP_SOUND: i32 = 121;
    pub const SWING_ANIMATION: i32 = 123;
    pub const SYSTEM_CHAT: i32 = 124;
    pub const TAB_LIST: i32 = 125;
    pub const TAKE_ITEM_ENTITY: i32 = 127;
    pub const TELEPORT_ENTITY: i32 = 128;
    pub const TICKING_STATE: i32 = 130;
    pub const TICKING_STEP: i32 = 131;
    pub const UPDATE_ATTRIBUTES: i32 = 134;
    pub const UPDATE_MOB_EFFECT: i32 = 135;
    pub const UPDATE_TAGS: i32 = 137;
    pub const PROJECTILE_POWER: i32 = 138;
    pub const WAYPOINT: i32 = 141;
}

/// Clientbound, configuration state.
pub mod config {
    pub const CUSTOM_PAYLOAD: i32 = 1;
    pub const DISCONNECT: i32 = 2;
    pub const FINISH_CONFIGURATION: i32 = 3;
    pub const KEEP_ALIVE: i32 = 4;
    pub const RESET_CHAT: i32 = 6;
    pub const REGISTRY_DATA: i32 = 7;
    pub const UPDATE_ENABLED_FEATURES: i32 = 13;
    pub const UPDATE_TAGS: i32 = 14;
    pub const SELECT_KNOWN_PACKS: i32 = 15;
    pub const CUSTOM_REPORT_DETAILS: i32 = 16;
    pub const SERVER_LINKS: i32 = 17;
}

/// Clientbound, login state.
pub mod login {
    pub const DISCONNECT: i32 = 0;
    pub const HELLO: i32 = 1;
    pub const FINISHED: i32 = 2;
    pub const COMPRESSION: i32 = 3;
}

/// Serverbound packets we look at (everything else a spectator sends is ignored).
pub mod serverbound {
    pub mod login {
        pub const HELLO: i32 = 0;
        pub const KEY: i32 = 1;
        pub const ACKNOWLEDGED: i32 = 3;
    }
    pub mod config {
        pub const FINISH_CONFIGURATION: i32 = 3;
    }
    pub mod play {
        pub const ATTACK: i32 = 1;
        pub const CHAT_COMMAND: i32 = 7;
        pub const CHAT_COMMAND_SIGNED: i32 = 8;
        pub const CHAT: i32 = 9;
        pub const COMMAND_SUGGESTION: i32 = 15;
        pub const CONFIGURATION_ACKNOWLEDGED: i32 = 16;
        pub const CONTAINER_CLICK: i32 = 18;
        pub const CONTAINER_CLOSE: i32 = 19;
        pub const MOVE_PLAYER_POS: i32 = 30;
        pub const MOVE_PLAYER_POS_ROT: i32 = 31;
        pub const MOVE_PLAYER_ROT: i32 = 32;
        pub const PLAYER_INPUT: i32 = 43;
        pub const PUNCH: i32 = 46;
        pub const TELEPORT_TO_ENTITY: i32 = 64;
        pub const USE_ITEM_ON: i32 = 66;
    }
}

pub mod game_event {
    pub const START_RAINING: u8 = 1;
    pub const STOP_RAINING: u8 = 2;
    pub const CHANGE_GAME_MODE: u8 = 3;
    pub const RAIN_LEVEL_CHANGE: u8 = 7;
    pub const THUNDER_LEVEL_CHANGE: u8 = 8;
    pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;
}

pub mod entity_type {
    pub const PLAYER: i32 = 159;
    pub const TEXT_DISPLAY: i32 = 135;
    pub const ITEM_DISPLAY: i32 = 73;
    pub const GLOW_ITEM_FRAME: i32 = 61;
}

pub mod sound {
    pub const LEVELUP: i32 = 1321;
    pub const AMETHYST_CHIME: i32 = 30;
    pub const BEACON_DEACTIVATE: i32 = 154;
    pub const ORB_PICKUP: i32 = 622;
    pub const MIRROR_MOVE: i32 = 890;
    pub const NOTE_BELL: i32 = 1167;
    pub const ENDERMAN_TELEPORT: i32 = 603;
}

pub mod item {
    pub const ENDER_EYE: i32 = 1278;
    pub const FILLED_MAP: i32 = 1238;
}

/// `minecraft:map_id` in the data component type registry.
pub const COMPONENT_MAP_ID: i32 = 48;
/// `minecraft:player` in the map decoration type registry: the white arrow.
pub const MAP_DECORATION_PLAYER: i32 = 0;

/// A horizontal direction, as the number entities and their data use for it.
pub mod direction {
    pub const NORTH: i32 = 2;
    pub const SOUTH: i32 = 3;
    pub const WEST: i32 = 4;
    pub const EAST: i32 = 5;
}

pub mod block {
    pub const AIR: u32 = 0;
    pub const STONE: u32 = 1;
    pub const ANDESITE: u32 = 6;
    pub const GRASS_BLOCK: u32 = 9;
    pub const DIRT: u32 = 10;
    pub const OBSIDIAN: u32 = 4925;
    pub const POLISHED_BLACKSTONE: u32 = 25599;
    /// `nether_portal[axis=x]`: the portal sheet runs along x.
    pub const NETHER_PORTAL_X: u32 = 8687;
    /// `nether_portal[axis=z]`: the portal sheet runs along z.
    pub const NETHER_PORTAL_Z: u32 = 8688;
    pub const SLIME_BLOCK: u32 = 14379;
    pub const SEA_LANTERN: u32 = 14739;
    pub const SMOOTH_QUARTZ: u32 = 15329;
    pub const END_ROD: u32 = 16615;
    pub const PURPUR_BLOCK: u32 = 16687;
    pub const PURPUR_PILLAR: u32 = 16695;
    pub const WHITE_CONCRETE: u32 = 17011;
    pub const LIGHT_BLUE_CONCRETE: u32 = 17014;
    pub const PINK_CONCRETE: u32 = 17017;
    pub const CRYING_OBSIDIAN: u32 = 25177;
    pub const AMETHYST_BLOCK: u32 = 26759;
    pub const TUFF: u32 = 26809;
    pub const CALCITE: u32 = 30517;
    pub const MOSS_BLOCK: u32 = 33712;
    pub const PEARLESCENT_FROGLIGHT: u32 = 35439;
}

pub const MENU_GENERIC_9X5: i32 = 4;
/// `brigadier:string` in the command argument type registry.
pub const ARG_STRING: i32 = 5;

/// Entity data: accessor indices and serializer ids (checked against the 26.3 jar).
pub mod data {
    pub const SHARED_FLAGS: u8 = 0;
    pub const POSE: u8 = 6;
    /// A hanging entity (an item frame): the way it faces, and what it holds.
    pub const HANGING_DIRECTION: u8 = 8;
    pub const FRAME_ITEM: u8 = 9;
    pub const INTERP_START: u8 = 8;
    pub const INTERP_DURATION: u8 = 9;
    pub const TRANSLATION: u8 = 11;
    pub const SCALE: u8 = 12;
    pub const LEFT_ROTATION: u8 = 13;
    pub const BILLBOARD: u8 = 15;
    pub const BRIGHTNESS: u8 = 16;
    pub const VIEW_RANGE: u8 = 17;
    pub const TEXT: u8 = 23;
    pub const LINE_WIDTH: u8 = 24;
    pub const BACKGROUND: u8 = 25;
    pub const STYLE_FLAGS: u8 = 27;
    pub const ITEM_STACK: u8 = 23;
    pub const ITEM_DISPLAY_CONTEXT: u8 = 24;
    pub const GLOW_COLOR: u8 = 22;

    pub const SER_BYTE: i32 = 0;
    pub const SER_INT: i32 = 1;
    pub const SER_FLOAT: i32 = 3;
    pub const SER_COMPONENT: i32 = 5;
    pub const SER_ITEM: i32 = 7;
    pub const SER_DIRECTION: i32 = 12;
    pub const SER_POSE: i32 = 20;
    pub const SER_VECTOR3: i32 = 39;
    pub const SER_QUATERNION: i32 = 40;

    pub const POSE_STANDING: i32 = 0;
    pub const POSE_CROUCHING: i32 = 5;
}
