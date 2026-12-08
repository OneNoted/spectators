//! What the feeds see right now, for the web map: other players and the creatures around each
//! subject, merged across the feeds of a world. A player who leaves every feed's view stays where
//! they were last seen, for a day.

use super::dir;
use crate::hub::Hub;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// How long a player who left view stays on the map, and how many of them.
const REMEMBERED_FOR: u32 = 24 * 3600;
const REMEMBERED: usize = 256;
/// Nothing in a world is farther from its middle than this (the world border's limit).
const WORLD_EDGE: f64 = 30_000_000.0;

/// An entity type's name and the class the map draws it as (`None`: never drawn), by protocol id.
fn kind(id: i32) -> Option<(&'static str, &'static str)> {
    static TABLE: OnceLock<Vec<(&'static str, Option<&'static str>)>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let rows = include_str!("entity-types-26.3.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty());
        rows.map(|row| {
            let (name, class) = row.split_once(' ').expect("an entity type and its class");
            (name, (class != "-").then_some(class))
        })
        .collect()
    });
    let &(name, class) = table.get(usize::try_from(id).ok()?)?;
    Some((name, class?))
}

/// A profile id as it is written: `8-4-4-4-12` hex digits.
pub fn dashed(uuid: u128) -> String {
    let h = format!("{uuid:032x}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// One entity on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// A player's profile id, for their head; creatures and things have none worth telling.
    pub uuid: Option<u128>,
    pub world: Arc<str>,
    pub dimension: Arc<str>,
    pub kind: &'static str,
    pub class: &'static str,
    pub name: Option<String>,
    pub at: [f64; 3],
    /// The feed that sees it (the first, if several do).
    pub by: Arc<str>,
    /// When it left every feed's view (unix seconds); `None` while one still sees it.
    pub left: Option<u32>,
}
/// Who an entity is: its id only means something within its world.
pub type Who = (Arc<str>, u128);
pub type Scene = HashMap<Who, Seen>;

/// What one feed sees, taken under its world lock.
pub struct View {
    pub feed: Arc<str>,
    pub world: Arc<str>,
    pub dimension: Arc<str>,
    pub sightings: Vec<crate::world::Sighting>,
}

/// Builds the scene once a second, remembering the players who have left it.
#[derive(Default)]
pub struct Tracker {
    players: Scene,
    absent: Scene,
}

impl Tracker {
    pub fn scene(&mut self, hub: &Hub, now: u32) -> Scene {
        // A feed's own subject is drawn as that feed's arrow, also where another feed of its
        // world sees it as a player.
        let (mut views, mut subjects) = (Vec::new(), HashSet::new());
        for feed in &hub.feeds {
            let (label, subject) = (feed.label(), feed.subject_uuid()); // these take the world lock themselves
            let w = feed.world.state();
            let Some(world) = w.terrain.world().cloned() else { continue };
            subjects.extend(subject.map(|uuid| (world.clone(), uuid)));
            if w.ready {
                views.push(View { feed: label.into(), world, dimension: dir(&w.dimension).into(), sightings: w.sightings() });
            }
        }
        self.settle(views, &subjects, now)
    }

    fn settle(&mut self, views: Vec<View>, subjects: &HashSet<Who>, now: u32) -> Scene {
        let mut scene = Scene::new();
        for view in views {
            for s in view.sightings {
                let Some((kind, class)) = kind(s.kind) else { continue };
                // a place outside the world is a packet read wrong, not somewhere to draw
                if !s.at.iter().all(|v| v.is_finite() && v.abs() <= WORLD_EDGE) {
                    continue;
                }
                let who = (view.world.clone(), s.uuid);
                if subjects.contains(&who) {
                    continue;
                }
                scene.entry(who).or_insert_with(|| Seen {
                    uuid: (class == "player").then_some(s.uuid),
                    world: view.world.clone(),
                    dimension: view.dimension.clone(),
                    kind,
                    class,
                    name: s.name,
                    at: s.at,
                    by: view.feed.clone(),
                    left: None,
                });
            }
        }
        for (who, mut player) in std::mem::take(&mut self.players) {
            if !scene.contains_key(&who) {
                player.left = Some(now);
                self.absent.insert(who, player);
            }
        }
        // back in view, now a feed's own subject, or gone too long
        self.absent.retain(|who, p| {
            !scene.contains_key(who) && !subjects.contains(who) && p.left.is_some_and(|t| now.saturating_sub(t) < REMEMBERED_FOR)
        });
        if self.absent.len() > REMEMBERED {
            let mut oldest: Vec<_> = self.absent.iter().map(|(who, p)| (p.left, who.clone())).collect();
            oldest.sort_unstable();
            for (_, who) in oldest.iter().take(self.absent.len() - REMEMBERED) {
                self.absent.remove(who);
            }
        }
        self.players = scene.iter().filter(|(_, e)| e.class == "player").map(|(who, e)| (who.clone(), e.clone())).collect();
        scene.extend(self.absent.iter().map(|(who, p)| (who.clone(), p.clone())));
        scene
    }
}

/// Creatures that are everywhere and tell nobody anything: not worth remembering.
const AMBIENT: &[&str] = &["bat", "cod", "salmon", "tropical_fish", "pufferfish", "squid", "glow_squid", "tadpole"];
/// A herd is the animals of one kind within one square of this many blocks.
const HERD_CELL: f64 = 32.0;
/// How long a herd nobody has come back to is remembered, and how many are.
const HERDS_FOR: u32 = 14 * 24 * 3600;
const HERDS: usize = 4000;
/// A subject this close to where a herd was would see it if it were still there.
const IN_SIGHT: f64 = 24.0;

/// Which herd: world, dimension, kind, and the square it is in.
type HerdKey = (String, String, String, i32, i32);

/// Animals of one kind seen together: where (their middle), how many, and when last (unix seconds).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Herd {
    pub world: String,
    pub dimension: String,
    pub kind: String,
    pub at: [f64; 3],
    pub count: u32,
    pub seen: u32,
}
/// Where the feeds last saw animals: villagers, golems and traders too, but no monsters and
/// nothing that swims or flutters everywhere. A subject only sees some fifty blocks around
/// itself, so this is how "where were the sheep" has an answer later. Kept on disk.
#[derive(Default)]
pub struct Herds {
    seen: HashMap<HerdKey, Herd>,
    path: Option<std::path::PathBuf>,
    changed: bool,
}
impl Herds {
    pub fn load(path: &std::path::Path) -> Self {
        let known: Vec<Herd> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let seen = known.into_iter().map(|h| (Self::key(&h), h)).collect();
        Herds { seen, path: Some(path.to_path_buf()), changed: false }
    }
    fn key(h: &Herd) -> HerdKey {
        let cell = |v: f64| (v / HERD_CELL).floor() as i32;
        (h.world.clone(), h.dimension.clone(), h.kind.clone(), cell(h.at[0]), cell(h.at[2]))
    }
    /// Take in what is seen now. `watchers` are the subjects (world, dimension, x, z): a herd one
    /// of them stands close to and no longer sees has moved on, and is forgotten.
    pub fn note(&mut self, scene: &Scene, watchers: &[(Arc<str>, Arc<str>, f64, f64)], now: u32) {
        let mut groups: HashMap<HerdKey, (f64, f64, f64, u32)> = HashMap::new();
        for e in scene.values().filter(|e| e.left.is_none() && e.class == "creature" && !AMBIENT.contains(&e.kind)) {
            let h = Herd {
                world: e.world.to_string(),
                dimension: e.dimension.to_string(),
                kind: e.kind.to_string(),
                at: e.at,
                count: 1,
                seen: now,
            };
            let g = groups.entry(Self::key(&h)).or_default();
            *g = (g.0 + e.at[0], g.1 + e.at[1], g.2 + e.at[2], g.3 + 1);
        }
        let before = self.seen.len();
        self.seen.retain(|key, h| {
            let gone = !groups.contains_key(key)
                && watchers.iter().any(|(w, d, x, z)| **w == h.world && **d == h.dimension && (x - h.at[0]).hypot(z - h.at[2]) < IN_SIGHT);
            !gone && now.saturating_sub(h.seen) < HERDS_FOR
        });
        self.changed |= self.seen.len() != before || !groups.is_empty();
        for (key, (x, y, z, n)) in groups {
            let f = f64::from(n);
            let round = |v: f64| (v / f * 10.0).round() / 10.0;
            let herd = Herd {
                world: key.0.clone(),
                dimension: key.1.clone(),
                kind: key.2.clone(),
                at: [round(x), round(y), round(z)],
                count: n,
                seen: now,
            };
            self.seen.insert(key, herd);
        }
        if self.seen.len() > HERDS {
            let mut oldest: Vec<_> = self.seen.iter().map(|(k, h)| (h.seen, k.clone())).collect();
            oldest.sort_unstable();
            for (_, key) in oldest.iter().take(self.seen.len() - HERDS) {
                self.seen.remove(key);
            }
        }
    }
    /// The herds of a world, the most recently seen first.
    pub fn of(&self, world: &str) -> Vec<Herd> {
        let mut list: Vec<_> = self.seen.values().filter(|h| h.world == world).cloned().collect();
        list.sort_by(|a, b| b.seen.cmp(&a.seen).then_with(|| a.kind.cmp(&b.kind)));
        list
    }
    /// Write them down if anything changed since the last time.
    pub fn save(&mut self) {
        let Some(path) = self.path.as_ref().filter(|_| self.changed) else { return };
        self.changed = false;
        let all: Vec<_> = self.seen.values().collect();
        let tmp = path.with_extension("tmp");
        let written = serde_json::to_vec(&all)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = written {
            tracing::warn!("couldn't save where the animals were seen: {e}");
        }
    }
}

/// What one map viewer has been told, so each `entities` event only carries what changed: new
/// entities in full (and again, under the same id, when anything but their place changes), moves
/// as `[id, x, y, z]`, and the ids of those that are gone. Positions go out in tenths of a block,
/// and something that hasn't moved that far isn't mentioned.
#[derive(Default)]
pub struct Told {
    /// The viewer's id for each entity, where it was told it is, and everything else it was told.
    known: HashMap<Who, (u32, [i64; 3], Seen)>,
    next: u32,
}

impl Told {
    pub fn delta(&mut self, scene: &Scene) -> Option<Value> {
        let tenths = |at: [f64; 3]| at.map(|v| (v * 10.0).round() as i64);
        let blocks = |at: [i64; 3]| at.map(|v| v as f64 / 10.0);
        let (mut add, mut moved, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        self.known.retain(|who, (id, ..)| {
            let stays = scene.contains_key(who);
            if !stays {
                gone.push(*id);
            }
            stays
        });
        for (who, e) in scene {
            let at = tenths(e.at);
            let [x, y, z] = blocks(at);
            let card = Seen { at: [0.0; 3], ..e.clone() };
            match self.known.get_mut(who) {
                Some((id, was, told)) if *told == card => {
                    if *was != at {
                        *was = at;
                        moved.push(json!([id, x, y, z]));
                    }
                }
                known => {
                    // new to this viewer, or something about it changed (it left view, crossed into
                    // another dimension, got its name): (re)introduce it under its id
                    let id = known.map_or(self.next, |(id, ..)| *id);
                    self.next = self.next.max(id + 1);
                    self.known.insert(who.clone(), (id, at, card));
                    add.push(json!({
                        "id": id, "uuid": e.uuid.map(dashed), "world": &*e.world, "dimension": &*e.dimension, "kind": e.kind, "class": e.class,
                        "name": e.name, "x": x, "y": y, "z": z, "by": &*e.by, "left": e.left,
                    }));
                }
            }
        }
        (!add.is_empty() || !moved.is_empty() || !gone.is_empty()).then(|| json!({"add": add, "move": moved, "gone": gone}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ids::entity_type;
    use crate::world::Sighting;

    const ZOMBIE: i32 = 154;
    const WORLD: &str = "00000000000000aa";
    fn view(feed: &str, sightings: Vec<Sighting>) -> View {
        View { feed: feed.into(), world: WORLD.into(), dimension: "minecraft_overworld".into(), sightings }
    }
    fn who(uuid: u128) -> Who {
        (WORLD.into(), uuid)
    }
    fn nobody() -> HashSet<Who> {
        HashSet::new()
    }
    fn player(uuid: u128, x: f64) -> Sighting {
        Sighting { uuid, kind: entity_type::PLAYER, name: Some(format!("player-{uuid}")), at: [x, 64.0, 0.0] }
    }

    #[test]
    fn players_are_told_with_their_profile_id_and_nothing_else_is() {
        assert_eq!(dashed(0x069a79f4_44e9_4726_a5be_fca90e38aaf5), "069a79f4-44e9-4726-a5be-fca90e38aaf5");
        let mut t = Tracker::default();
        let zombie = Sighting { uuid: 9, kind: ZOMBIE, name: None, at: [0.0; 3] };
        let scene = t.settle(vec![view("bot-a", vec![player(3, 7.0), zombie])], &nobody(), 100);
        assert_eq!((scene[&who(3)].uuid, scene[&who(9)].uuid), (Some(3), None));
        let told = Told::default().delta(&scene).unwrap();
        let ids: Vec<_> = told["add"].as_array().unwrap().iter().filter_map(|e| e["uuid"].as_str()).collect();
        assert_eq!(ids, ["00000000-0000-0000-0000-000000000003"]);
    }

    #[test]
    fn animals_are_remembered_where_they_were_last_seen() {
        const SHEEP: i32 = 114;
        assert_eq!(kind(SHEEP).map(|k| k.0), Some("sheep"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herds.json");
        let mut herds = Herds::load(&path);
        let mut t = Tracker::default();
        let sheep = |uuid: u128, x: f64| Sighting { uuid, kind: SHEEP, name: None, at: [x, 64.0, 8.0] };
        let zombie = Sighting { uuid: 9, kind: ZOMBIE, name: None, at: [100.0, 64.0, 8.0] };
        // three sheep in one place, one far off, a zombie and a player
        let scene = t.settle(
            vec![view("bot-a", vec![sheep(1, 100.0), sheep(2, 102.0), sheep(3, 104.0), sheep(4, 300.0), zombie, player(5, 0.0)])],
            &nobody(),
            100,
        );
        let near = |x: f64| vec![(Arc::<str>::from(WORLD), Arc::<str>::from("minecraft_overworld"), x, 8.0)];
        herds.note(&scene, &near(90.0), 100);
        let list = herds.of(WORLD);
        assert_eq!(list.len(), 2, "sheep only: no monsters, no players");
        assert!(list.iter().any(|h| h.count == 3 && h.at[0] == 102.0) && list.iter().any(|h| h.count == 1 && h.at[0] == 300.0));

        // the subject walks off: nothing is seen, and both herds are remembered as of then
        let empty = t.settle(vec![view("bot-a", vec![])], &nobody(), 500);
        herds.note(&empty, &near(1000.0), 500);
        assert!(herds.of(WORLD).iter().all(|h| h.seen == 100) && herds.of(WORLD).len() == 2);
        // it comes back to where the three were and they are gone: that one is forgotten
        herds.note(&empty, &near(100.0), 900);
        assert_eq!(herds.of(WORLD).iter().map(|h| h.at[0]).collect::<Vec<_>>(), [300.0]);
        // and it survives a restart
        herds.save();
        assert_eq!(Herds::load(&path).of(WORLD), herds.of(WORLD));
        assert!(Herds::load(&path).of("00000000000000bb").is_empty());
    }

    #[test]
    fn the_type_table_follows_the_protocol_ids() {
        assert_eq!(kind(entity_type::PLAYER), Some(("player", "player")));
        assert_eq!(kind(ZOMBIE), Some(("zombie", "monster")));
        assert_eq!(kind(entity_type::TEXT_DISPLAY), None, "displays are never drawn");
        assert_eq!((kind(-1), kind(100_000)), (None, None));
    }

    #[test]
    fn feeds_of_a_world_share_one_scene_without_their_own_subjects() {
        let mut t = Tracker::default();
        let zombie = Sighting { uuid: 9, kind: ZOMBIE, name: None, at: [1.0, 64.0, 2.0] };
        let display = Sighting { uuid: 8, kind: entity_type::TEXT_DISPLAY, name: None, at: [0.0; 3] };
        // bot-a sees bot-b (uuid 2) and a visitor; bot-b sees the same visitor and a zombie
        let a = view("bot-a", vec![player(2, 5.0), player(3, 7.0), display]);
        let b = view("bot-b", vec![player(3, 7.5), zombie]);
        let scene = t.settle(vec![a, b], &[who(1), who(2)].into(), 100);
        let mut seen: Vec<_> = scene.iter().map(|((_, uuid), e)| (*uuid, e.kind, &*e.by)).collect();
        seen.sort_unstable();
        assert_eq!(seen, [(3, "player", "bot-a"), (9, "zombie", "bot-b")]);
    }

    #[test]
    fn what_is_nowhere_in_the_world_is_not_on_the_map() {
        let mut t = Tracker::default();
        let lost = [f64::INFINITY, f64::NAN, -9.3e18, 3.1e7].map(|x| player(x.to_bits() as u128, x));
        let scene = t.settle(vec![view("bot-a", lost.into_iter().chain([player(1, 7.0)]).collect())], &nobody(), 100);
        assert_eq!(scene.keys().map(|(_, uuid)| *uuid).collect::<Vec<_>>(), [1]);
        assert!(t.settle(vec![view("bot-a", vec![])], &nobody(), 101).len() == 1, "and it isn't remembered as someone who left");
    }

    #[test]
    fn worlds_are_kept_apart() {
        // two servers, and the same account on both: once as a visitor, once as that feed's subject
        let mut t = Tracker::default();
        let elsewhere = View { world: "00000000000000bb".into(), ..view("bot-b", vec![player(1, 5.0), player(3, 2.0)]) };
        let scene = t.settle(vec![view("bot-a", vec![player(3, 7.0)]), elsewhere], &[who(1)].into(), 100);
        assert_eq!(scene.len(), 3, "bot-a's subject is only left out of its own world");
        assert_eq!(scene[&who(3)].at[0], 7.0);
        assert_eq!(scene[&("00000000000000bb".into(), 3)].at[0], 2.0);
    }

    #[test]
    fn a_player_who_leaves_view_stays_where_they_were_last_seen() {
        let mut t = Tracker::default();
        let zombie = Sighting { uuid: 9, kind: ZOMBIE, name: None, at: [0.0; 3] };
        t.settle(vec![view("bot-a", vec![player(3, 7.0), zombie])], &nobody(), 100);
        let scene = t.settle(vec![view("bot-a", vec![])], &nobody(), 160);
        assert_eq!(scene.len(), 1, "creatures are simply gone");
        assert_eq!((scene[&who(3)].left, scene[&who(3)].at[0]), (Some(160), 7.0));
        assert_eq!(t.settle(vec![], &nobody(), 200)[&who(3)].left, Some(160), "also after the feed itself went away");
        // back in view: live again, and no longer remembered
        let scene = t.settle(vec![view("bot-a", vec![player(3, 9.0)])], &nobody(), 220);
        assert_eq!((scene[&who(3)].left, scene[&who(3)].at[0]), (None, 9.0));
        t.settle(vec![], &nobody(), 230);
        assert!(t.settle(vec![], &nobody(), 230 + REMEMBERED_FOR).is_empty(), "a day later they are forgotten");

        // someone remembered who turns out to be a feed's own subject is that feed's arrow from then on
        t.settle(vec![view("bot-a", vec![player(4, 1.0)])], &nobody(), 300);
        assert_eq!(t.settle(vec![], &nobody(), 310).len(), 1);
        assert!(t.settle(vec![], &[who(4)].into(), 320).is_empty());
    }

    #[test]
    fn a_viewer_hears_only_what_changed() {
        let mut t = Tracker::default();
        let mut told = Told::default();
        let scene = t.settle(vec![view("bot-a", vec![player(3, 7.0)])], &nobody(), 100);
        let first = told.delta(&scene).unwrap();
        assert_eq!(first["add"][0]["name"], "player-3");
        assert_eq!((first["add"][0]["x"].as_f64(), first["add"][0]["left"].as_u64()), (Some(7.0), None));
        let id = first["add"][0]["id"].clone();
        assert_eq!(told.delta(&scene), None, "nothing new");

        let scene = t.settle(vec![view("bot-a", vec![player(3, 7.04)])], &nobody(), 101);
        assert_eq!(told.delta(&scene), None, "less than a tenth of a block");
        let scene = t.settle(vec![view("bot-a", vec![player(3, 8.26)])], &nobody(), 102);
        assert_eq!(told.delta(&scene).unwrap(), json!({"add": [], "move": [[id, 8.3, 64.0, 0.0]], "gone": []}));

        // out of view: introduced again under the same id, as last seen
        let scene = t.settle(vec![view("bot-a", vec![])], &nobody(), 103);
        let left = told.delta(&scene).unwrap();
        assert_eq!((&left["add"][0]["id"], left["add"][0]["left"].as_u64()), (&id, Some(103)));
        assert_eq!(told.delta(&Scene::new()).unwrap(), json!({"add": [], "move": [], "gone": [id]}));
    }

    #[test]
    fn a_viewer_hears_when_more_than_the_place_changes() {
        let mut t = Tracker::default();
        let mut told = Told::default();
        let unnamed = Sighting { name: None, ..player(3, 7.0) };
        let first = told.delta(&t.settle(vec![view("bot-a", vec![unnamed])], &nobody(), 100)).unwrap();
        let id = first["add"][0]["id"].clone();
        // the tab list catches up with the entity
        let named = told.delta(&t.settle(vec![view("bot-a", vec![player(3, 7.0)])], &nobody(), 101)).unwrap();
        assert_eq!((&named["add"][0]["id"], &named["add"][0]["name"]), (&id, &json!("player-3")));
        // another feed sees them now, in another dimension, at the same coordinates
        let nether = View { dimension: "minecraft_the_nether".into(), ..view("bot-b", vec![player(3, 7.0)]) };
        let moved = told.delta(&t.settle(vec![nether], &nobody(), 102)).unwrap();
        let again = &moved["add"][0];
        assert_eq!((&again["id"], &again["dimension"], &again["by"]), (&id, &json!("minecraft_the_nether"), &json!("bot-b")));
        assert_eq!(moved["move"], json!([]));
    }
}
