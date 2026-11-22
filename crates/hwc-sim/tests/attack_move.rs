//! Attacking on the move and the strike craft holding pattern, over the real game data
//! (`HWC_GAME_DIR` or `HWC_EXTRACTED_DIR`; skipped when neither is set).
//!
//! * `ChangeOrderToMove` (0x441ba0): a capital ship ordered to move while attacking keeps its
//!   attack (`COMMAND_MASK_ATTACKING_AND_MOVING`) and fires as it flies; once the targets are
//!   left behind (`movingAttackTurnsIntoMoveCommandDistance`) it takes a plain move.
//! * `processAttackToDo` / `clHoldingPattern`: strike craft that run out of targets outside a
//!   formation form up in deltas and fly the holding pattern.

use std::sync::{Arc, OnceLock};

use hwc_formats::big::BigArchive;
use hwc_math::Vector;
use hwc_sim::command::{attr, order};
use hwc_sim::harness::{Order, Run, Scenario, Spawn};
use hwc_sim::statics::{DataSource, DirSource, LoadOptions, ShipRace, ShipType, StaticWorld};
use hwc_sim::{ShipId, SimTweaks};

struct Data {
    statics: Arc<StaticWorld>,
    tweaks: SimTweaks,
}

fn load() -> Option<Data> {
    let src: Box<dyn DataSource> = if let Ok(dir) = std::env::var("HWC_EXTRACTED_DIR") {
        Box::new(DirSource::new(dir).ok()?)
    } else if let Ok(dir) = std::env::var("HWC_GAME_DIR") {
        Box::new(BigArchive::open(std::path::Path::new(&dir).join("cataclysm.big")).ok()?)
    } else {
        return None;
    };
    let statics = Arc::new(StaticWorld::load_from(src.as_ref(), LoadOptions::default()));
    let tweaks = SimTweaks::load(src.as_ref());
    Some(Data { statics, tweaks })
}

fn data() -> Option<&'static Data> {
    static DATA: OnceLock<Option<Data>> = OnceLock::new();
    DATA.get_or_init(load).as_ref()
}

fn scenario(name: &'static str, spawns: Vec<Spawn>, orders: Vec<(u32, Order)>) -> Scenario {
    Scenario { name, players: vec![ShipRace::Somtaaw, ShipRace::Taiidan], spawns, orders, resources: Vec::new(), resource_units: Vec::new() }
}

/// A destroyer attacking a sturdy target is told to fly past it: it keeps its attack order,
/// moves, and the target keeps taking damage on the way; far beyond, the attack turns into a
/// plain move and the destroyer reaches its waypoint.
#[test]
fn capital_ships_keep_firing_while_moving() {
    let Some(d) = data() else { return };
    let spawns = vec![
        Spawn { ship_type: ShipType::sDestroyer, player: 0, position: Vector::new(-3000.0, 0.0, 0.0) },
        Spawn { ship_type: ShipType::tResourceCollector, player: 1, position: Vector::new(0.0, 1500.0, 0.0) },
    ];
    let dest = Vector::new(40000.0, 0.0, 0.0);
    let sc = scenario(
        "attack_move",
        spawns,
        vec![(10, Order::Attack { ships: vec![0], targets: vec![1] }), (200, Order::Move { ships: vec![0], mode: 0, waypoints: vec![dest] })],
    );
    let mut run = Run::new(d.statics.clone(), d.tweaks.clone(), sc).unwrap();
    let (me, target): (ShipId, ShipId) = (run.ids[0], run.ids[1]);
    let (mut moving_ticks, mut hits_while_moving, mut turned_to_move) = (0, 0, false);
    for tick in 0..6000 {
        if let Some(t) = run.universe.ships.get_mut(target) {
            // Never dies, never moves: what matters is that it is hit.
            t.health = t.health.max(1.0e6);
            t.posinfo.velocity = Vector::ZERO;
        }
        let before = run.universe.ship(target).map_or(0.0, |t| t.health);
        run.step();
        let u = &run.universe;
        let Some(c) = u.ship(me).and_then(|s| s.command).and_then(|c| u.commands.get(c)) else { continue };
        if tick > 200 && c.order == order::ATTACK {
            assert_ne!(c.attributes & attr::ATTACKING_AND_MOVING, 0, "the move kept the attack");
            moving_ticks += 1;
            let after = u.ship(target).map_or(0.0, |t| t.health);
            if after < before {
                hits_while_moving += 1;
            }
        }
        if tick > 200 && c.order == order::MOVE && c.attributes & attr::ATTACKING_AND_MOVING == 0 {
            turned_to_move = true;
        }
    }
    let pos = run.universe.ship(me).unwrap().posinfo.position;
    println!("attack-move: {moving_ticks} updates attacking on the move, {hits_while_moving} with hits; plain move {turned_to_move}; at {pos:?}");
    assert!(moving_ticks > 100, "attacked on the move for {moving_ticks} updates");
    assert!(hits_while_moving > 0, "fired while moving");
    assert!(turned_to_move, "the attack became a move once the target was left behind");
    assert!((pos - dest).mag_sq().sqrt() < 3000.0, "reached the waypoint, at {pos:?}");
}

/// Fighters that kill their target outside a formation form up in deltas (`clHoldingPattern`)
/// rather than each stopping where it is. (Only a formation flies the legs of
/// `processHoldingPattern`; `formation_attack` covers that.)
#[test]
fn strike_craft_fly_a_holding_pattern() {
    let Some(d) = data() else { return };
    let mut spawns: Vec<Spawn> = (0..4).map(|i| Spawn { ship_type: ShipType::sAcolyte, player: 0, position: Vector::new(-3000.0, i as f32 * 200.0, 0.0) }).collect();
    spawns.push(Spawn { ship_type: ShipType::tResourceCollector, player: 1, position: Vector::new(0.0, 0.0, 0.0) });
    let sc = scenario("holding_pattern", spawns, vec![(10, Order::Attack { ships: (0..4).collect(), targets: vec![4] })]);
    let mut run = Run::new(d.statics.clone(), d.tweaks.clone(), sc).unwrap();
    let ids: Vec<ShipId> = run.ids[..4].to_vec();
    let target = run.ids[4];
    let mut killed_at = None;
    let mut in_delta = 0;
    for tick in 0..3000u32 {
        if killed_at.is_none() && tick == 300 {
            if let Some(t) = run.universe.ships.get_mut(target) {
                t.health = 0.5;
            }
        }
        run.step();
        let u = &run.universe;
        if killed_at.is_none() && u.ship(target).is_none() {
            killed_at = Some(tick);
        }
        let Some(k) = killed_at else { continue };
        if tick < k + 20 {
            continue;
        }
        let Some(c) = u.ship(ids[0]).and_then(|s| s.command).and_then(|c| u.commands.get(c)) else { continue };
        if c.attributes & attr::FORMATION != 0 && c.formation.formation_type == hwc_sim::formation::kind::DELTA {
            in_delta += 1;
        }
    }
    println!("holding pattern: killed {killed_at:?}, in a delta for {in_delta} updates");
    assert!(killed_at.is_some());
    assert!(in_delta > 0, "the fighters formed a delta");
    // Each of the attack's commands (clAttack pairs interceptors up) forms its own delta.
    for &id in &ids {
        let u = &run.universe;
        let c = u.ship(id).and_then(|s| s.command).and_then(|c| u.commands.get(c)).expect("in a command");
        assert!(c.attributes & attr::FORMATION != 0 && c.formation.formation_type == hwc_sim::formation::kind::DELTA, "{id:?} is in a delta");
    }
}

/// `SetAIDepotShip` (Missions 2, 10, 12): in single player the computer player's salvagers tow
/// their prize to the depot the mission named, not the nearest one.
#[test]
fn computer_salvagers_tow_to_the_mission_depot() {
    let Some(d) = data() else { return };
    let depot_for = |named: bool| {
        let sc = Scenario {
            name: "ai_depot",
            players: vec![ShipRace::Somtaaw, ShipRace::Somtaaw, ShipRace::Derelict],
            spawns: vec![
                Spawn { ship_type: ShipType::sMothership, player: 0, position: Vector::new(-30000.0, 0.0, 0.0) },
                Spawn { ship_type: ShipType::sCarrier, player: 1, position: Vector::new(9000.0, 0.0, 0.0) },
                Spawn { ship_type: ShipType::sCarrier, player: 1, position: Vector::new(30000.0, 0.0, 0.0) },
                Spawn { ship_type: ShipType::sWorker, player: 1, position: Vector::new(4000.0, -300.0, 0.0) },
                Spawn { ship_type: ShipType::sWorker, player: 1, position: Vector::new(4000.0, 300.0, 0.0) },
                Spawn { ship_type: ShipType::dIonArrayFrigate, player: 2, position: Vector::new(6000.0, 0.0, 0.0) },
            ],
            orders: vec![(1, Order::Salvage { ships: vec![3, 4], targets: vec![5] })],
            resources: Vec::new(),
            resource_units: Vec::new(),
        };
        let mut run = Run::new(d.statics.clone(), d.tweaks.clone(), sc).unwrap();
        run.universe.single_player = true;
        for i in [3, 4] {
            run.universe.ships.ship_mut(run.ids[i]).upgrade_flags |= hwc_sim::upgrade::BIT_SALVAGE;
        }
        if named {
            run.universe.ai_depot = Some(run.ids[2]);
        }
        let salvager = run.ids[3];
        for _ in 0..16 * 120 {
            run.step();
            if let Some(dep) = run.universe.ship(salvager).and_then(|s| s.base.salvage.depot) {
                return (Some(dep), run.ids[1], run.ids[2]);
            }
        }
        (None, run.ids[1], run.ids[2])
    };
    let (depot, near, _) = depot_for(false);
    assert_eq!(depot, Some(near), "without a named depot the nearest one");
    let (depot, _, far) = depot_for(true);
    assert_eq!(depot, Some(far), "the mission's depot");
}

/// The fog-of-war check of `processAttackToDo`: an attack on a ship the player cannot see ends
/// (as if the target were gone); without fog of war it goes on.
#[test]
fn attacks_end_when_the_targets_are_in_the_fog() {
    let Some(d) = data() else { return };
    let attacking_after = |fog: bool| {
        let mut orders = vec![(10, Order::Attack { ships: vec![0], targets: vec![1] })];
        if fog {
            orders.insert(0, (0, Order::FogOfWar { player: 0 }));
        }
        let spawns = vec![
            Spawn { ship_type: ShipType::sDestroyer, player: 0, position: Vector::new(0.0, 0.0, 0.0) },
            Spawn { ship_type: ShipType::tResourceCollector, player: 1, position: Vector::new(60000.0, 0.0, 0.0) },
        ];
        let mut run = Run::new(d.statics.clone(), d.tweaks.clone(), scenario("attack_fog", spawns, orders)).unwrap();
        for _ in 0..40 {
            run.step();
        }
        let u = &run.universe;
        u.ship(run.ids[0]).and_then(|s| s.command).and_then(|c| u.commands.get(c)).is_some_and(|c| c.order == order::ATTACK)
    };
    assert!(attacking_after(false), "without fog the attack goes on");
    assert!(!attacking_after(true), "a target in the fog ends the attack");
}
