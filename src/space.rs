//! Each space owns its simulation state and the stream observed by its viewers.

use crate::protocol::{
    ids::{data as D, entity_type, sound},
    packets::{self as pk, Data},
    Pkt,
};
use crate::session::Identity;
use crate::world::Pose;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tokio::sync::broadcast;

pub struct Space<S, E> {
    state: Mutex<S>,
    pub events: broadcast::Sender<E>,
}

impl<S, E: Clone> Space<S, E> {
    pub fn state(&self) -> std::sync::MutexGuard<'_, S> {
        self.state.lock().unwrap()
    }
    /// The state, for saving it on the way out: `None` if a task panicked while changing it.
    pub fn saved(&self) -> Option<std::sync::MutexGuard<'_, S>> {
        self.state.lock().ok()
    }
    pub fn new(state: S, capacity: usize) -> Self {
        Self { state: Mutex::new(state), events: broadcast::channel(capacity).0 }
    }
}

pub struct Player {
    who: Identity,
    pose: Pose,
}

impl Player {
    fn spawn(&self, game_mode: i32) -> [Pkt; 3] {
        let (p, who) = (self.pose, &self.who);
        [
            who.tab_entry(game_mode),
            pk::add_entity(who.entity_id, who.uuid, entity_type::PLAYER, p.x, p.y, p.z, p.pitch, p.yaw),
            pk::rotate_head(who.entity_id, p.yaw),
        ]
    }
}

/// Everyone in a space, and the game mode they appear in to each other
/// (adventure players on the island, translucent spectator heads in the world).
pub struct Players {
    game_mode: i32,
    list: BTreeMap<u64, Player>,
}

impl Players {
    pub fn new(game_mode: i32) -> Self {
        Self { game_mode, list: BTreeMap::new() }
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
}

/// A zero sender denotes a space-wide event visible to everyone.
#[derive(Clone)]
pub struct PlayerEvent {
    pub from: u64,
    pub packet: Pkt,
}
pub type PlayerSpace = Space<Players, PlayerEvent>;

pub enum Input {
    Move(Pose),
    Attack(i32),
    Swing,
    Crouch(bool),
}

impl PlayerSpace {
    pub fn has(&self, sid: u64) -> bool {
        self.state.lock().unwrap().list.contains_key(&sid)
    }
    pub fn emit(&self, from: u64, packet: Pkt) {
        let _ = self.events.send(PlayerEvent { from, packet });
    }
    /// Join, announcing yourself; returns the packets showing everyone already here.
    pub fn enter(&self, sid: u64, who: &Identity, pose: Pose) -> (Vec<Pkt>, broadcast::Receiver<PlayerEvent>) {
        let mut players = self.state.lock().unwrap();
        let mode = players.game_mode;
        let snapshot = players.list.values().flat_map(|p| p.spawn(mode)).collect();
        let player = Player { who: who.clone(), pose };
        for packet in player.spawn(mode) {
            self.emit(sid, packet);
        }
        players.list.insert(sid, player);
        (snapshot, self.events.subscribe())
    }
    /// Everyone but `sid`, again (after the viewer's client dropped its entities).
    pub fn others(&self, sid: u64) -> Vec<Pkt> {
        let players = self.state.lock().unwrap();
        players.list.iter().filter(|(&id, _)| id != sid).flat_map(|(_, p)| p.spawn(players.game_mode)).collect()
    }
    pub fn leave(&self, sid: u64) {
        if let Some(player) = self.state.lock().unwrap().list.remove(&sid) {
            self.emit(sid, pk::remove_entities(&[player.who.entity_id]));
            self.emit(sid, pk::player_info_remove(&[player.who.uuid]));
        }
    }
    pub fn input(&self, sid: u64, input: Input) {
        let mut players = self.state.lock().unwrap();
        let Some(player) = players.list.get_mut(&sid) else { return };
        let id = player.who.entity_id;
        match input {
            Input::Move(p) => {
                player.pose = p;
                self.emit(sid, p.teleport(id));
                self.emit(sid, pk::rotate_head(id, p.yaw));
            }
            Input::Attack(target) => {
                if let Some(t) = players.list.values().find(|p| p.who.entity_id == target) {
                    self.emit(0, pk::hurt_animation(target, 0.0));
                    self.emit(0, t.pose.sound(sound::NOTE_BELL, 0.6, 1.6));
                }
            }
            Input::Swing => self.emit(sid, pk::animate(id, 0)),
            Input::Crouch(on) => {
                let (flags, pose) = if on { (2, D::POSE_CROUCHING) } else { (0, D::POSE_STANDING) };
                self.emit(sid, pk::entity_data(id, &[(D::SHARED_FLAGS, Data::Byte(flags)), (D::POSE, Data::Pose(pose))]));
            }
        }
    }
}
