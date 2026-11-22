//! The Naggarok (`dRKO`, `RKO` module, 0x5be790..0x5c0340), the derelict that eats capital
//! ships in Missions 14 and 17.
//!
//! * Every two seconds it looks for a capital ship (heavy cruiser, carrier, destroyer or frigate)
//!   of another player inside the world to eat: Taiidan ships first, a carrier last, otherwise
//!   the one furthest back along its drift. With `G_Traitor == 1` its own Taiidan allies count.
//! * It turns to face the ship, waits a moment, closes in to a point just short of it and, once
//!   there, clamps it to its hull and eats it with the consume beam from its `weapon` dock point
//!   over the victim's `RKOEatMeTime` (16 s when none). As the victim goes it hands out
//!   `RKOGetsMissiles` missiles to the mission (`GetNaggarokMissiles` / `DecNaggarokMissiles`).
//! * After a meal it flies off 40 km along its heading and wanders the world for a while (4 s
//!   after a Taiidan ship, 64 s after anything else) before it hunts again.
//! * KAS can switch it off (`EnableNaggarok(ships, 0)` sets `specialFlags2 & 0x400000`): it eats
//!   nothing new, and once it has taken `G_NaggarokEMP` EMP charges it drops its meal and drifts.
//! * The mothership's big gun tells it where its shell will land (`RKOPickSafeLocation2`, single
//!   player): if it is eating inside the blast it lets go, and the mission can ask whether it is
//!   in danger (`RKOBeware`, `RKOIsSafe`, `RKOAvoidLocation`). The warning lapses after 70 s or
//!   when the shell lands (`RKOClearSafeLocation`).

use hwc_math::fpu::{ld, st, Ext};
use hwc_math::random::RAN_ETG;
use hwc_math::Vector;

use crate::disable::Stopwatch;
use crate::object::ShipId;
use crate::statics::{ShipClass, ShipRace, ShipType};
use crate::universe::Universe;

use super::ShipSpec;

/// `specialFlags2` bit set by `EnableNaggarok(ships, 0)`: the RKO is switched off.
pub const NAGGAROK_OFF: u32 = 0x40_0000;

/// The states (+0x660). Most pass straight on to the next in the same update.
pub mod state {
    pub const IDLE: u8 = 0;
    pub const SEARCH: u8 = 1;
    pub const FACE: u8 = 4;
    pub const PAUSE: u8 = 7;
    pub const APPROACH: u8 = 10;
    pub const CHECK: u8 = 13;
    pub const CONSUMING: u8 = 0x10;
    pub const DONE: u8 = 0x11;
}

/// 0x8bc1c0: how close to the approach point counts as there.
const APPROACH_DIST: f32 = 500.0;
/// 0x8bc1c4 / 0x8bc1c8: how long it wanders after a meal (a Taiidan one, 0x63c, is quicker).
const WANDER_TIME: f32 = 64.0;
const WANDER_TIME_TAIIDAN: f32 = 4.0;
/// 0x8bc1cc: how far ahead it flees after a meal.
const FLEE_DIST: f32 = 40000.0;
/// 0x8bc1e4: how close to the flee point counts as there (a new random point is picked).
const FLEE_ARRIVE: f32 = 20000.0;
/// 0x8bc1e8 / 0x8bc1ec: `RammingFrigateBlendHeading` weights while fleeing.
const FLEE_BLEND: (f32, f32) = (f32::from_bits(0x3e4c_cccd), 1.0);
/// 0x8bc1f4: inside this squared distance the victim is slowed as the RKO closes in.
const SLOW_DIST_SQ: f32 = 1.0e8;
/// 0x8bc1f8: the field slowdown it puts on the victim.
const SLOW_TIME: f32 = 5.0;
/// 0x8bc1fc: the victim's velocity is scaled by this each update.
const SLOW_DAMP: f32 = f32::from_bits(0x3f33_3333);
/// 0x8bc200: velocity damping.
const DAMP: f32 = 0.5;
/// 0x8bc204: above this speed a drift off its heading is halved.
const DRIFT_SPEED: f32 = 100.0;
/// 0x8bc208: how long a big-gun warning lasts.
const SAFE_TIME: f32 = 70.0;
/// cos 30°: a drift or a victim further off the heading counts.
const FACING: f32 = 0.86602;
/// The search repeats every two seconds.
const SEARCH_EVERY: f32 = 2.0;
/// The victim may move this far (squared) from where it was picked before the RKO gives up.
const MOVED_SQ: f32 = 160000.0;
/// How long the RKO turns before it snaps to the heading (`stopwatchStart(+0x6f8, 10.0)`).
const TURN_TIMEOUT: f32 = 10.0;
/// `aitrackHeadingFunc` accuracies while facing and while closing in.
const FACE_ACCURACY: f32 = f32::from_bits(0x3f7e_b852);
const APPROACH_ACCURACY: f32 = f32::from_bits(0x3f7f_be77);
/// The pause is this many seconds per unit of distance to the victim.
const PAUSE_PER_UNIT: f32 = 5.0e-5;
/// The victim's eating time when it has no `RKOEatMeTime`.
const DEFAULT_EAT_TIME: f32 = 16.0;

/// Per-ship state (+0x638..+0x708).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct RkoSpec {
    /// +0x638: fleeing after a meal, towards +0x654, until the stopwatch at +0x644 runs out.
    pub fleeing: bool,
    pub flee_to: Vector,
    pub flee_timer: Stopwatch,
    /// +0x63c: the last meal was a Taiidan ship.
    pub ate_taiidan: bool,
    /// +0x640: `G_NaggarokEMP`, read once it is non-zero.
    pub emp_needed: u32,
    /// +0x660.
    pub state: u8,
    /// +0x664: the victim.
    pub target: Option<ShipId>,
    /// +0x668: where the victim was when picked; +0x674: the approach point.
    pub target_pos: Vector,
    pub approach: Vector,
    /// +0x680: the heading to the victim; +0x68c: the offset to it; +0x698: its length.
    pub heading: Vector,
    pub offset: Vector,
    pub dist: f32,
    /// +0x69c / +0x6a0: the pause before closing in.
    pub pause_start: f32,
    pub pause_end: f32,
    /// +0x6a4: missiles earned (`GetNaggarokMissiles`).
    pub missiles: i32,
    /// +0x6a8: the next search.
    pub next_search: f32,
    /// +0x6ac..+0x6c0: a search zone (centre, radius, squared radius, on). Never switched on in
    /// Cataclysm.
    pub zone: Vector,
    pub zone_radius: f32,
    pub zone_radius_sq: f32,
    pub zone_on: bool,
    /// +0x6c4: a big-gun warning; +0x6c8 where the shell lands, +0x6d4 the squared blast
    /// radius, +0x6d8 a safe point, +0x6e4 its stopwatch.
    pub warned: bool,
    pub danger: Vector,
    pub danger_sq: f32,
    pub safe: Vector,
    pub warn_timer: Stopwatch,
    /// +0x6f4: turning towards the victim, timed by +0x6f8.
    pub turning: bool,
    pub turn_timer: Stopwatch,
    /// The victim's +0x518: missiles it has handed out so far.
    pub given: i32,
}

fn spec(u: &Universe, id: ShipId) -> Option<&RkoSpec> {
    match &u.ships.get(id)?.spec {
        ShipSpec::Rko(r) => Some(r),
        _ => None,
    }
}

fn spec_mut(u: &mut Universe, id: ShipId) -> Option<&mut RkoSpec> {
    match &mut u.ships.get_mut(id)?.spec {
        ShipSpec::Rko(r) => Some(r),
        _ => None,
    }
}

fn r(u: &mut Universe, id: ShipId) -> &mut RkoSpec {
    spec_mut(u, id).expect("RKO spec")
}

/// `RKOIsRKO`.
pub fn is_rko(u: &Universe, id: ShipId) -> bool {
    u.ships.get(id).is_some_and(|s| s.ship_type == ShipType::dRKO)
}

/// `RKOInit` (0x5be920).
pub fn init(u: &mut Universe, id: ShipId) {
    let spec = RkoSpec {
        zone_radius: f32::from_bits(0x4974_2400),
        zone_radius_sq: f32::from_bits(0x5368_d4a5),
        ..RkoSpec::default()
    };
    u.ships.ship_mut(id).spec = ShipSpec::Rko(spec);
}

/// The victim dies at once (`ApplyDamageToTarget(target, maxhealth * 9999, ...)`).
fn kill_meal(u: &mut Universe, id: ShipId) {
    let Some(sp) = spec(u, id) else { return };
    if sp.state != state::CONSUMING {
        return;
    }
    let Some(t) = sp.target else { return };
    let Some(ts) = u.ships.get(t) else { return };
    let max = u.statics.ship(ts.ship_type).map_or(0.0, |st| st.health.max_health);
    let player = u.ships.ship(id).player as i32;
    crate::damage::apply_damage_to_target(u, t, st(ld(max) * 9999.0), 0, crate::damage::how::KILLED_BY_PLAYER, player, None);
}

/// `RKODied` (0x5be9a0): the meal dies with it.
pub fn died(u: &mut Universe, id: ShipId) {
    kill_meal(u, id);
}

/// `RKORemoveShipReferences` (0x5bfdf0): the victim leaves; its beam stops.
pub fn remove_ship_refs(u: &mut Universe, id: ShipId, gone: ShipId) {
    if spec(u, id).is_some_and(|r| r.target == Some(gone)) {
        crate::consume::stop(u, gone);
        let r = r(u, id);
        r.target = None;
        r.state = state::IDLE;
    }
}

/// `RKOGetConsumeCount` (0x5bfe80).
pub fn missiles(u: &Universe, id: ShipId) -> i32 {
    spec(u, id).map_or(0, |r| r.missiles)
}

/// `RKODecConsumeCount` (0x5bfe90).
pub fn dec_missiles(u: &mut Universe, id: ShipId) {
    if let Some(r) = spec_mut(u, id) {
        r.missiles -= 1;
    }
}

fn dist_sq(a: Vector, b: Vector) -> Ext {
    let (dx, dy, dz) = (ld(a.x) - ld(b.x), ld(a.y) - ld(b.y), ld(a.z) - ld(b.z));
    dx * dx + dy * dy + dz * dz
}

/// A random point in the world (`frandyrandombetween(RAN_ETG, -bound, bound)` per axis).
fn random_point(u: &mut Universe) -> Vector {
    let b = u.world_bounds;
    let mut axis = |h: f32| {
        let lo = st(-ld(h));
        let r = u.randy.random(RAN_ETG);
        st((ld(h) - ld(lo)) * f64::from(r) * ld(2.328_306_4e-10) + ld(lo))
    };
    let x = axis(b.x);
    let y = axis(b.y);
    let z = axis(b.z);
    Vector::new(x, y, z)
}

/// `RKOPickSafeLocation` (0x5bfea0): the shell will land at `at`; remember it, and a random
/// point outside the blast.
pub fn pick_safe_location(u: &mut Universe, id: ShipId, at: Vector) {
    if spec(u, id).is_none() {
        return;
    }
    let now = u.total_time_elapsed;
    let safe = crate::shockwave::safe_distance();
    let radius_sq = st(safe * safe);
    let point = loop {
        let p = random_point(u);
        if ld(radius_sq) < dist_sq(p, at) {
            break p;
        }
    };
    let r = r(u, id);
    r.warned = true;
    r.warn_timer.start(now, SAFE_TIME);
    r.danger_sq = radius_sq;
    r.danger = at;
    r.safe = point;
}

/// The (last) RKO of a single-player game (`RKOPickSafeLocation2` / `RKOClearSafeLocation`
/// walk the ship list for one).
fn the_rko(u: &Universe) -> Option<ShipId> {
    if !u.single_player {
        return None;
    }
    u.ship_list.iter().rev().copied().find(|&s| is_rko(u, s))
}

/// `RKOPickSafeLocation2` (0x5c0160, from `MothershipHouseKeep` as the big gun fires).
pub fn warn_big_gun(u: &mut Universe, at: Vector) {
    if let Some(id) = the_rko(u) {
        pick_safe_location(u, id, at);
    }
}

/// `RKOClearSafeLocation` (0x5c0120, from `MothershipBigGunBulletHit`): the shell landed.
pub fn clear_warning(u: &mut Universe) {
    if let Some(r) = the_rko(u).and_then(|id| spec_mut(u, id)) {
        r.warned = false;
    }
}

/// `RKOGetSafeLocation` (0x5c0050): where the shell lands and a safe point, while warned.
pub fn safe_location(u: &Universe, id: ShipId) -> Option<(Vector, Vector)> {
    spec(u, id).filter(|r| r.warned).map(|r| (r.danger, r.safe))
}

/// `RKONotAtSafeLocation` (0x5c00a0): true unless warned and inside the blast. (The KAS
/// function that calls it is `RKOIsSafe`.)
pub fn not_in_danger(u: &Universe, id: ShipId) -> bool {
    let Some(r) = spec(u, id) else { return true };
    let p = u.ships.ship(id).posinfo.position;
    !(r.warned && dist_sq(p, r.danger) < ld(r.danger_sq))
}

/// `RKOHasSafeLocation` (0x5c0100).
pub fn warned(u: &Universe, id: ShipId) -> bool {
    spec(u, id).is_some_and(|r| r.warned)
}

/// `RKOIsValidConsumeTarget` (0x5be9f0).
fn is_valid_target(u: &Universe, id: ShipId, t: ShipId, traitor: bool) -> bool {
    let s = u.ships.ship(id);
    let Some(ts) = u.ships.get(t) else { return false };
    let on = s.special_flags2 & NAGGAROK_OFF == 0;
    if s.player == ts.player && (ts.ship_race != ShipRace::Taiidan || !traitor) {
        return false;
    }
    if on {
        let class = u.statics.ship(ts.ship_type).and_then(|st| st.ship_class);
        if !matches!(class, Some(ShipClass::HeavyCruiser | ShipClass::Carrier | ShipClass::Destroyer | ShipClass::Frigate)) {
            return false;
        }
        if ts.special_flags2 & crate::base::special2::UNDER_CONSTRUCTION != 0 {
            return false;
        }
        let r = spec(u, id).expect("RKO spec");
        if r.zone_on && ld(r.zone_radius_sq) < dist_sq(r.zone, ts.posinfo.position) {
            return false;
        }
        if !super::ramming::point_in_universe(u, ts.posinfo.position) {
            return false;
        }
    }
    on
}

/// The search (`RKOHouseKeep`, state 1): a Taiidan ship before any other, a carrier after any
/// other, otherwise the one furthest along the RKO's drift.
fn search(u: &mut Universe, id: ShipId) -> Option<ShipId> {
    let traitor = u.kas_traitor == Some(1);
    let me = u.ships.ship(id);
    let (vel, pos) = (me.posinfo.velocity, me.posinfo.position);
    let mut best: Option<ShipId> = None;
    let mut best_dot = -2.0f32;
    let objs: Vec<ShipId> = u
        .space_obj_list
        .iter()
        .filter_map(|o| match o {
            crate::object::ObjRef::Ship(s) => Some(*s),
            _ => None,
        })
        .collect();
    for c in objs {
        if c == id || !is_valid_target(u, id, c, traitor) {
            continue;
        }
        let cs = u.ships.ship(c);
        let cp = cs.posinfo.position;
        let dot = st(ld(vel.x) * (ld(pos.x) - ld(cp.x)) + ld(vel.y) * (ld(pos.y) - ld(cp.y)) + ld(vel.z) * (ld(pos.z) - ld(cp.z)));
        let c_taiidan = cs.ship_race == ShipRace::Taiidan;
        let c_carrier = cs.ship_type == ShipType::sCarrier;
        let take = match best.map(|b| u.ships.ship(b)) {
            None => best_dot < dot,
            Some(b) => {
                let b_taiidan = b.ship_race == ShipRace::Taiidan;
                let b_carrier = b.ship_type == ShipType::sCarrier;
                if (!c_taiidan || b_taiidan) && !b_carrier {
                    best_dot < dot && (!c_carrier || b_carrier) && (c_taiidan || !b_taiidan)
                } else {
                    true
                }
            }
        };
        if take {
            best = Some(c);
            best_dot = dot;
        }
    }
    best
}

fn radius(u: &Universe, id: ShipId) -> f32 {
    u.ships.get(id).and_then(|s| u.statics.ship(s.ship_type)).map_or(0.0, |st| st.header.coll.coll_sphere_size)
}

fn max_velocity(u: &Universe, id: ShipId) -> f32 {
    u.statics.ship(u.ships.ship(id).ship_type).map_or(0.0, |st| st.header.max_velocity)
}

fn scale_velocity(u: &mut Universe, id: ShipId, k: f32) {
    let v = &mut u.ships.ship_mut(id).posinfo.velocity;
    *v = Vector::new(st(ld(v.x) * ld(k)), st(ld(v.y) * ld(k)), st(ld(v.z) * ld(k)));
}

/// Halve a fast drift that is more than 30° off the heading.
fn damp_drift(u: &mut Universe, id: ShipId) {
    let s = u.ships.ship(id);
    let v = s.posinfo.velocity;
    if ld(DRIFT_SPEED) * ld(DRIFT_SPEED) < dist_sq(v, Vector::ZERO) {
        let h = s.heading();
        let n = v.normalized();
        let dot = ld(n.x) * ld(h.x) + ld(n.y) * ld(h.y) + ld(n.z) * ld(h.z);
        if dot <= ld(FACING) {
            scale_velocity(u, id, DAMP);
        }
    }
}

/// `RammingFrigateSetHeading` (0x5ba940).
fn set_heading(u: &mut Universe, id: ShipId, dir: Vector) {
    let statics = u.statics.clone();
    let s = u.ships.ship_mut(id);
    s.rotinfo.coordsys = hwc_math::Matrix::coord_sys_from_heading(dir.normalized());
    if let Some(stat) = statics.ship(s.ship_type) {
        crate::collision::update_coll_rect(s, stat);
    }
}

/// `RKOTurnToFace` (0x5beb40): snap to face `t` when more than 30° off.
fn turn_to_face(u: &mut Universe, id: ShipId, t: ShipId) {
    let p = u.ships.ship(id).posinfo.position;
    let tp = u.ships.ship(t).posinfo.position;
    let d = Vector::new(st(ld(tp.x) - ld(p.x)), st(ld(tp.y) - ld(p.y)), st(ld(tp.z) - ld(p.z))).normalized();
    let h = u.ships.ship(id).heading().normalized();
    if ld(d.x) * ld(h.x) + ld(d.y) * ld(h.y) + ld(d.z) * ld(h.z) <= ld(FACING) {
        set_heading(u, id, d);
    }
}

/// `RKOFlyTowards` (0x5be840): turn a little towards `p` and fly along the heading at full speed.
fn fly_towards(u: &mut Universe, id: ShipId, p: Vector) {
    let me = u.ships.ship(id).posinfo.position;
    let d = Vector::new(st(ld(p.x) - ld(me.x)), st(ld(p.y) - ld(me.y)), st(ld(p.z) - ld(me.z))).normalized();
    super::ramming::blend_heading_pub(u, id, d, FLEE_BLEND.0, FLEE_BLEND.1);
    let h = u.ships.ship(id).heading().normalized();
    let mv = max_velocity(u, id);
    u.ships.ship_mut(id).posinfo.velocity = Vector::new(st(ld(mv) * ld(h.x)), st(ld(mv) * ld(h.y)), st(ld(mv) * ld(h.z)));
}

/// `aitrackHeadingFunc(ship, heading, accuracy, 0, 0, 0)`.
fn track_heading(u: &mut Universe, id: ShipId, heading: Vector, accuracy: f32) -> bool {
    let statics = u.statics.clone();
    let tw = u.tweaks.clone();
    let dt = u.phys_time_elapsed;
    let s = u.ships.ship_mut(id);
    let Some(stat) = statics.ship(s.ship_type) else { return false };
    let mut h = heading;
    crate::aitrack::heading(s, stat, &tw, dt, &mut h, accuracy, 0.0, 0.0, 0)
}

fn stop(u: &mut Universe, id: ShipId) {
    u.ships.ship_mut(id).posinfo.velocity = Vector::ZERO;
}

fn autostab(u: &mut Universe, id: ShipId, on: bool) {
    u.ships.ship_mut(id).autostabilize_ship = on;
}

/// The RKO's `weapon` dock point in the world.
fn weapon_point(u: &Universe, id: ShipId) -> Vector {
    let s = u.ships.ship(id);
    let local = u
        .statics
        .ship(s.ship_type)
        .and_then(|st| st.dock.as_ref())
        .and_then(|dk| dk.find("weapon").and_then(|i| dk.points.get(i)))
        .map_or(Vector::ZERO, |p| p.position);
    let w = s.rotinfo.coordsys.mul_vec(local);
    let p = s.posinfo.position;
    Vector::new(st(ld(w.x) + ld(p.x)), st(ld(w.y) + ld(p.y)), st(ld(w.z) + ld(p.z)))
}

/// Whether the victim is still there and inside the world (else it is dropped).
fn target_ok(u: &mut Universe, id: ShipId) -> bool {
    let t = r(u, id).target;
    let ok = match t {
        None => true,
        Some(t) => u.ships.get(t).is_some_and(|ts| super::ramming::point_in_universe(u, ts.posinfo.position)),
    };
    if !ok {
        let r = r(u, id);
        r.target = None;
        r.state = state::IDLE;
    }
    ok
}

/// `RKOHouseKeep` (0x5bec00).
pub fn housekeep(u: &mut Universe, id: ShipId) {
    if spec(u, id).is_none() {
        // A saved game from before the RKO had its module.
        init(u, id);
    }
    damp_drift(u, id);
    if r(u, id).emp_needed == 0 {
        r(u, id).emp_needed = u.kas_naggarok_emp.unwrap_or(0) as u32;
    }
    let (flags, emps) = (u.ships.ship(id).special_flags2, u.ships.ship(id).disable.emp_count as u32);
    if flags & NAGGAROK_OFF != 0 && r(u, id).emp_needed <= emps {
        kill_meal(u, id);
        scale_velocity(u, id, DAMP);
        return;
    }
    // Inside the big gun's blast it lets go of its meal.
    let p = u.ships.ship(id).posinfo.position;
    let sp = spec(u, id).expect("RKO spec");
    if sp.state == state::CONSUMING && sp.warned && dist_sq(p, sp.danger) < ld(sp.danger_sq) {
        kill_meal(u, id);
    }
    if r(u, id).state != state::FACE {
        r(u, id).turning = false;
    }
    let order = u.ships.ship(id).command.and_then(|c| u.commands.get(c)).map_or(crate::command::order::NULL, |c| c.order);
    if order != crate::command::order::NULL {
        // Under orders it does as it is told.
        if order == crate::command::order::MOVE {
            damp_drift(u, id);
        }
        if r(u, id).state != state::IDLE {
            kill_meal(u, id);
            r(u, id).state = state::IDLE;
            autostab(u, id, true);
        }
    } else {
        if !r(u, id).fleeing {
            hunt(u, id);
        }
        // The beam follows the RKO's weapon point.
        if let Some(t) = r(u, id).target {
            if crate::consume::is_active(u, t) {
                let at = weapon_point(u, id);
                crate::consume::set_target(u, t, at);
            }
        }
        if r(u, id).fleeing {
            let now = u.total_time_elapsed;
            if r(u, id).flee_timer.expired(now) {
                r(u, id).fleeing = false;
            } else {
                let to = r(u, id).flee_to;
                let p = u.ships.ship(id).posinfo.position;
                if crate::shockwave::within_range_sq(p, to, ld(FLEE_ARRIVE) * ld(FLEE_ARRIVE)) {
                    let np = random_point(u);
                    r(u, id).flee_to = np;
                } else {
                    fly_towards(u, id, to);
                }
            }
        }
    }
    let now = u.total_time_elapsed;
    let r = r(u, id);
    if r.warned && r.warn_timer.expired(now) {
        r.warned = false;
    }
}

/// The state machine (`RKOHouseKeep` while not fleeing). States run on into the next in the
/// same update until one has to wait.
fn hunt(u: &mut Universe, id: ShipId) {
    let now = u.total_time_elapsed;
    loop {
        let st_now = r(u, id).state;
        match st_now {
            state::IDLE | state::SEARCH => {
                r(u, id).state = state::SEARCH;
                if now < r(u, id).next_search {
                    return;
                }
                r(u, id).target = None;
                r(u, id).next_search = st(ld(now) + ld(SEARCH_EVERY));
                let t = search(u, id);
                r(u, id).target = t;
                if t.is_none() {
                    return;
                }
                r(u, id).state = 3;
            }
            2 => r(u, id).state = 3,
            3 => {
                let t = r(u, id).target.expect("target");
                let tp = u.ships.ship(t).posinfo.position;
                let p = u.ships.ship(id).posinfo.position;
                let off = Vector::new(st(ld(tp.x) - ld(p.x)), st(ld(tp.y) - ld(p.y)), st(ld(tp.z) - ld(p.z)));
                let dist = hwc_math::fastmath::fsqrt(dist_sq(off, Vector::ZERO));
                let inv = 1.0 / dist;
                let h = Vector::new(st(inv * ld(off.x)), st(inv * ld(off.y)), st(inv * ld(off.z)));
                let back = -(ld(radius(u, id)) + ld(radius(u, t)) + 10.0);
                let approach = Vector::new(st(back * ld(h.x) + ld(tp.x)), st(back * ld(h.y) + ld(tp.y)), st(back * ld(h.z) + ld(tp.z)));
                {
                    let r = r(u, id);
                    r.target_pos = tp;
                    r.offset = off;
                    r.dist = st(dist);
                    r.heading = h;
                    r.approach = approach;
                }
                let statics = u.statics.clone();
                let tw = u.tweaks.clone();
                let dt = u.phys_time_elapsed;
                let s = u.ships.ship_mut(id);
                if let Some(stat) = statics.ship(s.ship_type) {
                    crate::aitrack::zero_velocity(s, stat, &tw, dt);
                }
                r(u, id).state = state::FACE;
            }
            state::FACE => {
                autostab(u, id, false);
                stop(u, id);
                if !target_ok(u, id) {
                    return;
                }
                let h = r(u, id).heading;
                if !track_heading(u, id, h, FACE_ACCURACY) {
                    if !r(u, id).turning {
                        r(u, id).turning = true;
                        r(u, id).turn_timer.start(now, TURN_TIMEOUT);
                    }
                    if !r(u, id).turn_timer.expired(now) {
                        return;
                    }
                    set_heading(u, id, h);
                }
                r(u, id).state = 5;
            }
            5 => {
                autostab(u, id, true);
                r(u, id).state = 6;
            }
            6 => {
                let r = r(u, id);
                r.pause_start = now;
                r.pause_end = st(ld(r.dist) * ld(PAUSE_PER_UNIT) + ld(now));
                r.state = state::PAUSE;
            }
            state::PAUSE => {
                stop(u, id);
                autostab(u, id, false);
                let r = r(u, id);
                if (ld(now) - ld(r.pause_start)) / (ld(r.pause_end) - ld(r.pause_start)) < 1.0 {
                    return;
                }
                r.state = 8;
            }
            8 => {
                autostab(u, id, true);
                r(u, id).state = 9;
            }
            9 => {
                autostab(u, id, false);
                r(u, id).state = state::APPROACH;
            }
            state::APPROACH => {
                autostab(u, id, false);
                if !target_ok(u, id) {
                    return;
                }
                let (h, approach, off) = {
                    let r = r(u, id);
                    (r.heading, r.approach, r.offset)
                };
                track_heading(u, id, h, APPROACH_ACCURACY);
                let p = u.ships.ship(id).posinfo.position;
                let rem = Vector::new(st(ld(approach.x) - ld(p.x)), st(ld(approach.y) - ld(p.y)), st(ld(approach.z) - ld(p.z)));
                if let Some(t) = r(u, id).target {
                    let tp = u.ships.ship(t).posinfo.position;
                    if dist_sq(tp, p) < ld(SLOW_DIST_SQ) {
                        scale_velocity(u, t, SLOW_DAMP);
                        crate::disable::apply_field_slowdown(u, t, SLOW_TIME, SLOW_TIME);
                    }
                }
                if ld(APPROACH_DIST) * ld(APPROACH_DIST) < dist_sq(rem, Vector::ZERO) {
                    let n = rem.normalized();
                    let mv = max_velocity(u, id);
                    u.ships.ship_mut(id).posinfo.velocity = Vector::new(st(ld(mv) * ld(n.x)), st(ld(mv) * ld(n.y)), st(ld(mv) * ld(n.z)));
                    return;
                }
                // Overshot: put it on the approach point.
                if ld(rem.x) * ld(off.x) + ld(rem.y) * ld(off.y) + ld(rem.z) * ld(off.z) <= 0.0 {
                    crate::base::set_ship_position(u, id, approach);
                }
                stop(u, id);
                r(u, id).state = 11;
            }
            11 => {
                autostab(u, id, true);
                r(u, id).state = 12;
            }
            12 => r(u, id).state = state::CHECK,
            state::CHECK => {
                if !target_ok(u, id) {
                    return;
                }
                let Some(t) = r(u, id).target else {
                    r(u, id).state = state::IDLE;
                    return;
                };
                let tp = u.ships.ship(t).posinfo.position;
                if ld(MOVED_SQ) < dist_sq(tp, r(u, id).target_pos) {
                    r(u, id).state = state::IDLE;
                    return;
                }
                r(u, id).state = 14;
            }
            14 => r(u, id).state = 15,
            15 => start_meal(u, id),
            state::CONSUMING => {
                let Some(t) = r(u, id).target else { return };
                let progress = crate::consume::progress(u, t).min(1.0);
                scale_velocity(u, id, DAMP);
                let gets = u.statics.ship(u.ships.ship(t).ship_type).map_or(0, |st| st.rko_gets_missiles);
                while ld(r(u, id).given as f32) < ld(gets as f32) * progress {
                    let r = r(u, id);
                    r.given += 1;
                    r.missiles += 1;
                }
                if crate::consume::progress(u, t) < 1.0 {
                    return;
                }
                r(u, id).state = state::DONE;
            }
            _ => {
                // state::DONE: the meal is gone; flee.
                if let Some(t) = r(u, id).target {
                    crate::damage::really_delete_ship(u, t);
                }
                autostab(u, id, true);
                let s = u.ships.ship(id);
                let (p, h) = (s.posinfo.position, s.heading());
                let to = Vector::new(st(ld(h.x) * ld(FLEE_DIST) + ld(p.x)), st(ld(h.y) * ld(FLEE_DIST) + ld(p.y)), st(ld(h.z) * ld(FLEE_DIST) + ld(p.z)));
                let r = r(u, id);
                r.target = None;
                r.state = state::IDLE;
                r.fleeing = true;
                r.flee_to = to;
                let time = if r.ate_taiidan { WANDER_TIME_TAIIDAN } else { WANDER_TIME };
                r.flee_timer.start(now, time);
                return;
            }
        }
    }
}

/// State 15 (`RKO_CONSUME_INIT`): the victim is switched off, dropped from its orders, clamped
/// to the RKO and the beam starts.
fn start_meal(u: &mut Universe, id: ShipId) {
    let Some(t) = r(u, id).target else { return };
    autostab(u, id, false);
    u.ships.ship_mut(id).rotinfo.rotspeed = Vector::ZERO;
    crate::base::set_disable_reason(u.ships.ship_mut(t), true, 0xb);
    crate::command::remove_ships_from_doing_stuff(u, &[t]);
    let at = weapon_point(u, id);
    let eat = u.statics.ship(u.ships.ship(t).ship_type).map_or(0.0, |st| st.rko_eat_me_time);
    crate::consume::start(u, t, at, if 0.0 < eat { eat } else { DEFAULT_EAT_TIME });
    r(u, id).given = 0;
    r(u, id).state = state::CONSUMING;
    super::dreadnought::release_docked_ships(u, t);
    super::ramming::stop_pushing(u, t);
    turn_to_face(u, id, t);
    if crate::clamp::host_of(u, t).is_none() {
        crate::clamp::clamp_obj_to_obj(u, t, id);
    }
    r(u, id).ate_taiidan = u.ships.ship(t).ship_race == ShipRace::Taiidan;
}

/// The consuming loop's sound state.
pub fn consuming(u: &Universe, id: ShipId) -> bool {
    spec(u, id).is_some_and(|r| r.state == state::CONSUMING)
}
