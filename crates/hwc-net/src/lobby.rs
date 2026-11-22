//! The game being set up before it starts: the host's name for it, the map and options, and
//! the slots the players take (humans as they join, computer players the host adds). The host
//! keeps the state and sends it to every client whenever it changes.

use serde::{Deserialize, Serialize};

use hwc_formats::multiplayer::GameOptions;
use hwc_sim::skirmish::{GameSetup, PlayerSetup};
use hwc_sim::statics::ShipRace;

/// Who a slot is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotKind {
    Open,
    Closed,
    Human { client: u32, name: String },
    Computer,
}

/// One seat of the game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub kind: SlotKind,
    pub race: ShipRace,
    pub ready: bool,
}

/// A client's change to its own slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LobbyRequest {
    Race(ShipRace),
    Ready(bool),
}

/// A saved game started again: its description and its seats (race, computer) in player
/// order. The seats are fixed: humans take the human ones in order, the host the first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub description: String,
    pub players: Vec<(ShipRace, bool)>,
}

/// The game being set up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyState {
    pub name: String,
    pub map: String,
    pub options: GameOptions,
    pub slots: Vec<Slot>,
    /// A saved game started again, if this is one.
    pub resume: Option<Resume>,
}

impl LobbyState {
    /// A new game hosted by `host_name` (client 0), in the first of `max_players` slots.
    pub fn new(name: &str, host_name: &str, map: &str, max_players: usize, options: GameOptions) -> Self {
        let mut slots: Vec<Slot> = (0..max_players.max(2)).map(|_| Slot { kind: SlotKind::Open, race: ShipRace::Somtaaw, ready: false }).collect();
        slots[0].kind = SlotKind::Human { client: 0, name: host_name.to_string() };
        LobbyState { name: name.to_string(), map: map.to_string(), options, slots, resume: None }
    }

    /// The seats of a saved game: as many slots as it had players, its races, its computer
    /// players; the host keeps the first seat. Humans are seated before computer players, as
    /// the game was.
    pub fn set_resume(&mut self, r: Resume) {
        let host = self.slots.first().map(|s| s.kind.clone()).unwrap_or(SlotKind::Open);
        self.slots = r
            .players
            .iter()
            .enumerate()
            .map(|(i, &(race, cpu))| match (i, cpu) {
                (0, _) => Slot { kind: host.clone(), race, ready: false },
                (_, true) => Slot { kind: SlotKind::Computer, race, ready: true },
                _ => Slot { kind: SlotKind::Open, race, ready: false },
            })
            .collect();
        self.resume = Some(r);
    }

    /// The race a saved game fixes for a slot.
    fn resume_race(&self, i: usize) -> Option<ShipRace> {
        self.resume.as_ref().and_then(|r| r.players.get(i)).map(|p| p.0)
    }

    /// A client takes the first open slot; `None` when the game is full.
    pub fn join(&mut self, client: u32, name: &str) -> Option<usize> {
        let i = self.slots.iter().position(|s| s.kind == SlotKind::Open)?;
        let race = self.resume_race(i).unwrap_or(ShipRace::Somtaaw);
        self.slots[i] = Slot { kind: SlotKind::Human { client, name: name.to_string() }, race, ready: false };
        Some(i)
    }

    /// The client's slot opens again.
    pub fn leave(&mut self, client: u32) {
        for i in 0..self.slots.len() {
            if matches!(&self.slots[i].kind, SlotKind::Human { client: c, .. } if *c == client) {
                let race = self.resume_race(i).unwrap_or(ShipRace::Somtaaw);
                self.slots[i] = Slot { kind: SlotKind::Open, race, ready: false };
            }
        }
    }

    pub fn slot_of(&self, client: u32) -> Option<usize> {
        self.slots.iter().position(|s| matches!(&s.kind, SlotKind::Human { client: c, .. } if *c == client))
    }

    /// A client's request for its own slot.
    pub fn request(&mut self, client: u32, r: &LobbyRequest) {
        let Some(i) = self.slot_of(client) else { return };
        match r {
            LobbyRequest::Race(race) if self.resume.is_none() && matches!(race, ShipRace::Somtaaw | ShipRace::Beast) => self.slots[i].race = *race,
            LobbyRequest::Ready(v) => self.slots[i].ready = *v,
            _ => {}
        }
    }

    /// The host sets a slot that is not a human's: open, closed or a computer player.
    pub fn set_slot(&mut self, i: usize, kind: SlotKind, race: ShipRace) {
        let resuming = self.resume.is_some();
        let Some(s) = self.slots.get_mut(i) else { return };
        if resuming || matches!(s.kind, SlotKind::Human { .. }) || matches!(kind, SlotKind::Human { .. }) {
            return;
        }
        *s = Slot { kind, race, ready: true };
    }

    pub fn humans(&self) -> usize {
        self.slots.iter().filter(|s| matches!(s.kind, SlotKind::Human { .. })).count()
    }

    pub fn players(&self) -> usize {
        self.slots.iter().filter(|s| matches!(s.kind, SlotKind::Human { .. } | SlotKind::Computer)).count()
    }

    /// The seats in player order: the humans first, then the computer players, as the
    /// original seats them.
    pub fn seating(&self) -> Vec<usize> {
        let humans = (0..self.slots.len()).filter(|&i| matches!(self.slots[i].kind, SlotKind::Human { .. }));
        let cpus = (0..self.slots.len()).filter(|&i| self.slots[i].kind == SlotKind::Computer);
        humans.chain(cpus).collect()
    }

    /// Every human but the host is ready, and there are at least two players (a saved game:
    /// every seat taken).
    pub fn can_start(&self) -> bool {
        if self.resume.is_some() && self.slots.iter().any(|s| s.kind == SlotKind::Open) {
            return false;
        }
        self.players() >= 2 && self.slots.iter().all(|s| !matches!(&s.kind, SlotKind::Human { client, .. } if *client != 0) || s.ready)
    }

    /// The setup `client` plays, and the players' names in player order.
    pub fn setup(&self, seed: u32, client: u32) -> (GameSetup, Vec<String>) {
        let seats = self.seating();
        let players = seats.iter().map(|&i| PlayerSetup { race: self.slots[i].race, computer: self.slots[i].kind == SlotKind::Computer }).collect();
        let names = seats
            .iter()
            .map(|&i| match &self.slots[i].kind {
                SlotKind::Human { name, .. } => name.clone(),
                _ => format!("Computer {}", i + 1),
            })
            .collect();
        let local = self.slot_of(client).and_then(|s| seats.iter().position(|&x| x == s)).unwrap_or(0);
        let mut options = self.options.clone();
        options.num_computers = seats.iter().filter(|&&i| self.slots[i].kind == SlotKind::Computer).count() as u8;
        let setup = GameSetup { map: self.map.clone(), players, options, slots: None, seed, effects: true, local_player: local, network: true };
        (setup, names)
    }

    /// The client numbers of the human players, by player.
    pub fn clients_by_player(&self) -> Vec<Option<u32>> {
        self.seating()
            .iter()
            .map(|&i| match &self.slots[i].kind {
                SlotKind::Human { client, .. } => Some(*client),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved game started again fixes the seats: the races, the computer players, and the
    /// humans' seats taken in order; it starts only with every seat taken.
    #[test]
    fn a_saved_game_fixes_the_seats() {
        let mut l = LobbyState::new("g", "Host", "Saved", 3, GameOptions::default());
        l.set_resume(Resume { description: "Saved".into(), players: vec![(ShipRace::Beast, false), (ShipRace::Somtaaw, false), (ShipRace::Beast, true)] });
        assert_eq!(l.slots.len(), 3);
        assert_eq!(l.slots[0].race, ShipRace::Beast);
        assert_eq!(l.slots[2].kind, SlotKind::Computer);
        assert!(!l.can_start(), "a human seat is open");
        assert_eq!(l.join(5, "Guest"), Some(1));
        l.request(5, &LobbyRequest::Race(ShipRace::Beast));
        assert_eq!(l.slots[1].race, ShipRace::Somtaaw, "the race stays the saved one");
        l.request(5, &LobbyRequest::Ready(true));
        assert!(l.can_start());
        let (setup, _) = l.setup(1, 5);
        assert_eq!(setup.local_player, 1);
        assert_eq!(setup.players.iter().map(|p| (p.race, p.computer)).collect::<Vec<_>>(), [(ShipRace::Beast, false), (ShipRace::Somtaaw, false), (ShipRace::Beast, true)]);
    }
}
