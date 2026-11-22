//! The per-ship half of `soundEventUpdate` (0x517e30): every frame each ship in view keeps its
//! engine, its ambience (by health), a random ambience, a special loop (the ship type's own:
//! a Leech draining, a rammer charging, a worker's beam, a sentinel field, the Siege Cannon
//! charging, a gravity well, a slipgate, a crystal being processed, the Nomad Moon's pulse...),
//! the EMP and flicker loops, and the hyperspace sound, placed, levelled and filtered from the
//! camera. The rest of the function (the music level) is in `hwc_audio`.
//!
//! It also keeps the turning guns' sounds (started and stopped as `gunOrientGimbleGun` turns
//! them) and the burst-fire loops levelled, and quietens ships behind nearer ones on screen
//! (`rndComputeOverlap`). The derelicts' ambience and the Advance Support Frigate's loop are
//! never started in Cataclysm, so they stay silent here too.

use hwc_audio::system::ShipSounds;
use hwc_audio::SoundSystem;
use hwc_math::Vector;

/// No voice (`mixer::NO_HANDLE`).
const NO_HANDLE: i32 = -1;
/// Distance-table row offsets of the gun shot (and burst) and gun turning sounds.
const GUN_SHOT: usize = 24;
const GUN_MOVE: usize = 44;
/// Ships whose burst loops are heard at once, at most.
const MAX_BURSTS: usize = 4;
use hwc_sim::object::ShipId;
use hwc_sim::statics::{ShipClass, ShipType};
use hwc_sim::Universe;

/// Distance-table row offset of the ambiences (`AMBIENT_OFFSET`).
const AMBIENT: usize = 12;
/// Strike craft and capital ships with engines heard at once, at most (`soundEventUpdate`).
const MAX_STRIKE_ENGINES: usize = 5;
const MAX_CAPITAL_ENGINES: usize = 3;
/// Sentinel fields, flicker loops and hyperspace sounds heard at once, at most.
const MAX_FIELDS: usize = 3;
const MAX_FLICKERS: usize = 3;
const MAX_HYPERSPACE: usize = 3;

/// What the update needs from the game besides the universe.
pub struct Context<'a> {
    /// The ships in the render list, in the order the original walks it.
    pub ships: &'a [ShipId],
    /// The local player.
    pub local: usize,
    /// A single-player game, its mission and the game time.
    pub single_player: bool,
    pub mission: u32,
    /// A ship's single-player hyperspace state (`hsState`: 3 slicing in, 4 slicing out).
    pub hs_state: &'a dyn Fn(ShipId) -> u32,
    /// A ship's selection circle on screen, in pixels (centre and radius), when it is drawn.
    pub circle: &'a dyn Fn(ShipId) -> Option<(f32, f32, f32)>,
}

/// `rndComputeOverlap` (0x575d30): how much of the ship's screen box (its selection circle's,
/// scaled by `factor`) the ships drawn over it (nearer, earlier in [`Context::ships`]) cover, 0..1.
/// A capital ship counts only capital ships over it. The boxes are compared by their perimeters,
/// as in the original.
fn coverage(u: &Universe, cx: &Context, index: usize, class: usize, factor: f32) -> f32 {
    let id = cx.ships[index];
    let Some((x, y, r)) = (cx.circle)(id) else { return 0.0 };
    let rect = |x: f32, y: f32, r: f32| {
        let r = r * factor;
        [(x - r).round() as i32, (y - r).round() as i32, (x + r).round() as i32, (y + r).round() as i32]
    };
    let a = rect(x, y, r);
    let perim = 2 * (a[2] - a[0]) + 2 * (a[3] - a[1]);
    if perim <= 0 {
        return 0.0;
    }
    let mut overlap = 0.0f32;
    for &other in cx.ships[..index].iter().rev() {
        let Some(o) = u.ship(other) else { continue };
        let oc = u.statics.ship(o.ship_type).and_then(|st| st.ship_class).map_or(0, |c| c.index());
        if class <= 4 && oc > 4 {
            continue;
        }
        let Some((ox, oy, or)) = (cx.circle)(other) else { continue };
        let b = rect(ox, oy, or);
        let c = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
        let (w, h) = (c[2] - c[0], c[3] - c[1]);
        let area = if w <= 0 || h <= 0 { 0 } else { 2 * w + 2 * h };
        overlap += area as f32 / perim as f32;
        if overlap >= 1.0 {
            return 1.0;
        }
    }
    overlap
}

/// Round to nearest, ties to even (the original's magic-number rounding).
fn round(v: f32) -> i16 {
    v.round_ties_even().clamp(-32768.0, 32767.0) as i16
}

fn stop(sys: &mut SoundSystem, h: &mut i32, fade: f32) {
    sys.stop_handle(h, fade);
}

/// The per-ship sounds of one frame.
pub fn update(sys: &mut SoundSystem, sounds: &mut std::collections::HashMap<ShipId, ShipSounds>, u: &Universe, cx: &Context) {
    let tw = sys.data().tweaks.clone();
    let now = u.total_time_elapsed;
    let (mut numships, mut numcaps) = (0usize, 0usize);
    let (mut fields, mut flickers, mut hypers) = (0usize, 0usize, 0usize);
    let mut velratio = 1.0f32;
    // Ships no longer in the list stop their sounds (`soundEventShipRemove`).
    let gone: Vec<ShipId> = sounds.keys().copied().filter(|id| u.ship(*id).is_none()).collect();
    for id in gone {
        if let Some(mut s) = sounds.remove(&id) {
            stop_all(sys, &mut s);
        }
    }
    let mut bursts = 0usize;
    for (index, &id) in cx.ships.iter().enumerate() {
        let Some(s) = u.ship(id) else { continue };
        let Some(st) = u.statics.ship(s.ship_type) else { continue };
        let mut class = st.ship_class.map_or(0, |c| c.index());
        let t = s.ship_type;
        let ti = t.index();
        if t == ShipType::trMiningBase {
            class = 0;
        } else if t == ShipType::trResearchStation {
            class = 2;
        }
        let strike = |c: usize| c == ShipClass::Fighter.index() || c == ShipClass::Micro.index();
        let corvette = class == ShipClass::Corvette.index();
        let p = s.posinfo.position;
        let pos = [p.x, p.y, p.z];
        let dist = sys.listener.distance(pos);
        let factor = if strike(class) { 5.0 } else if corvette { 2.2 } else { 0.4 };
        let cov = coverage(u, cx, index, class, factor);
        let snd = sounds.entry(id).or_default();
        // The engine limit: five strike craft, three capital ships (motherships always).
        if (numships >= MAX_STRIKE_ENGINES && (strike(class) || corvette)) || (numcaps >= MAX_CAPITAL_ENGINES && class != 0) {
            snd.engine_state = -1;
            for h in [&mut snd.engine, &mut snd.special, &mut snd.ambient, &mut snd.damage, &mut snd.random, &mut snd.gun, &mut snd.hyperspace] {
                stop(sys, h, 0.0);
            }
            if !matches!(t, ShipType::sSentinel | ShipType::bSentinel) {
                burst(sys, snd, u, id, dist, pos, cov, &mut bursts);
                continue;
            }
        } else if !sys.row_in_range(class, dist) {
            snd.engine_state = -1;
            stop(sys, &mut snd.engine, 0.0);
        } else {
            if class != 0 {
                numships += 1;
                if st.is_capital_ship {
                    numcaps += 1;
                }
            }
            let radius = st.header.coll.coll_sphere_size;
            let pan = sys.listener.pan_angle(pos, radius, dist);
            let (mut vol, eq) = sys.row_volume(class, dist);
            let h = s.heading();
            let v = s.posinfo.velocity;
            let mut velocity = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
            if u.nis_running {
                velocity = if velocity > 0.01 { 500.0 } else { 0.0 };
            }
            if strike(class) {
                vol = round((1.0 - cov) * f32::from(vol));
                velratio = tw.fighter_pitch.0.min(tw.fighter_pitch.1);
            } else if corvette {
                vol = round((1.0 - cov) * f32::from(vol));
                velratio = tw.corvette_pitch.0.min(tw.corvette_pitch.1);
            }
            let plays = if snd.engine_state == 2 {
                true
            } else if strike(class) || corvette {
                match s.command.and_then(|c| u.commands.get(c)) {
                    None => u.nis_running && velocity > tw.sfx_nis_float_velocity,
                    Some(c) if c.order == 0 || c.order == 10 => velocity > 100.0,
                    Some(c) if c.order == 9 && velocity <= 2.0 * tw.sfx_float_velocity => false,
                    Some(_) if u.nis_running && velocity <= tw.sfx_nis_float_velocity => false,
                    Some(_) => velocity > tw.sfx_float_velocity,
                }
            } else {
                velocity > 0.0
            };
            if !plays || vol <= 0 {
                if snd.engine >= 0 {
                    snd.engine_state = -1;
                    stop(sys, &mut snd.engine, 5.0);
                }
            } else {
                if snd.engine == NO_HANDLE || sys.is_over(snd.engine) {
                    // The engine-upgraded sound (`suShipHasUpgrade` 0xd, 0xb, 9).
                    let ev = if s.upgrade_flags & 0xf != 0 { 4 } else { 0 };
                    snd.engine = if velratio <= 1.0 {
                        sys.play_ship_sound(true, ti, ev, -1.0, 100, vol, eq.as_ref(), pan, true, true)
                    } else if corvette {
                        sys.play_ship_sound(true, ti, ev, velratio, 99, vol, eq.as_ref(), pan, true, true)
                    } else if strike(class) {
                        sys.play_ship_sound(true, ti, ev, velratio, 98, vol, eq.as_ref(), pan, true, true)
                    } else {
                        NO_HANDLE
                    };
                    if snd.engine != NO_HANDLE && snd.engine_state != 4 {
                        snd.engine_state = 2;
                    }
                } else {
                    if snd.engine_state == 2 && velocity > tw.sfx_float_velocity {
                        snd.engine_state = 4;
                    }
                    sys.retune(snd.engine, vol, pan, eq.as_ref());
                    if velratio > 1.0 {
                        sys.set_frequency(snd.engine, velratio);
                    }
                }
                // The fake doppler: fighters and corvettes their own, the rest the corvettes'.
                if snd.engine != NO_HANDLE {
                    let d = if strike(class) { tw.fighter_doppler } else { tw.corvette_doppler };
                    let (vf, scale) = if strike(class) || corvette { (if d.use_velocity { velratio } else { 1.0 }, d.scale) } else { (1.0, 1.0) };
                    sys.set_ship_heading(snd.engine, pos, [h.x, h.y, h.z], d.low, d.high, vf, scale);
                }
            }
        }
        let pan = other_sounds(sys, snd, u, id, class, dist, pos, cov, cx, &tw, now, &mut fields, &mut flickers, &mut hypers);
        gimbals(sys, snd, u, id, dist, pos, pan, cov);
        burst(sys, snd, u, id, dist, pos, cov, &mut bursts);
    }
}

/// The turning guns' sounds (B7): started while a gun turns towards its target and stopped once
/// it points at it (`gunOrientGimbleGun`), and kept levelled from the first gun's sound row.
#[allow(clippy::too_many_arguments)]
fn gimbals(sys: &mut SoundSystem, snd: &mut ShipSounds, u: &Universe, id: ShipId, dist: f32, pos: [f32; 3], pan: i16, cov: f32) {
    let s = u.ship(id).expect("ship");
    let Some(st) = u.statics.ship(s.ship_type) else { return };
    let Some(statics) = st.guns.as_ref() else { return };
    for (gi, (g, gs)) in s.guns.iter().zip(statics.iter()).enumerate().take(snd.gimbals.len()) {
        if g.turning {
            if snd.gimbals[gi] == NO_HANDLE {
                let emitter = hwc_audio::system::Emitter {
                    position: pos,
                    radius: st.header.coll.coll_sphere_size,
                    ship_class: st.ship_class.map_or(0, |c| c.index()),
                    ship_type: s.ship_type.index(),
                    gun_sound_type: hwc_sim::gun::bullet_type(g, gs) as usize,
                    coverage: cov,
                    is_ship: true,
                    visible: true,
                };
                let mut tmp = ShipSounds { gun: snd.gun, ..Default::default() };
                snd.gimbals[gi] = sys.play_event(Some(&emitter), hwc_audio::system::event::GUN_MOVE, &mut tmp);
            }
        } else {
            stop(sys, &mut snd.gimbals[gi], 0.0);
        }
    }
    let Some((g0, gs0)) = s.guns.first().zip(statics.first()) else { return };
    let row = hwc_sim::gun::static_bullet_type(gs0, false) as usize + GUN_MOVE;
    let _ = g0;
    if !sys.row_in_range(row, dist) {
        for h in snd.gimbals.iter_mut() {
            stop(sys, h, 0.0);
        }
        return;
    }
    let (v, eq) = sys.row_volume(row, dist);
    let vol = round(f32::from(v) * (1.0 - cov));
    if vol <= 0 {
        return;
    }
    for &h in snd.gimbals.iter() {
        if h != NO_HANDLE && !sys.is_over(h) {
            sys.retune(h, vol, pan, eq.as_ref());
        }
    }
}

/// The burst-fire loop (B8): at most four ships' are heard; each keeps playing while the ship
/// fires (started again if it ran out) and stops when it leaves the range or the ship breaks
/// off (`aistateattack` 3); the simulation stops it as bursts, beams and attacks end
/// (`SimEvent::BurstStop`).
#[allow(clippy::too_many_arguments)]
fn burst(sys: &mut SoundSystem, snd: &mut ShipSounds, u: &Universe, id: ShipId, dist: f32, pos: [f32; 3], cov: f32, bursts: &mut usize) {
    if !snd.burst_firing {
        return;
    }
    let s = u.ship(id).expect("ship");
    let Some(st) = u.statics.ship(s.ship_type) else { return };
    let gi = snd.burst_gun;
    let Some((g, gs)) = s.guns.get(gi).zip(st.guns.as_ref().and_then(|v| v.get(gi))) else {
        sys.stop_burst(snd);
        return;
    };
    *bursts += 1;
    let gst = hwc_sim::gun::static_bullet_type(gs, false) as usize;
    if *bursts > MAX_BURSTS || !sys.row_in_range(gst + GUN_SHOT, dist) {
        stop(sys, &mut snd.burst, 0.0);
        return;
    }
    if s.ai_state_attack == 3 {
        sys.stop_burst(snd);
        return;
    }
    let pan = sys.listener.pan_angle(pos, st.header.coll.coll_sphere_size, dist);
    let (v, eq) = sys.row_volume(gst + GUN_SHOT, dist);
    let vol = round(f32::from(v) * (1.0 - cov * 0.5));
    if sys.is_over(snd.burst) {
        if vol > 0 {
            let special = match s.ship_type.index() {
                7 | 0x29 => Some(1),
                0x85 => Some(0),
                _ => None,
            };
            snd.burst = sys.play_burst(hwc_sim::gun::bullet_type(g, gs) as usize, special, vol, eq.as_ref(), pan);
        }
    } else {
        sys.retune(snd.burst, vol, pan, eq.as_ref());
    }
}

/// `soundEventShipRemove`: every sound of the ship stops.
pub fn stop_all(sys: &mut SoundSystem, s: &mut ShipSounds) {
    s.engine_state = -1;
    sys.stop_burst(s);
    for h in [&mut s.engine, &mut s.special, &mut s.ambient, &mut s.damage, &mut s.random, &mut s.gun, &mut s.hyperspace] {
        stop(sys, h, 0.0);
    }
    for h in s.gimbals.iter_mut() {
        stop(sys, h, 0.0);
    }
}

/// The ambience, the special loop, the second loop and the hyperspace sound (B5..B6). Returns
/// the pan the turning guns are levelled with.
#[allow(clippy::too_many_arguments)]
fn other_sounds(
    sys: &mut SoundSystem,
    snd: &mut ShipSounds,
    u: &Universe,
    id: ShipId,
    class: usize,
    dist: f32,
    pos: [f32; 3],
    cov: f32,
    cx: &Context,
    tw: &hwc_audio::tables::Tweaks,
    now: f32,
    fields: &mut usize,
    flickers: &mut usize,
    hypers: &mut usize,
) -> i16 {
    let s = u.ship(id).expect("ship");
    let st = u.statics.ship(s.ship_type).expect("statics");
    let t = s.ship_type;
    let ti = t.index();
    let amb_row = class + AMBIENT;
    let in_range = sys.row_in_range(amb_row, dist) || (t == ShipType::dNomadMoon && sys.row_in_range(82, dist));
    let pan = sys.listener.pan_angle(pos, st.header.coll.coll_sphere_size, dist);
    if !in_range {
        for h in [&mut snd.ambient, &mut snd.damage, &mut snd.random, &mut snd.hyperspace, &mut snd.special] {
            stop(sys, h, 0.0);
        }
        return pan;
    }
    let (v0, eq0) = sys.row_volume(amb_row, dist);
    let mut vol = round(f32::from(v0) * (1.0 - cov));
    let mut eq = eq0;
    let mut ambient_on = true;
    let ss = hwc_sim::sound_state::of(u, id);
    // B5a: the special loop of the ship's type.
    #[derive(PartialEq)]
    enum Special {
        Stop,
        /// Start (if not playing) with this sound, at this volume row, then keep it levelled.
        Loop { common: bool, object: usize, event: u32, prio: i32, row: usize, restart_when_over: bool, start_at_loop: bool, keep_ambient: bool },
    }
    let ship_ev = |event: u32, row: usize| Special::Loop { common: false, object: 0, event, prio: 50, row, restart_when_over: false, start_at_loop: true, keep_ambient: false };
    let special = match t {
        ShipType::sMimic | ShipType::sMCV | ShipType::p1StandardCorvette => match ss.disguise {
            Some(a) => Special::Loop { common: true, object: a.index(), event: 1, prio: 50, row: amb_row, restart_when_over: false, start_at_loop: true, keep_ambient: false },
            None => Special::Stop,
        },
        ShipType::sLeech if matches!(ss.leech_state, 7 | 8) => ship_ev(if ss.leech_state == 7 { 36 } else { 37 }, class),
        ShipType::sRammingFrigate | ShipType::bRammingFrigate if sys.row_in_range(class, dist) => match ss.ram_state {
            5 if ss.ram_enemy => ship_ev(19, class),
            3 => ship_ev(29, amb_row),
            5 if ss.ram_upgrade => ship_ev(29, amb_row),
            _ => Special::Stop,
        },
        ShipType::sWorker | ShipType::bWorker => {
            let ev = match ss.harvest_state {
                4 => Some(2),
                5 => Some(3),
                _ if ss.salvage_beam => Some(22),
                _ if ss.repair_beam => Some(25),
                _ => None,
            };
            match ev {
                Some(e) => Special::Loop { common: false, object: 0, event: e, prio: 50, row: class, restart_when_over: true, start_at_loop: true, keep_ambient: false },
                None => Special::Stop,
            }
        }
        ShipType::sSentinel | ShipType::bSentinel => {
            if !ss.field_up {
                Special::Stop
            } else if *fields >= MAX_FIELDS {
                ambient_on = false;
                Special::Stop
            } else if sys.rows() >= 0x18 && sys.row_in_range(23, dist) {
                *fields += 1;
                ship_ev(0, 23)
            } else {
                Special::Stop
            }
        }
        ShipType::sMothership if ss.big_gun_state == 4 => ship_ev(60, amb_row),
        ShipType::bCloakedFighter | ShipType::bIonArrayFrigate | ShipType::p1IonArrayFrigate if s.player == cx.local && ss.cloaked => ship_ev(59, class),
        ShipType::kGravWellGenerator | ShipType::tGravWellGenerator if ss.gravwell_on && sys.rows() > 0x43 && sys.row_in_range(67, dist) => {
            Special::Loop { common: false, object: 0, event: 13, prio: 100, row: 67, restart_when_over: true, start_at_loop: false, keep_ambient: false }
        }
        ShipType::kSalCapCorvette | ShipType::tSalCapCorvette if ss.salvage_beam && sys.row_in_range(class, dist) => ship_ev(22, class),
        ShipType::dSlipgateSmall | ShipType::dSlipgateMedium | ShipType::dSlipgateLarge if sys.rows() > 0x40 && sys.row_in_range(64, dist) => {
            let g = i32::from(ss.gate_state);
            if g != snd.gate_state {
                // The opening and closing sounds, once (`actorNum` keeps the last state).
                if g == 1 || g == 3 {
                    let (v, e) = sys.row_volume(64, dist);
                    sys.play_ship_sound(true, ti, if g == 1 { 5 } else { 6 }, -1.0, 50, v, e.as_ref(), pan, true, true);
                }
                snd.gate_state = g;
            }
            if g != 0 {
                Special::Loop { common: true, object: ti, event: 2, prio: 50, row: 64, restart_when_over: false, start_at_loop: true, keep_ambient: false }
            } else {
                Special::Stop
            }
        }
        ShipType::dCrystal0 | ShipType::dCrystal1 if ss.crystal_processed => {
            Special::Loop { common: false, object: 0, event: 5, prio: 100, row: usize::MAX, restart_when_over: true, start_at_loop: true, keep_ambient: false }
        }
        ShipType::dRKO => {
            // Silent for the first two minutes of Mission 14, as it lies in wait.
            if cx.single_player && cx.mission == 14 && u.total_time_elapsed < 120.0 {
                ambient_on = false;
            }
            if sys.row_in_range(class, dist) && ss.rko_consuming {
                Special::Loop { common: false, object: 0, event: 11, prio: 50, row: class, restart_when_over: false, start_at_loop: true, keep_ambient: ambient_on }
            } else {
                Special::Stop
            }
        }
        ShipType::dNomadMoon if ss.nomad_pulse && sys.rows() > 0x52 && sys.row_in_range(82, dist) => {
            Special::Loop { common: false, object: 0, event: 6, prio: 50, row: 82, restart_when_over: false, start_at_loop: true, keep_ambient: false }
        }
        _ => Special::Stop,
    };
    let _ = Special::Stop == special;
    match special {
        Special::Stop => stop(sys, &mut snd.special, 0.5),
        Special::Loop { common, object, event, prio, row, restart_when_over, start_at_loop, keep_ambient } => {
            if row != usize::MAX {
                let mut d = dist;
                // The Nomad Moon is heard from four times as far in its cutscene.
                if t == ShipType::dNomadMoon && u.nis_running {
                    d *= 0.25;
                }
                let (v, e) = sys.row_volume(row, d);
                vol = v;
                eq = e;
            }
            ambient_on = keep_ambient;
            if snd.special == NO_HANDLE || (restart_when_over && sys.is_over(snd.special)) {
                snd.special = sys.play_ship_sound(common, object, event, -1.0, prio, vol, eq.as_ref(), pan, start_at_loop, true);
            } else {
                sys.retune(snd.special, vol, pan, eq.as_ref());
            }
        }
    }
    // B5b: the EMP loop (event 50) or, on a KAS-flagged ship, the flicker loop (event 56).
    if !ss.flicker {
        if ss.emp_shocked {
            if sys.is_over(snd.damage) {
                snd.damage = sys.play_ship_sound(false, 0, 50, -1.0, 25, vol, eq.as_ref(), pan, false, true);
            } else {
                sys.retune(snd.damage, vol, pan, eq.as_ref());
            }
        } else {
            stop(sys, &mut snd.damage, 0.0);
        }
    } else if *flickers >= MAX_FLICKERS {
        stop(sys, &mut snd.damage, 0.0);
    } else if !(0x21..=0x3b).contains(&ti) && !matches!(t, ShipType::dCrystal0 | ShipType::dCrystal1) {
        let (v, e) = sys.row_volume(amb_row, dist);
        if sys.is_over(snd.damage) {
            snd.damage = sys.play_ship_sound(false, 0, 56, -1.0, 25, v, e.as_ref(), pan, false, true);
        } else {
            sys.retune(snd.damage, v, pan, e.as_ref());
        }
        *flickers += 1;
    }
    // B5c: the ambience by health, construction and retrofit.
    if ambient_on {
        let r = s.health / st.health.max_health;
        let [light, medium, heavy] = tw.sfx_damage_ratio;
        let ev: i32 = if ss.under_construction {
            0x809
        } else if ss.retrofitting {
            0x80a
        } else if r > light {
            0x401
        } else if r > medium {
            0x402
        } else if r > heavy {
            0x407
        } else {
            0x408
        };
        if ev != snd.last_ambient {
            stop(sys, &mut snd.ambient, 0.0);
            snd.last_ambient = ev;
        }
        if sys.is_over(snd.ambient) {
            let common = ev & 0x800 == 0;
            snd.ambient = sys.play_ship_sound(common, ti, (ev & 0xff) as u32, -1.0, 25, vol, eq.as_ref(), pan, false, true);
        } else {
            sys.retune(snd.ambient, vol, pan, eq.as_ref());
        }
        // B5d: the random ambience.
        if snd.random == NO_HANDLE {
            if snd.next_random < now {
                let (common, ev) = if r <= medium {
                    if ss.under_construction { (false, 32) } else { (true, 9) }
                } else {
                    (true, 3)
                };
                snd.random = sys.play_ship_sound(common, ti, ev, -1.0, 25, vol, eq.as_ref(), pan, false, true);
                if snd.random == NO_HANDLE {
                    snd.next_random = now + tw.random_ambience_minfreq;
                }
            }
        } else if !sys.is_over(snd.random) {
            sys.retune(snd.random, vol, pan, eq.as_ref());
        } else {
            snd.random = NO_HANDLE;
            let add = tw.random_ambience_addrandom.max(1) as u32;
            let n = (sys.random() % add) as f32;
            snd.next_random = if ss.under_construction {
                tw.random_ambience_minfreq * 0.25 + n * 0.0025 + now
            } else {
                n * 0.01 + tw.random_ambience_minfreq + now
            };
        }
    } else {
        for h in [&mut snd.ambient, &mut snd.random, &mut snd.damage] {
            stop(sys, h, 0.0);
        }
        snd.last_ambient = -1;
    }
    // B6: hyperspace (slicing into or out of it).
    let own = !cx.single_player || (s.player == cx.local && s.special_flags2 & hwc_sim::base::special2::KAS_NO_CONTROL == 0);
    if *hypers < MAX_HYPERSPACE && own {
        let hs = (cx.hs_state)(id);
        if hs == 3 || hs == 4 {
            if sys.is_over(snd.hyperspace) {
                snd.hyperspace = sys.play_ship_sound(false, 0, if hs == 3 { 1 } else { 20 }, -1.0, 100, vol, eq.as_ref(), pan, true, true);
            } else {
                sys.retune(snd.hyperspace, vol, pan, eq.as_ref());
            }
            *hypers += 1;
        }
    }
    let _ = (cx.mission, Vector::ZERO);
    pan
}
