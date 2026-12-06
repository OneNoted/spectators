//! Chat components ("text"), including inline icons (atlas sprites and player heads), and the
//! network NBT they're encoded as.

use bytes::{BufMut, BytesMut};
use std::collections::HashSet;
use std::sync::OnceLock;

/// A network NBT value (only the tags we produce).
#[derive(Clone, Debug, PartialEq)]
pub enum Nbt {
    Byte(i8),
    Str(String),
    List(Vec<Nbt>),
    Compound(Vec<(String, Nbt)>),
    IntArray(Vec<i32>),
}

impl Nbt {
    fn tag(&self) -> u8 {
        match self {
            Nbt::Byte(_) => 1,
            Nbt::Str(_) => 8,
            Nbt::List(_) => 9,
            Nbt::Compound(_) => 10,
            Nbt::IntArray(_) => 11,
        }
    }
    /// Network form: tag type, then payload (no root name).
    pub fn write(&self, b: &mut BytesMut) {
        b.put_u8(self.tag());
        self.write_payload(b);
    }
    fn write_payload(&self, b: &mut BytesMut) {
        match self {
            Nbt::Byte(v) => b.put_i8(*v),
            Nbt::Str(s) => put_mutf8(b, s),
            Nbt::List(items) => {
                b.put_u8(items.first().map_or(0, Nbt::tag));
                b.put_i32(items.len() as i32);
                items.iter().for_each(|i| i.write_payload(b));
            }
            Nbt::Compound(fields) => {
                for (k, v) in fields {
                    b.put_u8(v.tag());
                    put_mutf8(b, k);
                    v.write_payload(b);
                }
                b.put_u8(0);
            }
            Nbt::IntArray(v) => {
                b.put_i32(v.len() as i32);
                v.iter().for_each(|i| b.put_i32(*i));
            }
        }
    }
}

/// NBT strings are Java's "modified UTF-8": UTF-16 code units, each encoded like UTF-8.
fn put_mutf8(b: &mut BytesMut, s: &str) {
    let mut enc = Vec::with_capacity(s.len());
    for c in s.encode_utf16() {
        match c {
            0x0001..=0x007F => enc.push(c as u8),
            0x0000 | 0x0080..=0x07FF => enc.extend([0xC0 | (c >> 6) as u8, 0x80 | (c & 0x3F) as u8]),
            _ => enc.extend([0xE0 | (c >> 12) as u8, 0x80 | ((c >> 6) & 0x3F) as u8, 0x80 | (c & 0x3F) as u8]),
        }
    }
    b.put_u16(enc.len() as u16);
    b.put_slice(&enc);
}

/// What a component shows.
#[derive(Clone, Debug, Default)]
enum Content {
    #[default]
    Empty,
    Literal(String),
    /// A sprite from a texture atlas (`None` = the default blocks atlas).
    Sprite {
        atlas: Option<&'static str>,
        sprite: String,
    },
    /// A player's head, resolved by the client from the UUID.
    Head(u128),
}

/// A chat component: content, style, click/hover behaviour and children.
#[derive(Clone, Debug, Default)]
pub struct Text {
    content: Content,
    color: Option<&'static str>,
    bold: Option<bool>,
    click: Option<String>,
    hover: Option<Box<Text>>,
    extra: Vec<Text>,
}

impl Text {
    pub fn new(s: impl Into<String>) -> Self {
        Text { content: Content::Literal(s.into()), ..Default::default() }
    }
    pub fn empty() -> Self {
        Text::default()
    }
    /// A GUI sprite, e.g. `hud/heart/full`.
    pub fn gui(sprite: &str) -> Self {
        Text::sprite(Some("minecraft:gui"), sprite)
    }
    /// An item texture, e.g. `ender_eye` (only if vanilla has a flat texture for it).
    pub fn item(id: &str) -> Option<Self> {
        let id = id.trim_start_matches("minecraft:");
        let sprites = known_sprites();
        if sprites.contains(&format!("item/{id}")) {
            Some(Text::sprite(Some("minecraft:items"), &format!("item/{id}")))
        } else if sprites.contains(&format!("block/{id}")) {
            Some(Text::sprite(None, &format!("block/{id}")))
        } else {
            None
        }
    }
    /// A block texture, e.g. `grass_block_side`.
    pub fn block(name: &str) -> Self {
        Text::sprite(None, &format!("block/{name}"))
    }
    fn sprite(atlas: Option<&'static str>, sprite: &str) -> Self {
        Text { content: Content::Sprite { atlas, sprite: format!("minecraft:{sprite}") }, ..Default::default() }
    }
    /// A player's face.
    pub fn head(uuid: u128) -> Self {
        Text { content: Content::Head(uuid), ..Default::default() }
    }

    pub fn color(mut self, color: &'static str) -> Self {
        self.color = Some(color);
        self
    }
    pub fn bold(mut self) -> Self {
        self.bold = Some(true);
        self
    }
    /// Run `command` (with its leading slash) when clicked.
    pub fn on_click(mut self, command: &str) -> Self {
        self.click = Some(command.to_string());
        self
    }
    pub fn on_hover(mut self, t: Text) -> Self {
        self.hover = Some(Box::new(t));
        self
    }
    pub fn then(mut self, child: Text) -> Self {
        self.extra.push(child);
        self
    }
    pub fn push(&mut self, child: Text) {
        self.extra.push(child);
    }

    /// The text without styling or icons.
    pub fn plain(&self) -> String {
        let own = match &self.content {
            Content::Literal(s) => s.as_str(),
            _ => "",
        };
        self.extra.iter().fold(own.to_string(), |acc, e| acc + &e.plain())
    }

    fn is_plain_literal(&self) -> bool {
        matches!(self.content, Content::Literal(_) | Content::Empty)
            && self.color.is_none()
            && self.bold.is_none()
            && self.click.is_none()
            && self.hover.is_none()
            && self.extra.is_empty()
    }

    pub fn to_nbt(&self) -> Nbt {
        if self.is_plain_literal() {
            return Nbt::Str(self.plain());
        }
        self.to_compound()
    }
    fn to_compound(&self) -> Nbt {
        let mut f: Vec<(String, Nbt)> = Vec::new();
        match &self.content {
            Content::Empty => f.push(("text".into(), Nbt::Str(String::new()))),
            Content::Literal(s) => f.push(("text".into(), Nbt::Str(s.clone()))),
            Content::Sprite { atlas, sprite } => {
                if let Some(a) = atlas {
                    f.push(("atlas".into(), Nbt::Str(a.to_string())));
                }
                f.push(("sprite".into(), Nbt::Str(sprite.clone())));
            }
            Content::Head(uuid) => {
                let ints = [(uuid >> 96) as i32, (uuid >> 64) as i32, (uuid >> 32) as i32, *uuid as i32];
                f.push(("player".into(), Nbt::Compound(vec![("id".into(), Nbt::IntArray(ints.to_vec()))])));
            }
        }
        if let Some(c) = self.color {
            f.push(("color".into(), Nbt::Str(c.into())));
        }
        if let Some(v) = self.bold {
            f.push(("bold".into(), Nbt::Byte(v as i8)));
        }
        if let Some(cmd) = &self.click {
            let ev = vec![("action".into(), Nbt::Str("run_command".into())), ("command".into(), Nbt::Str(cmd.clone()))];
            f.push(("click_event".into(), Nbt::Compound(ev)));
        }
        if let Some(h) = &self.hover {
            let ev = vec![("action".into(), Nbt::Str("show_text".into())), ("value".into(), h.to_nbt())];
            f.push(("hover_event".into(), Nbt::Compound(ev)));
        }
        if !self.extra.is_empty() {
            f.push(("extra".into(), Nbt::List(self.extra.iter().map(Text::to_compound).collect())));
        }
        Nbt::Compound(f)
    }
    pub fn write(&self, b: &mut BytesMut) {
        self.to_nbt().write(b);
    }

    /// Legacy JSON (login-phase disconnects and the server list), literal text only.
    pub fn to_json(&self) -> serde_json::Value {
        if self.is_plain_literal() {
            return self.plain().into();
        }
        let mut m = serde_json::Map::new();
        let text = match &self.content {
            Content::Literal(s) => s.clone(),
            _ => String::new(),
        };
        m.insert("text".into(), text.into());
        if let Some(c) = self.color {
            m.insert("color".into(), c.into());
        }
        if let Some(v) = self.bold {
            m.insert("bold".into(), v.into());
        }
        if !self.extra.is_empty() {
            m.insert("extra".into(), self.extra.iter().map(Text::to_json).collect::<Vec<_>>().into());
        }
        m.into()
    }
}

/// Vanilla 26.3's flat item/block textures, so icons never fall back to the missing texture.
fn known_sprites() -> &'static HashSet<String> {
    static SPRITES: OnceLock<HashSet<String>> = OnceLock::new();
    SPRITES.get_or_init(|| include_str!("../../assets/sprites.txt").lines().map(str::to_string).collect())
}

/// Convert a JSON chat component (as mineflayer decodes it) into the NBT form 26.3 expects.
/// Styling and translations survive; click/hover events and exotic content are dropped.
pub fn json_to_nbt(v: &serde_json::Value) -> Option<Nbt> {
    use serde_json::Value as J;
    fn literal(s: String) -> Nbt {
        Nbt::Compound(vec![("text".into(), Nbt::Str(s))])
    }
    fn convert(v: &J, depth: u32) -> Option<Nbt> {
        if depth > 32 {
            return None;
        }
        match v {
            J::String(s) => Some(literal(s.clone())),
            J::Number(n) => Some(literal(n.to_string())),
            J::Bool(b) => Some(literal(b.to_string())),
            J::Null => None,
            J::Array(items) => {
                let mut it = items.iter().filter_map(|e| convert(e, depth + 1));
                let mut first = it.next()?;
                let rest: Vec<Nbt> = it.collect();
                if let (Nbt::Compound(f), false) = (&mut first, rest.is_empty()) {
                    f.push(("extra".into(), Nbt::List(rest)));
                }
                Some(first)
            }
            J::Object(o) => {
                let mut f: Vec<(String, Nbt)> = Vec::new();
                for (k, val) in o {
                    match (k.as_str(), val) {
                        ("text" | "translate" | "fallback" | "keybind" | "color" | "font" | "insertion", J::String(s)) => {
                            f.push((k.clone(), Nbt::Str(s.clone())))
                        }
                        ("text", J::Number(n)) => f.push((k.clone(), Nbt::Str(n.to_string()))),
                        ("bold" | "italic" | "underlined" | "strikethrough" | "obfuscated", J::Bool(b)) => {
                            f.push((k.clone(), Nbt::Byte(*b as i8)))
                        }
                        ("extra" | "with", J::Array(a)) => {
                            let items: Vec<Nbt> = a.iter().filter_map(|e| convert(e, depth + 1)).collect();
                            if !items.is_empty() {
                                f.push((k.clone(), Nbt::List(items)));
                            }
                        }
                        _ => {}
                    }
                }
                if !f.iter().any(|(k, _)| matches!(k.as_str(), "text" | "translate" | "keybind")) {
                    f.push(("text".into(), Nbt::Str(String::new())));
                }
                Some(Nbt::Compound(f))
            }
        }
    }
    convert(v, 0)
}

/// Write a JSON chat component as NBT (with a plain fallback).
pub fn write_json_component(b: &mut BytesMut, json: &serde_json::Value, fallback: &str) {
    json_to_nbt(json).unwrap_or_else(|| Nbt::Str(fallback.to_string())).write(b);
}
