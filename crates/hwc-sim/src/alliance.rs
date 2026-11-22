//! `Alliance.c` and the RU transfer: what forming or breaking an alliance and giving resource
//! units to another player do to the universe. Both arrive as lockstep orders
//! ([`crate::orders::Order::SetAlliance`], [`crate::orders::Order::RuTransfer`]); the asking
//! (`allianceFormWith`, `allianceFormRequestRecievedCB`: a request each way over the chat
//! channel, the alliance formed once both sides asked) is the front end's.

use crate::command::{attr, order};
use crate::multiplayer::MpEvent;
use crate::object::ShipId;
use crate::universe::Universe;

/// `allianceSetAlliance` types.
pub mod kind {
    pub const FORM: u32 = 1;
    pub const BREAK: u32 = 2;
}

/// Mothership voice: an alliance formed / broken (`speechEventQueue(0, event, other player)`).
pub const SPEECH_ALLIANCE_FORMED: u32 = 0x400_102b;
pub const SPEECH_ALLIANCE_BROKEN: u32 = 0x400_102c;
/// Mothership voice: RUs given away / received (`clRUTransfer`).
pub const SPEECH_RUS_SENT: u32 = 0x400_1045;
pub const SPEECH_RUS_RECEIVED: u32 = 0x400_1046;

fn dead(u: &Universe, p: usize) -> bool {
    u.base.players.get(p).is_none_or(|bp| bp.state == 1)
}

/// `allianceSetAlliance` (0x420a40): players `a` and `b` become allies (each the other's, a
/// dead player's mask left alone), and their attack orders drop the other's ships; or they
/// break their alliance. Every ship's fog-of-war vision is taken out first and put back after,
/// as allies see through the local player's grid.
pub fn set_alliance(u: &mut Universe, kind: u32, a: usize, b: usize) {
    if a >= u.players.len() || b >= u.players.len() || a == b {
        return;
    }
    let ships = u.ship_list.clone();
    for &id in &ships {
        crate::fow::remove_viewer(u, id);
    }
    let local = u.base.cur_player;
    match kind {
        kind::FORM => {
            for (me, other) in [(a, b), (b, a)] {
                if dead(u, me) {
                    continue;
                }
                u.players[me].allies |= 1 << other;
                if me == local {
                    crate::speech::queue(u, None, SPEECH_ALLIANCE_FORMED, other as i32);
                }
            }
            // `allianceCancelAttackOrders`, inlined: attack and passive-attack orders led by one
            // side drop the other side's ships (the swap-and-step skips the moved one, as there).
            for cid in u.commands.todo.clone() {
                let Some(c) = u.commands.get(cid) else { continue };
                if c.order != order::ATTACK && c.attributes & attr::PASSIVE_ATTACKING == 0 {
                    continue;
                }
                let Some(lp) = c.selection.first().and_then(|&l| u.ships.get(l)).map(|s| s.player) else { continue };
                let other = if lp == a {
                    b
                } else if lp == b {
                    a
                } else {
                    continue;
                };
                let mut t = c.attack_targets.clone();
                let mut dropped = Vec::new();
                let mut i = 0;
                while i < t.len() {
                    if t[i].is_ship() && u.ships.get(t[i]).is_some_and(|s| s.player == other) {
                        dropped.push(t[i]);
                        let last = t.len() - 1;
                        t[i] = t[last];
                        t.truncate(last);
                    }
                    i += 1;
                }
                if dropped.is_empty() {
                    continue;
                }
                u.commands.get_mut(cid).expect("command").attack_targets = t;
                let sel = u.commands.get(cid).expect("command").selection.clone();
                for gone in dropped {
                    remove_target(u, &sel, gone);
                }
            }
            u.mp.events.push(MpEvent::AllianceFormed { a, b });
        }
        kind::BREAK => {
            for (me, other) in [(a, b), (b, a)] {
                if dead(u, me) {
                    continue;
                }
                u.players[me].allies &= !(1 << other);
                if me == local {
                    crate::speech::queue(u, None, SPEECH_ALLIANCE_BROKEN, other as i32);
                }
            }
            u.mp.events.push(MpEvent::AllianceBroken { a, b });
        }
        _ => {}
    }
    for &id in &ships {
        crate::fow::add_viewer(u, id);
    }
}

/// `RemoveAttackTargetFromExtraAttackInfo` (0x443460): the command's ships let go of `gone`.
fn remove_target(u: &mut Universe, sel: &[ShipId], gone: ShipId) {
    for &id in sel {
        let Some(s) = u.ships.get_mut(id) else { continue };
        if s.attack.target == Some(gone) {
            s.attack.events |= crate::object::attack_event::ENEMY_TARGET_DIED;
            s.attack.target = None;
        }
        if let Some(m) = s.attack.multiple_targets.as_mut() {
            for t in m.iter_mut() {
                if *t == Some(gone) {
                    *t = None;
                }
            }
        }
    }
}

/// `clRUTransfer` (0x445430): `from` gives `amount` resource units to `to` (both alive; flags
/// 0x65..=0x67 are not transfers). As in the original nothing checks that `from` has them.
pub fn ru_transfer(u: &mut Universe, from: usize, to: usize, amount: i32, flags: u8) {
    if amount <= 0 || (0x65..=0x67).contains(&flags) || from >= u.base.players.len() || to >= u.base.players.len() {
        return;
    }
    if dead(u, from) || dead(u, to) {
        return;
    }
    u.base.players[from].resource_units -= amount;
    u.base.players[to].resource_units += amount;
    let stats = &mut u.base.stats.players;
    if let Some(s) = stats.get_mut(from) {
        s.ru_total -= amount;
        s.ru_given += amount;
    }
    if let Some(s) = stats.get_mut(to) {
        s.ru_total += amount;
        s.ru_received += amount;
    }
    let local = u.base.cur_player;
    if from == local {
        crate::speech::queue(u, None, SPEECH_RUS_SENT, -1);
    } else if to == local {
        crate::speech::queue(u, None, SPEECH_RUS_RECEIVED, -1);
    }
    u.mp.events.push(MpEvent::RusTransferred { from, to, amount });
}
