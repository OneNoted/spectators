//! What was in each container the last time a subject had it open.
//!
//! The game sends a container's contents only to the player who opens it, so this is a record of
//! sightings: one per container, and the newest wins whichever feed it came from. A tap reports
//! each window its subject opens together with the block it belongs to (frame `CONTAINER`).

use crate::protocol::codec::Reader;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// A container a block can't have more slots than (a double chest has 54).
const MAX_SLOTS: usize = 256;
const MAX_STACK_BYTES: usize = 1 << 16;
const MAX_PACKED: usize = 4096;
/// The player's own slots at the end of every window but a lectern's.
pub const OWN_SLOTS: usize = 36;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub world: String,
    pub dimension: String,
    pub at: [i32; 3],
    /// The other half of a double chest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also: Option<[i32; 3]>,
    /// The block, e.g. `chest`.
    pub block: String,
    /// Whose it is, when the contents follow a player and not the block: an ender chest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The menu the game opened, and how many slots its window has with the player's own.
    pub menu: i32,
    pub size: usize,
    /// The container's own slots: raw item stacks, as the server sent them.
    #[serde(with = "hex_list")]
    pub slots: Vec<Bytes>,
    /// What is packed inside the boxes and bundles among them, in all: `(item, count)`. A stack's
    /// components aren't read here, so the tap says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packed: Vec<(i32, i64)>,
    /// When it was seen (unix milliseconds) and by which feed.
    pub seen: u64,
    pub by: String,
}

mod hex_list {
    use bytes::Bytes;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(slots: &[Bytes], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(slots.iter().map(|b| b.iter().map(|x| format!("{x:02x}")).collect::<String>()))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Bytes>, D::Error> {
        let decode =
            |s: &String| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>();
        let list = Vec::<String>::deserialize(d)?;
        list.iter().map(|s| decode(s).map(Bytes::from).ok_or_else(|| serde::de::Error::custom("not hex"))).collect()
    }
}

/// A 26.3 item's name, by protocol id.
pub fn item_name(id: i32) -> Option<&'static str> {
    static TABLE: OnceLock<Vec<&'static str>> = OnceLock::new();
    let table = TABLE.get_or_init(|| include_str!("items-26.3.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect());
    table.get(usize::try_from(id).ok()?).copied()
}

/// The item and count of a raw item stack; `None` for an empty slot.
pub fn stack(slot: &[u8]) -> Option<(i32, i32)> {
    let mut r = Reader::new(slot);
    let count = r.varint().ok().filter(|&n| n > 0)?;
    Some((r.varint().ok()?, count))
}

/// What a set of slots holds in all: `[name, count]`, the most first.
pub fn contents(slots: &[Bytes]) -> Vec<(&'static str, i64)> {
    totals(slots.iter().filter_map(|s| stack(s)).map(|(item, count)| (item, i64::from(count))))
}

fn totals(stacks: impl Iterator<Item = (i32, i64)>) -> Vec<(&'static str, i64)> {
    let mut totals: HashMap<&'static str, i64> = HashMap::new();
    for (item, count) in stacks {
        *totals.entry(item_name(item).unwrap_or("unknown")).or_default() += count;
    }
    let mut list: Vec<_> = totals.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    list
}

impl Container {
    /// Read a tap's `CONTAINER` frame. The world, the dimension it doesn't name and the feed are ours to add.
    pub fn from_frame(v: &Value, world: &str, dimension: &str, by: &str, subject: &str, now: u64) -> Option<Self> {
        let xyz = |v: &Value| -> Option<[i32; 3]> {
            let a = v.as_array().filter(|a| a.len() == 3)?;
            Some([i32::try_from(a[0].as_i64()?).ok()?, i32::try_from(a[1].as_i64()?).ok()?, i32::try_from(a[2].as_i64()?).ok()?])
        };
        let decode = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>();
        let slots: Vec<Bytes> =
            v["slots"].as_array()?.iter().map(|h| h.as_str().and_then(decode).map(Bytes::from)).collect::<Option<_>>()?;
        if slots.is_empty() || slots.len() > MAX_SLOTS || slots.iter().any(|s| s.is_empty() || s.len() > MAX_STACK_BYTES) {
            return None;
        }
        let block = v["block"].as_str()?.trim_start_matches("minecraft:");
        if block.is_empty() || block.len() > 64 {
            return None;
        }
        let dimension = match v["dim"].as_str() {
            Some(d) if d.contains(':') => spectators_archive::sanitize(d),
            Some(d) if !d.is_empty() => spectators_archive::sanitize(&format!("minecraft:{d}")),
            _ => dimension.to_string(),
        };
        let pair = |p: &Value| Some((i32::try_from(p.get(0)?.as_i64()?).ok()?, p.get(1)?.as_i64().filter(|&n| n > 0)?));
        let packed = v["packed"].as_array().map(|l| l.iter().take(MAX_PACKED).filter_map(pair).collect()).unwrap_or_default();
        Some(Container {
            world: world.to_string(),
            dimension,
            at: xyz(&v["at"])?,
            also: xyz(&v["also"]),
            block: block.to_string(),
            owner: (block == "ender_chest").then(|| subject.to_string()),
            title: v["title"].as_str().map(|t| t.chars().take(80).collect::<String>()).filter(|t| !t.is_empty()),
            menu: i32::try_from(v["menu"].as_i64()?).ok()?,
            size: usize::try_from(v["size"].as_u64()?).ok().filter(|&n| n >= slots.len() && n <= MAX_SLOTS + OWN_SLOTS)?,
            slots,
            packed,
            // a tap can't have seen it in the future
            seen: v["t"].as_u64().unwrap_or(now).min(now),
            by: by.to_string(),
        })
    }
    /// What the web map is told.
    pub fn json(&self) -> Value {
        json!({
            "dimension": self.dimension,
            "x": self.at[0], "y": self.at[1], "z": self.at[2],
            "also": self.also,
            "block": self.block,
            "owner": self.owner,
            "title": self.title,
            "seen": self.seen / 1000,
            "by": self.by,
            "slots": self.slots.len(),
            "used": self.slots.iter().filter(|s| stack(s).is_some()).count(),
            "items": contents(&self.slots),
            "packed": totals(self.packed.iter().copied()),
        })
    }
    fn key(&self) -> Key {
        match &self.owner {
            Some(owner) => Key::Owner(self.world.clone(), owner.clone()),
            None => Key::Block(self.world.clone(), self.dimension.clone(), self.at),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Block(String, String, [i32; 3]),
    Owner(String, String),
}

#[derive(Default)]
struct State {
    list: HashMap<Key, Container>,
    /// The second half of each double chest, pointing at the half it is filed under.
    halves: HashMap<Key, Key>,
    dirty: bool,
}

impl State {
    fn filed(&self, world: &str, dimension: &str, at: [i32; 3]) -> Option<Key> {
        let key = Key::Block(world.to_string(), dimension.to_string(), at);
        match self.halves.get(&key) {
            Some(main) => Some(main.clone()),
            None => self.list.contains_key(&key).then_some(key),
        }
    }
    fn remove(&mut self, key: &Key) {
        if let Some(Container { world, dimension, also: Some(also), .. }) = self.list.remove(key) {
            self.halves.remove(&Key::Block(world, dimension, also));
        }
        self.dirty = true;
    }
    fn insert(&mut self, c: Container) {
        let key = c.key();
        if c.owner.is_none() {
            // whatever was filed at either of its blocks is the same box, or one that is gone
            for at in std::iter::once(c.at).chain(c.also) {
                if let Some(old) = self.filed(&c.world, &c.dimension, at) {
                    self.remove(&old);
                }
            }
            if let Some(also) = c.also {
                self.halves.insert(Key::Block(c.world.clone(), c.dimension.clone(), also), key.clone());
            }
        }
        self.list.insert(key, c);
        self.dirty = true;
    }
}

pub struct Containers {
    path: PathBuf,
    state: Mutex<State>,
    /// Counts the changes, so a listener can tell there was one.
    version: AtomicU64,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    containers: Vec<Container>,
}

impl Containers {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("containers.json");
        let mut state = State::default();
        match std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| Ok(serde_json::from_slice::<File>(&b)?)) {
            Ok(file) => file.containers.into_iter().for_each(|c| state.insert(c)),
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(e) => tracing::warn!("couldn't read {}: {e:#}; starting without the containers seen so far", path.display()),
        }
        state.dirty = false;
        Containers { path, state: Mutex::new(state), version: AtomicU64::new(0) }
    }
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }
    pub fn is_empty(&self) -> bool {
        self.state.lock().unwrap().list.is_empty()
    }
    /// File a sighting, unless a newer one of the same container is already here.
    pub fn record(&self, c: Container) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.list.get(&c.key()).is_some_and(|old| old.seen > c.seen) {
            return false;
        }
        state.insert(c);
        self.version.fetch_add(1, Ordering::Relaxed);
        true
    }
    /// The container at a block (either half of a double chest).
    pub fn at(&self, world: &str, dimension: &str, at: [i32; 3]) -> Option<Container> {
        let state = self.state.lock().unwrap();
        state.filed(world, dimension, at).and_then(|key| state.list.get(&key).cloned())
    }
    /// A block changed. If a container was filed there and this is no longer that block, it is gone.
    pub fn block_changed(&self, world: &str, dimension: &str, at: [i32; 3], block: &str, time: u64) {
        let mut state = self.state.lock().unwrap();
        if state.list.is_empty() {
            return;
        }
        let Some(key) = state.filed(world, dimension, at) else { return };
        // a replayed update from before the sighting says nothing about it
        if state.list.get(&key).is_some_and(|c| c.block != block && time > c.seen) {
            state.remove(&key);
            self.version.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// Everything seen in a world, the newest first.
    pub fn of(&self, world: &str) -> Vec<Container> {
        let mut list: Vec<_> = self.state.lock().unwrap().list.values().filter(|c| c.world == world).cloned().collect();
        list.sort_by(|a, b| b.seen.cmp(&a.seen).then(a.at.cmp(&b.at)));
        list
    }
    /// Write the file if anything changed since the last time.
    pub fn save(&self) {
        let file = {
            let mut state = self.state.lock().unwrap();
            if !std::mem::take(&mut state.dirty) {
                return;
            }
            let mut containers: Vec<_> = state.list.values().cloned().collect();
            containers.sort_by(|a, b| (&a.world, &a.dimension, a.at, &a.owner).cmp(&(&b.world, &b.dimension, b.at, &b.owner)));
            File { version: 1, containers }
        };
        let tmp = self.path.with_extension("json.tmp");
        let written = serde_json::to_vec(&file)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = written {
            tracing::warn!("couldn't save {}: {e}", self.path.display());
            self.state.lock().unwrap().dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack_of(item: i32, count: i32) -> Bytes {
        crate::protocol::packets::item_stack(item, count)
    }
    fn chest(at: [i32; 3], seen: u64, slots: Vec<Bytes>) -> Container {
        let size = slots.len() + OWN_SLOTS;
        Container {
            world: "w".into(),
            dimension: "overworld".into(),
            at,
            also: None,
            block: "chest".into(),
            owner: None,
            title: None,
            menu: 2,
            size,
            slots,
            packed: vec![],
            seen,
            by: "bot-a".into(),
        }
    }

    #[test]
    fn a_frame_becomes_a_container_and_nonsense_does_not() {
        let hex = |b: &Bytes| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let frame = json!({"t": 5000, "at": [1, 64, -3], "also": [2, 64, -3], "block": "minecraft:chest", "dim": "the_nether", "menu": 5, "size": 38, "title": "Large Chest",
            "slots": [hex(&stack_of(1, 64)), "00"], "packed": [[2, 300], [1, 12], ["x", 1], [3, 0]]});
        let c = Container::from_frame(&frame, "w", "minecraft_overworld", "bot-a", "bot-a", 9000).expect("a container");
        assert_eq!(
            (c.at, c.also, c.block.as_str(), c.dimension.as_str(), c.seen),
            ([1, 64, -3], Some([2, 64, -3]), "chest", "minecraft_the_nether", 5000)
        );
        assert_eq!(contents(&c.slots), [("stone", 64)]);
        assert_eq!(c.json()["packed"], json!([["granite", 300], ["stone", 12]]), "what the tap found inside packed boxes");
        assert_eq!(c.owner, None);

        let mut ender = frame.clone();
        ender["block"] = json!("ender_chest");
        ender["t"] = json!(99_000); // a clock ahead of ours
        let c = Container::from_frame(&ender, "w", "minecraft_overworld", "bot-a", "Subject", 9000).expect("an ender chest");
        assert_eq!((c.owner.as_deref(), c.seen), (Some("Subject"), 9000));

        for (field, bad) in
            [("slots", json!([])), ("slots", json!(["zz"])), ("at", json!([1, 2])), ("size", json!(1)), ("block", json!(""))]
        {
            let mut f = frame.clone();
            f[field] = bad;
            assert!(Container::from_frame(&f, "w", "d", "bot-a", "bot-a", 9000).is_none(), "{field}");
        }
    }

    #[test]
    fn the_newest_sighting_wins_and_a_double_chest_is_one_container() {
        let dir = tempfile::tempdir().unwrap();
        let all = Containers::load(dir.path());
        assert!(all.record(chest([0, 64, 0], 2000, vec![stack_of(1, 3)])));
        assert!(!all.record(Container { by: "bot-b".into(), ..chest([0, 64, 0], 1000, vec![stack_of(1, 9)]) }), "an older look loses");
        assert_eq!(all.at("w", "overworld", [0, 64, 0]).unwrap().by, "bot-a");

        // someone put a second chest next to it: the pair is filed once, under the half that was opened
        let double = Container { also: Some([0, 64, 0]), ..chest([1, 64, 0], 3000, vec![stack_of(2, 1); 54]) };
        assert!(all.record(double.clone()));
        assert_eq!(all.of("w").len(), 1);
        assert_eq!(all.at("w", "overworld", [0, 64, 0]), Some(double.clone()));
        assert_eq!(all.at("w", "overworld", [1, 64, 0]), Some(double));
        assert_eq!(all.at("w", "nether", [1, 64, 0]), None);
        assert_eq!(all.of("another world"), []);
    }

    #[test]
    fn a_container_is_forgotten_when_its_block_becomes_something_else() {
        let dir = tempfile::tempdir().unwrap();
        let all = Containers::load(dir.path());
        all.record(Container { also: Some([1, 64, 0]), ..chest([0, 64, 0], 5000, vec![stack_of(1, 1)]) });
        all.block_changed("w", "overworld", [0, 64, 0], "chest", 6000); // its lid, or water
        all.block_changed("w", "overworld", [1, 64, 0], "air", 4000); // replayed from before it was seen
        assert_eq!(all.of("w").len(), 1);
        all.block_changed("w", "overworld", [1, 64, 0], "air", 6000);
        assert_eq!(all.of("w"), []);
        assert_eq!(all.at("w", "overworld", [0, 64, 0]), None);
    }

    #[test]
    fn what_was_seen_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let all = Containers::load(dir.path());
        let ender =
            Container { owner: Some("Subject".into()), block: "ender_chest".into(), ..chest([5, 70, 5], 1000, vec![stack_of(3, 2)]) };
        all.record(chest([0, 64, 0], 2000, vec![stack_of(1, 3), Bytes::from_static(&[0])]));
        all.record(Container { also: Some([9, 64, 1]), ..chest([9, 64, 0], 2500, vec![stack_of(1, 1)]) });
        all.record(ender.clone());
        // the same player's ender chest, opened somewhere else, is the same chest
        all.record(Container { at: [80, 70, 5], seen: 3000, ..ender });
        all.save();
        let again = Containers::load(dir.path());
        assert_eq!(again.of("w"), all.of("w"));
        assert_eq!(again.of("w").len(), 3);
        assert!(again.at("w", "overworld", [9, 64, 1]).is_some(), "the halves are found again");
        again.save(); // nothing changed: nothing is written
        assert!(!dir.path().join("containers.json.tmp").exists());
    }
}
