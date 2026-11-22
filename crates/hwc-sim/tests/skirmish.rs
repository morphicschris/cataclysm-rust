//! Multiplayer games on one machine (needs the game: `HWC_DATA_DIR` or `HWC_GAME_DIR`;
//! skipped when neither is set): every shipped map loads for every player count it takes,
//! with Somtaaw and Beast players, and a game runs to a winner.

use std::sync::{Arc, OnceLock};

use hwc_formats::gamedata::GameData;
use hwc_sim::mission::GameDataSource;
use hwc_sim::multiplayer::{mg, MpEvent};
use hwc_sim::skirmish::{game_type_index, game_types, map_list, skirmish_races, GameOptions, GameSetup, PlayerSetup, SkirmishRun};
use hwc_sim::statics::{LoadOptions, ShipRace, ShipType, StaticWorld};
use hwc_sim::SimTweaks;

struct Data {
    gd: GameData,
    statics: Arc<StaticWorld>,
    tweaks: SimTweaks,
}

fn data() -> Option<&'static Data> {
    static DATA: OnceLock<Option<Data>> = OnceLock::new();
    DATA.get_or_init(|| {
        let gd = match GameData::from_env() {
            Some(Ok(gd)) => gd,
            _ => {
                eprintln!("HWC_DATA_DIR / HWC_GAME_DIR not set; skipping");
                return None;
            }
        };
        let src = GameDataSource(&gd);
        let statics = Arc::new(StaticWorld::load_from(&src, LoadOptions::default()));
        let tweaks = SimTweaks::load(&src);
        Some(Data { gd, statics, tweaks })
    })
    .as_ref()
}

fn default_game(d: &Data) -> GameOptions {
    let src = GameDataSource(&d.gd);
    game_types(&src).into_iter().find(|g| g.name == "Default").expect("the Default game type").options()
}

fn setup(map: &str, races: &[ShipRace], options: GameOptions, seed: u32) -> GameSetup {
    GameSetup {
        map: map.to_string(),
        players: races.iter().enumerate().map(|(i, &race)| PlayerSetup { race, computer: i > 0 }).collect(),
        options,
        slots: None,
        seed,
        effects: false,
        local_player: 0,
        network: false,
    }
}

#[test]
fn the_game_types_and_maps_are_read() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let types = game_types(&src);
    let names: Vec<&str> = types.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Default", "I hate harvesting", "Bounty Hunter", "Carpe Diem"]);
    let def = types[0].options();
    assert_eq!(def.flags, mg::LAST_MOTHERSHIP | mg::HARVESTING_ENABLED | mg::RESEARCH_ENABLED | mg::UNIT_CAPS_ENABLED | mg::ALLOW_ALLIES | mg::HYPERSPACE);
    assert_eq!((def.starting_resources, def.injection_interval, def.injection_amount), (1, 14400, 2000));
    let carpe = types[3].options();
    assert_eq!(carpe.flags & (mg::CAPTURE_CAPITAL_SHIP | mg::RESEARCH_ENABLED | mg::RESOURCE_INJECTIONS), mg::CAPTURE_CAPITAL_SHIP | mg::RESOURCE_INJECTIONS);
    // Picking a type selects its button; a change away from every type selects "custom".
    for (i, g) in types.iter().enumerate() {
        assert_eq!(game_type_index(&types, &g.options()), i, "{}", g.name);
    }
    // "Bounty Hunter" leaves the injection settings as they were.
    let mut o = types[1].options();
    types[2].apply(&mut o);
    assert_eq!((o.injection_interval, o.bounty_size), (14400, 2));
    let mut custom = def.clone();
    custom.flags ^= mg::CRATES_ENABLED;
    assert_eq!(game_type_index(&types, &custom), types.len());

    let maps = map_list(&src);
    let names: Vec<(&str, usize)> = maps.iter().map(|m| (m.name.as_str(), m.max_players)).collect();
    assert_eq!(
        names,
        [
            ("Coldwar2", 2),
            ("TheGates3", 3),
            ("TrigsBones3", 3),
            ("Kristalzupacken4", 4),
            ("FerrousFaucets4", 4),
            ("TheAnvil6", 6),
            ("KiithKnox6", 6),
            ("Metro8", 8),
            ("Armed8", 8),
            ("ArmedDeux8", 8),
        ]
    );
}

/// Every map, every player count, Somtaaw first and Beast first: each player gets a
/// mothership of its race and a start fleet all of its race, at its own start position, and
/// the starting RUs of the game type.
#[test]
fn every_map_loads_for_every_player_count() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let options = default_game(d);
    let mut report = Vec::new();
    for map in map_list(&src) {
        for n in map.min_players..=map.max_players {
            for first in [ShipRace::Somtaaw, ShipRace::Beast] {
                let races = skirmish_races(first, n);
                let run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup(&map.name, &races, options.clone(), 7 + n as u32))
                    .unwrap_or_else(|e| panic!("{} with {n}: {e}", map.name));
                let u = &run.universe;
                let mut motherships = Vec::new();
                for (p, &race) in races.iter().enumerate() {
                    let ms = u.base.players[p].mothership.unwrap_or_else(|| panic!("{} with {n}: player {p} has no mothership", map.name));
                    let ms_type = u.ships.ship(ms).ship_type;
                    let want = if race == ShipRace::Somtaaw { ShipType::sMothership } else { ShipType::bMothership };
                    assert_eq!(ms_type, want, "{} with {n}: player {p}'s mothership", map.name);
                    motherships.push(u.ships.ship(ms).posinfo.position);
                    let fleet: Vec<_> = u.ship_list.iter().map(|&id| u.ships.ship(id)).filter(|s| s.player == p).collect();
                    assert!(fleet.len() > 1, "{} with {n}: player {p} has only {} ships", map.name, fleet.len());
                    for s in &fleet {
                        let r = u.statics.ship(s.ship_type).map(|st| st.ship_race);
                        assert_eq!(r, Some(race), "{} with {n}: player {p} has a {}", map.name, s.ship_type);
                    }
                    // Medium resources, five times as much for computer players (harvesting on).
                    let rus = u.base.players[p].resource_units;
                    assert_eq!(rus, if p == 0 { 2500 } else { 12500 }, "{} with {n}: player {p}'s RUs", map.name);
                }
                // Nobody shares a start position.
                for a in 0..n {
                    for b in a + 1..n {
                        let (pa, pb) = (motherships[a], motherships[b]);
                        let d2 = (pa.x - pb.x).powi(2) + (pa.y - pb.y).powi(2) + (pa.z - pb.z).powi(2);
                        assert!(d2 > 1000.0 * 1000.0, "{} with {n}: players {a} and {b} start together", map.name);
                    }
                }
                if first == ShipRace::Somtaaw {
                    report.push(format!("{} x{n}: {} ships, slots {:?}", map.name, u.ship_list.len(), &run.slots[..map.max_players]));
                }
                for w in &run.level.warnings {
                    if !w.contains("not modelled") {
                        report.push(format!("  {} x{n}: {w}", map.name));
                    }
                }
            }
        }
    }
    println!("{}", report.join("\n"));
}

/// The game runs, and a short game ends: player 1's mothership is destroyed with
/// "last mothership" on, its ships are disabled to blow up, player 0 is declared the winner
/// `WAIT_TIME_TO_WIN` later and the game ends after `WAIT_TIME_TO_QUIT`.
#[test]
fn losing_the_mothership_loses_the_game() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], default_game(d), 1)).expect("start");
    for _ in 0..16 * 5 {
        run.step();
    }
    let u = &mut run.universe;
    let ms = u.base.players[1].mothership.expect("player 1's mothership");
    u.ships.ship_mut(ms).health = 0.0;
    hwc_sim::damage::add_ship_to_delete_list(u, ms, -1);
    let mut events = Vec::new();
    let mut steps = 0;
    while !run.over() && steps < 16 * 60 {
        run.step();
        steps += 1;
        events.extend(run.universe.mp.events.drain(..));
    }
    println!("events: {events:?} after {steps} steps");
    assert!(events.contains(&MpEvent::PlayerDefeated { player: 1, how: 0 }), "{events:?}");
    assert_eq!(run.winners(), Some(1), "player 0 wins");
    assert!(run.over(), "the game ends");
    let u = &run.universe;
    assert_eq!(u.base.players[1].state, 1);
    assert_eq!(u.base.players[0].state, 0);
    // The loser's ships careen to their deaths.
    let left: Vec<_> = u.ship_list.iter().map(|&id| u.ships.ship(id)).filter(|s| s.player == 1).collect();
    assert!(left.iter().all(|s| s.death_time > 0.0), "every ship of the loser is set to blow up");
}

/// Resource injections and the lump sum arrive when the game type says.
#[test]
fn resource_injections_arrive() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.flags |= mg::RESOURCE_INJECTIONS | mg::RESOURCE_LUMP_SUM;
    options.flags &= !mg::HARVESTING_ENABLED;
    options.injection_interval = 160;
    options.injection_amount = 700;
    options.lump_sum_time = 240;
    options.lump_sum_amount = 3000;
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup("Coldwar2", &[ShipRace::Beast, ShipRace::Somtaaw], options, 2)).expect("start");
    let before = run.universe.base.players[0].resource_units;
    let mut got = Vec::new();
    for _ in 0..250 {
        run.step();
        let now = run.universe.update_counter;
        got.extend(run.universe.mp.events.drain(..).filter_map(|e| match e {
            MpEvent::ResourcesInjected { amount } => Some((now, amount)),
            _ => None,
        }));
    }
    assert_eq!(got, [(160, 700), (240, 3000)]);
    assert_eq!(run.universe.base.players[0].resource_units, before + 3700);
}

/// "Carpe Diem" (capture the capital ship, research off): every player gets a Hive Frigate of
/// its race and knows every technology.
#[test]
fn carpe_diem_gives_a_hive_frigate() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let carpe = game_types(&src).into_iter().find(|g| g.name == "Carpe Diem").expect("Carpe Diem").options();
    let run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup("TheGates3", &[ShipRace::Somtaaw, ShipRace::Beast, ShipRace::Somtaaw], carpe, 3)).expect("start");
    let u = &run.universe;
    for (p, t) in [(0, ShipType::sHiveFrigate), (1, ShipType::bHiveFrigate), (2, ShipType::sHiveFrigate)] {
        assert!(u.ship_list.iter().any(|&id| u.ships.ship(id).player == p && u.ships.ship(id).ship_type == t), "player {p} has a {t}");
        assert_eq!(u.base.players[p].tech.mode, hwc_sim::base::Techs::MODE_ALL, "player {p} knows everything");
    }
}

/// A whole game under scripted orders: player 0 builds Acolytes at its mothership and sends a
/// strike force of destroyers and multi-beam frigates at player 1's mothership, which is
/// destroyed; player 0 wins and the game ends.
#[test]
fn a_scripted_game_runs_to_a_winner() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.flags &= !mg::RESEARCH_ENABLED;
    // Both players human: a computer player would defend its mothership.
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 5);
    for p in &mut s.players {
        p.computer = false;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let u = &mut run.universe;
    let ms0 = u.base.players[0].mothership.expect("mothership 0");
    let ms1 = u.base.players[1].mothership.expect("mothership 1");
    u.base.players[0].resource_units = 20_000;
    let queued = hwc_sim::construction::queue_build(u, ms0, ShipType::sAcolyte, 5);
    assert_eq!(queued, 5, "the mothership takes the Acolytes");
    let at = u.ships.ship(ms0).posinfo.position;
    let mut force = Vec::new();
    for (i, t) in [ShipType::sDestroyer, ShipType::sDestroyer, ShipType::sDestroyer, ShipType::sDestroyer, ShipType::sMultiBeamFrigate, ShipType::sMultiBeamFrigate].into_iter().enumerate() {
        let p = hwc_math::Vector::new(at.x + 1500.0 + 600.0 * i as f32, at.y, at.z + 1500.0);
        let id = u.add_ship(t, 0, p, None).expect("ship");
        hwc_sim::upgrade::apply_upgrades(u, id);
        force.push(id);
    }
    // Orders go to ships in the collision blobs, which take them in at the next update.
    for _ in 0..8 {
        run.step();
    }
    hwc_sim::command::cl_attack(&mut run.universe, &force, &[ms1]);
    let mut events = Vec::new();
    let mut steps = 0u32;
    while !run.over() && steps < 16 * 60 * 20 {
        run.step();
        steps += 1;
        events.extend(run.universe.mp.events.drain(..));
    }
    let u = &run.universe;
    let acolytes = u.ship_list.iter().filter(|&&id| u.ships.ship(id).player == 0 && u.ships.ship(id).ship_type == ShipType::sAcolyte).count();
    println!("after {:.0} s: events {events:?}; player 0 has {acolytes} Acolytes, {} RUs", steps as f32 / 16.0, u.base.players[0].resource_units);
    assert!(acolytes >= 5, "the Acolytes were built");
    assert_eq!(run.winners(), Some(1), "player 0 wins");
    assert!(run.over());
}

/// Crates: one appears between the players when its check comes round, and the first ship to
/// reach it claims what is inside for its player.
#[test]
fn a_crate_appears_and_is_claimed() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.flags |= mg::CRATES_ENABLED;
    // No computer players: nothing else spends or builds while the crate is watched.
    let mut s = setup("Kristalzupacken4", &[ShipRace::Somtaaw, ShipRace::Beast, ShipRace::Somtaaw], options, 9);
    for p in &mut s.players {
        p.computer = false;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let tw = run.universe.mp.crates.tweaks;
    assert_eq!((tw.add_check_time, tw.expiry_time, tw.add_prob, tw.min_rus), (240.0, 420.0, 0.25, 2000), "Crates.script is read");
    run.universe.mp.crates.tweaks.add_check_time = 2.0;
    run.universe.mp.crates.tweaks.add_prob = 0.0;
    let mut appeared = None;
    for _ in 0..16 * 3 {
        run.step();
        for e in run.universe.mp.events.drain(..) {
            if let MpEvent::CrateAppeared { position } = e {
                appeared = Some(position);
            }
        }
    }
    run.universe.mp.crates.tweaks.add_check_time = 240.0;
    let at = appeared.expect("a crate appeared");
    assert_eq!(run.universe.mp.crates.list.len(), 1);
    // Player 2's first recon goes straight to it.
    let u = &mut run.universe;
    let scout = u.ship_list.iter().copied().find(|&id| u.ships.ship(id).player == 2 && u.ships.ship(id).ship_type == ShipType::sRecon).expect("a recon");
    hwc_sim::base::set_ship_position(u, scout, at);
    let before = (u.base.players[2].resource_units, u.ship_list.len(), u.base.players[2].tech);
    let mut found = None;
    for _ in 0..80 {
        run.step();
        for e in run.universe.mp.events.drain(..) {
            if let MpEvent::CrateFound { player, reward, .. } = e {
                found = Some((player, reward));
            }
        }
    }
    let (player, reward) = found.expect("the crate was found");
    println!("crate at {at:?}: {reward:?}");
    assert_eq!(player, 2);
    assert!(run.universe.mp.crates.list.is_empty());
    let u = &run.universe;
    match reward {
        hwc_sim::crates::Reward::Resources(n) => {
            assert!((2000..=10000).contains(&n));
            assert_eq!(u.base.players[2].resource_units, before.0 + n);
        }
        hwc_sim::crates::Reward::Ships { ship_type, count } => {
            assert_eq!(u.ship_list.len(), before.1 + count as usize, "{count} {ship_type} given");
        }
        hwc_sim::crates::Reward::Technology(t) => {
            assert!(!before.2.contains(t) && u.base.players[2].tech.contains(t));
        }
    }
}

/// Computer players against each other: they build resourcers and harvest, ask for the
/// Somtaaw mothership's modules and research.
#[test]
fn computer_players_build_and_harvest() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    for slider in [10u8, 50, 90] {
        let mut options = default_game(d);
        options.cpu_difficulty = slider;
        let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 11);
        for p in &mut s.players {
            p.computer = true;
        }
        let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
        let count = |run: &SkirmishRun, p: usize, t: ShipType| run.universe.ship_list.iter().filter(|&&id| run.universe.ships.ship(id).player == p && run.universe.ships.ship(id).ship_type == t).count();
        let workers0 = (count(&run, 0, ShipType::sWorker), count(&run, 1, ShipType::bWorker));
        for _ in 0..16 * 60 * 6 {
            run.step();
        }
        let u = &run.universe;
        let workers = (count(&run, 0, ShipType::sWorker), count(&run, 1, ShipType::bWorker));
        let collected: Vec<i32> = (0..2).map(|p| u.base.stats.players.get(p).map_or(0, |s| s.ru_collected)).collect();
        let modules: Vec<(ShipType, bool)> = u.ship_list.iter().map(|&id| u.ships.ship(id)).filter(|s| s.player == 0 && matches!(s.ship_type, ShipType::sMothershipDockingBay | ShipType::sMothershipMicro | ShipType::sMothershipSpecial | ShipType::sMothershipWeapons | ShipType::sMothershipArmour | ShipType::sMothershipSupport)).map(|s| (s.ship_type, s.special_flags2 & hwc_sim::base::special2::UNDER_CONSTRUCTION == 0)).collect();
        let research: Vec<usize> = (0..2).map(|p| u.base.players[p].topics.len() + u.base.players[p].tech.has.iter().filter(|&&h| h == 1).count()).collect();
        println!("slider {slider}: workers {workers0:?} -> {workers:?}, collected {collected:?}, RUs {:?}, Somtaaw modules {modules:?}, research {research:?}", (0..2).map(|p| u.base.players[p].resource_units).collect::<Vec<_>>());
        assert!(workers.0 > workers0.0 && workers.1 > workers0.1, "both build resourcers");
        assert!(collected[0] > 0 && collected[1] > 0, "both harvest");
        assert!(modules.iter().any(|&(t, done)| t == ShipType::sMothershipDockingBay && done), "the Somtaaw computer player finishes its docking bay: {modules:?}");

    }
}

/// Computer players against each other: the attack manager's teams get their ships, wait in
/// a temporary guard, then the armada goes after the enemy.
#[test]
fn computer_players_attack() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    for slider in [10u8, 90] {
        let mut options = default_game(d);
        options.cpu_difficulty = slider;
        // Without research every ship can be built from the start.
        options.flags &= !hwc_sim::multiplayer::mg::RESEARCH_ENABLED;
        let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 11);
        for p in &mut s.players {
            p.computer = true;
        }
        let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
        let mut attacked = [false; 2];
        let mut teams_with_ships = [0usize; 2];
        for minute in 0..20 {
            for _ in 0..16 * 60 {
                run.step();
                let u = &run.universe;
                for &id in &u.ship_list {
                    let sh = u.ships.ship(id);
                    if sh.player > 1 {
                        continue;
                    }
                    let Some(c) = sh.command.and_then(|c| u.commands.get(c)) else { continue };
                    if c.order == hwc_sim::command::order::ATTACK && c.attack_targets.iter().any(|&t| u.ships.get(t).is_some_and(|x| x.player != sh.player && x.player < 2)) {
                        attacked[sh.player] = true;
                    }
                }
            }
            let u = &run.universe;
            for p in 0..2 {
                let a = u.ai.players[p].as_ref().unwrap();
                let teams: Vec<String> = a.attack.teams.iter().flatten().filter_map(|&t| u.ai.teams[t].as_ref()).map(|(_, t)| format!("{}:{:?}", t.ships.len(), t.current.map(|c| t.moves[c].move_type()))).collect();
                teams_with_ships[p] = teams_with_ships[p].max(a.attack.teams.iter().flatten().filter_map(|&t| u.ai.teams[t].as_ref()).filter(|(_, t)| !t.ships.is_empty()).count());
                let var = hwc_sim::ai::team::var_get(u, &a.attack.var);
                println!("slider {slider} min {minute} p{p}: ships {} RUs {} var {var} armada {:?} teams {teams:?} requests {:?}", u.ship_list.iter().filter(|&&id| u.ships.ship(id).player == p).count(), u.base.players[p].resource_units, a.attack.armada_targets.len(), a.requests[0].iter().map(|r| (r.ship_type, r.num)).collect::<Vec<_>>());
            }
        }
        println!("slider {slider}: attacked {attacked:?}, teams with ships {teams_with_ships:?}");
        assert!(teams_with_ships.iter().all(|&n| n > 0), "both form attack teams");
        assert!(attacked.iter().any(|&a| a), "a computer player attacks");
    }
}

/// The computer player's defence: escorts for its resourcers, and when enemy frigates attack
/// its mothership its ships go after them.
#[test]
fn a_computer_player_defends_its_mothership() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.flags &= !mg::RESEARCH_ENABLED;
    options.cpu_difficulty = 50;
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 7)).expect("start");
    // The computer player builds up for four minutes.
    for _ in 0..16 * 60 * 4 {
        run.step();
    }
    let escorts = {
        let u = &run.universe;
        let a = u.ai.players[1].as_ref().unwrap();
        a.defense.teams.iter().filter(|&&t| u.ai.teams[t].as_ref().is_some_and(|(_, tm)| tm.moves.iter().any(|m| matches!(m.kind, hwc_sim::ai::team::MoveKind::GuardShips { .. })))).count()
    };
    let u = &mut run.universe;
    let ms1 = u.base.players[1].mothership.expect("mothership 1");
    let at = u.ships.ship(ms1).posinfo.position;
    let mut force = Vec::new();
    for i in 0..4 {
        let p = hwc_math::Vector::new(at.x + 2500.0 + 600.0 * i as f32, at.y, at.z + 2500.0);
        let id = u.add_ship(ShipType::sMultiBeamFrigate, 0, p, None).expect("ship");
        force.push(id);
    }
    for _ in 0..8 {
        run.step();
    }
    hwc_sim::command::cl_attack(&mut run.universe, &force, &[ms1]);
    let mut defended = false;
    let mut attackers_seen = false;
    for _ in 0..16 * 60 * 2 {
        run.step();
        let u = &run.universe;
        attackers_seen |= !u.ai.players[1].as_ref().unwrap().defense.mothership_attackers.is_empty();
        defended |= u.ship_list.iter().any(|&id| {
            let s = u.ships.ship(id);
            s.player == 1 && s.command.and_then(|c| u.commands.get(c)).is_some_and(|c| c.order == hwc_sim::command::order::ATTACK && c.attack_targets.iter().any(|t| force.contains(t)))
        });
        if defended {
            break;
        }
    }
    let u = &run.universe;
    let a = u.ai.players[1].as_ref().unwrap();
    println!("escorts {escorts}, attackers seen {attackers_seen}, defended {defended}, defence teams {:?}, mothership team {:?}", a.defense.teams, a.defense.mothership_team);
    assert!(attackers_seen, "the computer player sees its mothership attacked");
    assert!(defended, "its ships attack the attackers");
}

/// Bounties (`calculatePlayerBounties`, `bountyShipWasKilled`): with bounties on, each player's
/// is worked out from the fleets' value and the RUs held, and a ship destroyed by another
/// player's weapons pays that player its owner's bounty in hundredths of its cost.
#[test]
fn bounties_are_worked_out_and_paid() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.bounty_size = 1;
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 3);
    for p in &mut s.players {
        p.computer = false;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    for _ in 0..4 {
        run.step();
    }
    let b = run.universe.mp.bounties.clone();
    println!("bounties {b:?}, base {}", run.universe.mp.bounty_base);
    assert!(run.universe.mp.bounty_base > 0, "the medium size from tweak.script");
    assert!(b.iter().all(|&x| x > 0), "{b:?}");
    let u = &mut run.universe;
    let victim = u.ship_list.iter().copied().find(|&id| {
        let s = u.ships.ship(id);
        s.player == 1 && u.base.players[1].mothership != Some(id) && s.flags & hwc_sim::object::sof::HIDE == 0 && s.flags2 & 4 == 0 && u.statics.ship(s.ship_type).is_some_and(|st| st.build_cost > 0 && st.ship_class != Some(hwc_sim::statics::ShipClass::Component))
    });
    let Some(victim) = victim else { return };
    let cost = u.statics.ship(u.ships.ship(victim).ship_type).unwrap().build_cost;
    let before = u.base.players[0].resource_units;
    let hp = u.ships.ship(victim).health;
    assert!(hwc_sim::damage::apply_damage_to_target(u, victim, hp + 1.0, 0, 0x29a, 0, None), "it dies");
    let paid = u.base.players[0].resource_units - before;
    let expect = (f64::from(b[1]) * f64::from(0.01f32) * f64::from(cost)) as i32;
    println!("paid {paid} for a ship of cost {cost} at bounty {}", b[1]);
    assert_eq!(paid, expect);
    assert_eq!(u.base.stats.players[0].ru_bounty, expect);
}

/// `clMpHyperspace` / `processMpHyperspaceingToDo`: the mothership jumps, the player pays
/// `hyperspaceCost`, the ship waits in the ether and comes out at the destination, free to
/// take orders again.
#[test]
fn a_mothership_jumps_through_hyperspace() {
    use hwc_math::Vector;
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let options = default_game(d);
    assert!(options.flags & mg::HYPERSPACE != 0);
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 5);
    for p in &mut s.players {
        p.computer = false;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    for _ in 0..4 {
        run.step();
    }
    let u = &mut run.universe;
    let ms = u.base.players[0].mothership.expect("mothership");
    let from = u.ships.ship(ms).posinfo.position;
    let to = from + Vector::new(20000.0, 0.0, 0.0);
    let cost = hwc_sim::mp_hyperspace::jump_cost(u, &[ms], from, to).expect("a mothership can jump");
    // mincost 2400 + (20000 - 3000) * 0.4 (the f32 positions round the distance a little).
    assert!((9199..=9200).contains(&cost), "{cost}");
    u.base.players[0].resource_units = 20000;
    hwc_sim::orders::apply(u, 0, &hwc_sim::orders::Order::MpHyperspace { ships: vec![ms], from, to }, None);
    assert_eq!(u.base.players[0].resource_units, 20000 - cost);
    assert!(u.ships.ship(ms).base.disabled, "no orders while jumping");
    let mut went = false;
    for _ in 0..16 * 120 {
        run.step();
        let s = run.universe.ships.ship(ms);
        went |= s.flags & hwc_sim::object::sof::HYPERSPACE != 0;
        if went && s.flags & hwc_sim::object::sof::HYPERSPACE == 0 && !s.base.disabled {
            break;
        }
    }
    let u = &run.universe;
    let s = u.ships.ship(ms);
    assert!(went, "it went into hyperspace");
    assert!(!s.base.disabled && s.flags & hwc_sim::object::sof::HYPERSPACE == 0, "it came out");
    let p = s.posinfo.position;
    let off = ((p.x - to.x).powi(2) + (p.y - to.y).powi(2) + (p.z - to.z).powi(2)).sqrt();
    println!("arrived {off:.0} from the destination at {:.1}s", u.total_time_elapsed);
    assert!(off < 2000.0, "{off}");
    assert!(u.total_time_elapsed > 20.0, "at least the ether wait");
}

/// Reconnaissance (`aiaProcessSpecialTeams`, `aioCreateReconaissance`, `aimProcessActiveRecon`):
/// a hard computer player sends out two scouts on its first turn, which get their ships and
/// fly away from the mothership, from blob to blob.
#[test]
fn computer_players_send_scouts() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    options.flags &= !hwc_sim::multiplayer::mg::RESEARCH_ENABLED;
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 7);
    for p in &mut s.players {
        p.computer = true;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let mut farthest = [0f32; 2];
    for minute in 0..6 {
        for _ in 0..16 * 60 {
            run.step();
        }
        let u = &run.universe;
        for p in 0..2 {
            let a = u.ai.players[p].as_ref().unwrap();
            let ms = u.base.players[p].mothership.and_then(|m| u.ships.get(m)).map(|s| s.posinfo.position);
            let mut desc = Vec::new();
            for &t in &a.attack.recon_teams {
                let Some((_, tm)) = u.ai.teams[t].as_ref() else { continue };
                let ships: Vec<String> = tm.ships.iter().map(|&id| {
                    let s = u.ships.ship(id);
                    let d = ms.map_or(0.0, |m| ((s.posinfo.position.x - m.x).powi(2) + (s.posinfo.position.y - m.y).powi(2) + (s.posinfo.position.z - m.z).powi(2)).sqrt());
                    farthest[p] = farthest[p].max(d);
                    format!("{:?} {d:.0}", s.ship_type)
                }).collect();
                desc.push(format!("{:?} {ships:?}", tm.current.map(|c| tm.moves[c].move_type())));
            }
            println!("min {minute} p{p}: scouts {desc:?}");
        }
    }
    let u = &run.universe;
    for p in 0..2 {
        assert!(u.ai.players[p].as_ref().unwrap().attack.recon_teams.len() >= 2, "a basic and an advanced scout, and more as enemy blobs show up");
    }
    println!("farthest scouts {farthest:?}");
    assert!(farthest.iter().all(|&f| f > 5000.0), "the scouts went out: {farthest:?}");
}

/// Harassment (`aioCreateHarass`, `aimProcessHarassAttack`, the team events): hard computer
/// players form harass teams, which get their fighters, fly out towards the enemy mothership
/// and go after targets.
#[test]
fn computer_players_harass() {
    use hwc_sim::ai::team::MoveKind;
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    options.flags &= !hwc_sim::multiplayer::mg::RESEARCH_ENABLED;
    let mut harass_teams = 0;
    let mut harass_attacks = 0;
    let mut events = 0;
    for seed in [3u32, 21] {
        let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options.clone(), seed);
        for p in &mut s.players {
            p.computer = true;
        }
        let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
        for minute in 0..12 {
            for _ in 0..16 * 60 {
                run.step();
                let u = &run.universe;
                for (_, tm) in u.ai.teams.iter().flatten() {
                    if tm.flags & hwc_sim::ai::harass::flag::HARASS == 0 {
                        continue;
                    }
                    if let Some(c) = tm.current {
                        let m = &tm.moves[c];
                        if matches!(m.kind, MoveKind::HarassAttack { .. } | MoveKind::AdvancedAttack { .. }) {
                            harass_attacks += 1;
                        }
                        if m.events.getting_rocked.is_some_and(|e| e.fired) || m.events.numbers_low.is_some_and(|e| e.fired || e.base > 0) {
                            events += 1;
                        }
                    }
                }
            }
            let u = &run.universe;
            let teams: Vec<String> = u.ai.teams.iter().flatten().filter(|(_, t)| t.flags & hwc_sim::ai::harass::flag::HARASS != 0).map(|(p, t)| format!("p{p} {} ships {:?}", t.ships.len(), t.current.map(|c| t.moves[c].move_type()))).collect();
            println!("seed {seed} min {minute}: harass teams {teams:?}");
        }
        harass_teams += run.universe.ai.teams.iter().flatten().filter(|(_, t)| t.flags & hwc_sim::ai::harass::flag::HARASS != 0).count();
    }
    println!("harass teams {harass_teams}, updates attacking {harass_attacks}, with events {events}");
    assert!(harass_teams > 0, "hard computer players harass");
    assert!(events > 0, "the harass moves' events run");
    assert!(harass_attacks > 0, "the teams get to their harass attack");
}

/// Target takeouts (attack types 4 and 5): computer players remember the enemy ships they see
/// by type and send teams after the most dangerous capital ship or frigate; the fancy kind
/// brings an escort team when the target has defenders, as the guard and huge mothership takeouts
/// always do.
#[test]
fn computer_players_take_out_targets() {
    use hwc_sim::ai::team::MoveKind;
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    options.flags &= !hwc_sim::multiplayer::mg::RESEARCH_ENABLED;
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 5);
    for p in &mut s.players {
        p.computer = true;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let mut takeouts = 0;
    let mut escorts = 0;
    let mut known = 0;
    for minute in 0..20 {
        for _ in 0..16 * 60 {
            run.step();
        }
        let u = &run.universe;
        for p in 0..2 {
            let a = u.ai.players[p].as_ref().unwrap();
            let k: usize = a.known_enemy_ships.iter().map(|l| l.len()).sum();
            known = known.max(k);
            for &t in a.attack.teams.iter().flatten() {
                let Some((_, tm)) = u.ai.teams[t].as_ref() else { continue };
                let single_capital = tm.moves.iter().any(|m| matches!(&m.kind, MoveKind::Attack { targets } if targets.len() == 1 && u.ships.get(targets[0]).and_then(|s| u.statics.ship(s.ship_type)).and_then(|st| st.ship_class).is_some_and(|c| !matches!(c, hwc_sim::statics::ShipClass::Mothership | hwc_sim::statics::ShipClass::Fighter | hwc_sim::statics::ShipClass::Corvette))));
                if single_capital && tm.moves.iter().any(|m| matches!(m.kind, MoveKind::VarDec { .. })) {
                    takeouts += 1;
                }
            }
            escorts += u.ai.teams.iter().flatten().filter(|(q, t)| *q == p && t.cooperating.is_some()).count();
        }
        println!("min {minute}: known {known} takeout-team-checks {takeouts} escorts {escorts}");
    }
    assert!(known > 0, "the enemy's ships are remembered");
    assert!(takeouts > 0, "a target takeout is made");
    assert!(escorts > 0, "mothership takeouts (and fancy target takeouts) have escort teams");
}

/// The roving defence of a hard computer player (`aioCreateFast/SlowRovingDefense`): fast and
/// slow defence teams by the number of resourcers, the fast ones patrolling between the
/// resourcers nearest the enemy and coming to the rescue of a worker under fire.
#[test]
fn computer_players_patrol() {
    use hwc_sim::ai::team::MoveKind;
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    // No unit caps: with them the support units run out and the defence teams' ships are never
    // built.
    options.flags &= !(hwc_sim::multiplayer::mg::RESEARCH_ENABLED | hwc_sim::multiplayer::mg::UNIT_CAPS_ENABLED);
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 9);
    for p in &mut s.players {
        p.computer = true;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let (mut fast, mut slow, mut patrolling, mut answered) = (0usize, 0usize, 0usize, 0usize);
    let mut handed = false;
    for minute in 0..20 {
        // A fast team handed fighters at once patrols (the teams wait long for theirs: the
        // attack teams waiting for the same types are served first).
        if !handed && minute == 2 {
            let u = &mut run.universe;
            let team = u.ai.players[0].as_ref().unwrap().defense.teams.iter().copied().find(|&t| u.ai.teams[t].as_ref().is_some_and(|x| x.1.flags & hwc_sim::ai::roving::flag::FAST != 0));
            if let Some(t) = team {
                let fighters: Vec<_> = u.ship_list.iter().copied().filter(|&id| {
                    let s = u.ships.ship(id);
                    s.player == 0 && u.statics.ship(s.ship_type).and_then(|st| st.ship_class) == Some(hwc_sim::statics::ShipClass::Fighter)
                }).take(4).collect();
                if !fighters.is_empty() {
                    hwc_sim::ai::team::delete_all_moves(u, t);
                    for &f in &fighters {
                        for (_, tm) in u.ai.teams.iter_mut().flatten() {
                            tm.ships.retain(|&s| s != f);
                        }
                        u.ai.players[0].as_mut().unwrap().new_ships.retain(|&s| s != f);
                        hwc_sim::ai::team_add_ship(u, t, f);
                    }
                    hwc_sim::ai::roving::create_fast(u, 0, t);
                    // Without the ships to get: straight to the patrol.
                    let tm = &mut u.ai.teams[t].as_mut().unwrap().1;
                    tm.moves.retain(|m| !matches!(m.kind, MoveKind::FancyGetShips { .. }));
                    tm.current = Some(0);
                    handed = true;
                }
            }
        }
        // Plenty of RUs, so the teams get their ships.
        for p in 0..2 {
            run.universe.base.players[p].resource_units = run.universe.base.players[p].resource_units.max(20000);
        }
        for _ in 0..16 * 60 {
            // A worker under fire calls for help (`aidSendDistressSignal`) and the fast team
            // comes to the rescue.
            if handed && minute == 4 {
                let u = &mut run.universe;
                let enemy = u.base.players[1].mothership;
                let worker = u.ship_list.iter().copied().find(|&id| u.ships.ship(id).player == 0 && u.ships.ship(id).ship_type == hwc_sim::statics::ShipType::sWorker);
                if let (Some(w), Some(e)) = (worker, enemy) {
                    u.ships.ship_mut(w).getting_rocked = Some(e);
                }
            }
            run.step();
            let u = &run.universe;
            for (_, tm) in u.ai.teams.iter().flatten() {
                if tm.flags & (hwc_sim::ai::roving::flag::FAST | hwc_sim::ai::roving::flag::SLOW) == 0 {
                    continue;
                }
                if let Some(c) = tm.current {
                    match tm.moves[c].kind {
                        MoveKind::PatrolPoint { .. } => patrolling += 1,
                        MoveKind::AdvancedAttack { .. } => answered += 1,
                        _ => {}
                    }
                }
            }
        }
        let u = &run.universe;
        fast = u.ai.teams.iter().flatten().filter(|(_, t)| t.flags & hwc_sim::ai::roving::flag::FAST != 0).count();
        slow = u.ai.teams.iter().flatten().filter(|(_, t)| t.flags & hwc_sim::ai::roving::flag::SLOW != 0).count();
        let teams: Vec<String> = u.ai.teams.iter().flatten().filter(|(_, t)| t.flags & 3 != 0).map(|(p, t)| format!("p{p}:{}:{:?}", t.ships.len(), t.current.map(|c| t.moves[c].move_type()))).collect();
        println!("min {minute}: fast {fast} slow {slow} patrolling {patrolling} answered {answered} {teams:?}");
    }
    assert!(fast > 0 && slow > 0, "fast and slow roving teams");
    assert!(handed, "a fast team was handed fighters");
    assert!(patrolling > 0, "the fast team patrols");
    assert!(answered > 0, "and answers a worker's distress call");
}

/// A defence team that chases out of the sphere of influence is called back
/// (`aidCheckSphereOfInfluence`'s `aitRecallGuardTeam`): its attack is dropped and it goes back
/// to its patrol.
#[test]
fn computer_players_recall_guard_teams() {
    use hwc_sim::ai::team::{AiMove, MoveKind};
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    options.flags &= !(hwc_sim::multiplayer::mg::RESEARCH_ENABLED | hwc_sim::multiplayer::mg::UNIT_CAPS_ENABLED);
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 9);
    for p in &mut s.players {
        p.computer = true;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    let current = |u: &hwc_sim::universe::Universe, t: usize| {
        let tm = &u.ai.teams[t].as_ref().unwrap().1;
        tm.current.map(|c| tm.moves[c].kind.clone())
    };
    let mut team = None;
    for _ in 0..16 * 60 * 3 {
        run.step();
        let u = &run.universe;
        team = u.ai.players[0].as_ref().unwrap().defense.teams.iter().copied().find(|&t| u.ai.teams[t].as_ref().is_some_and(|x| x.1.flags & hwc_sim::ai::roving::flag::FAST != 0));
        if team.is_some() {
            break;
        }
    }
    let t = team.expect("a fast roving team");
    // The team gets fighters and patrols.
    let u = &mut run.universe;
    let fighters: Vec<_> = u.ship_list.iter().copied().filter(|&id| {
        let s = u.ships.ship(id);
        s.player == 0 && u.statics.ship(s.ship_type).and_then(|st| st.ship_class) == Some(hwc_sim::statics::ShipClass::Fighter)
    }).take(4).collect();
    assert!(!fighters.is_empty(), "fighters to hand the team");
    hwc_sim::ai::team::delete_all_moves(u, t);
    for &f in &fighters {
        for (_, tm) in u.ai.teams.iter_mut().flatten() {
            tm.ships.retain(|&s| s != f);
        }
        u.ai.players[0].as_mut().unwrap().new_ships.retain(|&s| s != f);
        hwc_sim::ai::team_add_ship(u, t, f);
    }
    hwc_sim::ai::roving::create_fast(u, 0, t);
    let tm = &mut u.ai.teams[t].as_mut().unwrap().1;
    tm.moves.retain(|m| !matches!(m.kind, MoveKind::FancyGetShips { .. }));
    tm.current = Some(0);
    for _ in 0..16 * 20 {
        run.step();
    }
    // It goes after the enemy mothership (waiting on the attack); then its leader is out past
    // the sphere.
    let u = &mut run.universe;
    let enemy = u.base.players[1].mothership.expect("enemy mothership");
    hwc_sim::ai::team::insert_move(u, t, AiMove::new(MoveKind::Attack { targets: vec![enemy] }, 8, 0, true, true));
    assert!(matches!(current(u, t), Some(MoveKind::Attack { .. })));
    // Inside the sphere it keeps attacking.
    for _ in 0..16 * 2 {
        run.step();
    }
    assert!(matches!(current(&run.universe, t), Some(MoveKind::Attack { .. })), "attacking inside the sphere");
    let u = &mut run.universe;
    let there = u.ships.ship(enemy).posinfo.position;
    let lead = u.ai.teams[t].as_ref().unwrap().1.ships[0];
    u.ships.ship_mut(lead).posinfo.position = there;
    let mut recalled = false;
    for _ in 0..16 * 5 {
        run.step();
        if !matches!(current(&run.universe, t), Some(MoveKind::Attack { .. })) {
            recalled = true;
            break;
        }
    }
    assert!(recalled, "the team is called back: {:?}", current(&run.universe, t));
}

/// Computer players' hyperspace jumps (`aimProcessHyperspace`, the move `aimProcessFlankAttack`
/// puts before the attack when an armada team with the hyperspace flag can jump): the team's
/// ships that can jump do, paid out of the hyperspace savings. (The teams with the flag are the
/// frigate and capital ship takeouts, which wait long for their ships; here a team is made.)
#[test]
fn computer_players_hyperspace() {
    use hwc_sim::ai::team::{AiMove, MoveKind};
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut options = default_game(d);
    options.cpu_difficulty = 90;
    assert!(options.flags & mg::HYPERSPACE != 0);
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Beast], options, 13);
    for p in &mut s.players {
        p.computer = true;
    }
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    // Until nothing is being built on the mothership (which could not jump then).
    for _ in 0..16 * 600 {
        run.step();
        let u = &run.universe;
        let ms = u.base.players[1].mothership.expect("mothership");
        if u.update_counter > 16 * 60 && !hwc_sim::mp_hyperspace::hyperspace_capable(u, &[ms]).is_empty() {
            break;
        }
    }
    let u = &mut run.universe;
    let ms = u.base.players[1].mothership.expect("mothership");
    assert!(!hwc_sim::mp_hyperspace::hyperspace_capable(u, &[ms]).is_empty(), "the mothership can jump");
    // (An advanced player puts a share of its income by for hyperspace; enough of it here.)
    let savings = u.ai.players[1].as_ref().unwrap().hyper_savings.max(20000);
    u.ai.players[1].as_mut().unwrap().hyper_savings = savings;
    let from = u.ships.ship(ms).posinfo.position;
    let to = from + hwc_math::Vector::new(15000.0, 0.0, 0.0);
    let t = hwc_sim::ai::team_create(u, 1, hwc_sim::ai::Manager::Attack, "");
    for (_, tm) in u.ai.teams.iter_mut().flatten() {
        tm.ships.retain(|&s| s != ms);
    }
    hwc_sim::ai::team_add_ship(u, t, ms);
    hwc_sim::ai::team::add_move(u, t, AiMove::new(MoveKind::Hyperspace { destination: to }, 8, 2, true, true));
    hwc_sim::ai::team::add_move(u, t, AiMove::new(MoveKind::Done, 8, 2, false, false));
    let rus = u.base.players[1].resource_units.max(20000);
    u.base.players[1].resource_units = rus;
    let mut went = false;
    for _ in 0..16 * 120 {
        run.step();
        let u = &run.universe;
        went |= u.ships.ship(ms).flags & hwc_sim::object::sof::HYPERSPACE != 0;
        if went && u.ships.ship(ms).flags & hwc_sim::object::sof::HYPERSPACE == 0 && !u.ships.ship(ms).base.disabled {
            break;
        }
    }
    let u = &run.universe;
    let left = u.ai.players[1].as_ref().unwrap().hyper_savings;
    let p = u.ships.ship(ms).posinfo.position;
    let off = ((p.x - to.x).powi(2) + (p.y - to.y).powi(2) + (p.z - to.z).powi(2)).sqrt();
    println!("savings {savings} -> {left}, arrived {off:.0} from the destination");
    assert!(went, "the mothership jumped");
    assert!(left < savings, "out of the savings");
    assert!(off < 3000.0, "{off}");
}

/// Alliances (`allianceSetAlliance`) and RU transfers (`clRUTransfer`) through the lockstep
/// orders: forming makes both players allies and drops the attack orders between them;
/// breaking undoes it; RUs move from the giver to the receiver.
#[test]
fn alliances_and_ru_transfers() {
    use hwc_sim::alliance::kind;
    use hwc_sim::orders::{apply, Order};
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut s = setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Somtaaw], default_game(d), 3);
    s.players[1].computer = false;
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    for _ in 0..16 * 2 {
        run.step();
    }
    let u = &mut run.universe;
    let mine: Vec<_> = u.ship_list.iter().copied().filter(|&id| u.ships.ship(id).player == 0).collect();
    let theirs = u.base.players[1].mothership.expect("player 1's mothership");
    apply(u, 0, &Order::Attack { ships: mine.clone(), targets: vec![theirs] }, None);
    let attacking = |u: &hwc_sim::Universe| mine.iter().any(|&id| u.ships.get(id).and_then(|s| s.command).and_then(|c| u.commands.get(c)).is_some_and(|c| c.attack_targets.contains(&theirs)));
    assert!(attacking(u), "the attack order is given");
    apply(u, 0, &Order::SetAlliance { kind: kind::FORM, with: 1 }, None);
    assert!(u.players[0].is_ally(1) && u.players[1].is_ally(0), "allied both ways");
    assert!(!attacking(u), "the attack on the new ally is dropped");
    let events: Vec<_> = u.mp.events.drain(..).collect();
    assert!(events.contains(&MpEvent::AllianceFormed { a: 0, b: 1 }), "{events:?}");

    let (r0, r1) = (u.base.players[0].resource_units, u.base.players[1].resource_units);
    apply(u, 0, &Order::RuTransfer { to: 1, amount: 500 }, None);
    assert_eq!((u.base.players[0].resource_units, u.base.players[1].resource_units), (r0 - 500, r1 + 500));
    assert_eq!((u.base.stats.players[0].ru_given, u.base.stats.players[1].ru_received), (500, 500));
    apply(u, 0, &Order::RuTransfer { to: 1, amount: 0 }, None);
    assert_eq!(u.base.players[0].resource_units, r0 - 500, "nothing for zero");

    apply(u, 1, &Order::SetAlliance { kind: kind::BREAK, with: 0 }, None);
    assert!(!u.players[0].is_ally(1) && !u.players[1].is_ally(0), "the alliance is broken");
    assert!(u.players[0].is_ally(0), "a player stays its own ally");
}

/// `univShipAutoBehaviourUpdate`'s upgrade: every 256 frames a computer player's ship that can
/// take an upgrade takes it (in the field, or docking when it is upgraded that way).
#[test]
fn computer_ships_take_their_upgrades() {
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, setup("Coldwar2", &[ShipRace::Somtaaw, ShipRace::Somtaaw], default_game(d), 5)).expect("start");
    run.step();
    let u = &mut run.universe;
    u.base.players[1].tech.mode = hwc_sim::base::Techs::MODE_ALL;
    hwc_sim::upgrade::player_update_from_research(u, 1);
    let ships: Vec<_> = u.ship_list.iter().copied().filter(|&id| u.ships.ship(id).player == 1 && hwc_sim::upgrade::can_upgrade(u, id)).collect();
    assert!(!ships.is_empty(), "something of the computer's can be upgraded");
    let mut taken = std::collections::BTreeSet::new();
    for _ in 0..300 {
        run.step();
        let u = &run.universe;
        for &id in &ships {
            let docking = u.ships.get(id).and_then(|s| s.command).and_then(|c| u.commands.get(c)).is_some_and(|c| c.order == hwc_sim::command::order::DOCK);
            if u.ships.get(id).is_some_and(|s| s.base.upgrading) || docking || !hwc_sim::upgrade::can_upgrade(u, id) {
                taken.insert(id);
            }
        }
    }
    println!("{} of {} upgradeable computer ships went for their upgrades", taken.len(), ships.len());
    assert_eq!(taken.len(), ships.len(), "every one within 256 frames");
}

/// A saved network game started again (`hwcNetworkSaves`): both machines load the same file,
/// each makes it its own (`multiplayer::resume_as`), and they stay the same as they play on.
#[test]
fn a_saved_network_game_resumes_the_same_on_every_machine() {
    use hwc_sim::orders::sync_checksum;
    use hwc_sim::save::{self, Relink, SaveHeader};
    let Some(d) = data() else { return };
    let src = GameDataSource(&d.gd);
    let three = map_list(&src).into_iter().find(|m| m.min_players <= 3 && m.max_players >= 3).expect("a map for three").name;
    let mut s = setup(&three, &[ShipRace::Somtaaw, ShipRace::Beast, ShipRace::Somtaaw], default_game(d), 9);
    s.players[1].computer = false;
    s.network = true;
    let mut run = SkirmishRun::start(d.statics.clone(), d.tweaks.clone(), &src, s).expect("start");
    for _ in 0..16 * 10 {
        run.step();
    }
    let bytes = save::encode(&SaveHeader::default(), &run.universe).expect("save");
    let relink = Relink::new(d.statics.clone());
    let mut machines: Vec<hwc_sim::Universe> = (0..2)
        .map(|local| {
            let (_, mut u): (SaveHeader, hwc_sim::Universe) = save::decode(&bytes, &relink).expect("load");
            hwc_sim::multiplayer::resume_as(&mut u, local, &[false, false, true]);
            u
        })
        .collect();
    assert_eq!(machines[1].mp.local_player, 1);
    assert_eq!(sync_checksum(&machines[0]), sync_checksum(&run.universe), "the save holds the game");
    for _ in 0..16 * 20 {
        for u in machines.iter_mut() {
            u.update();
        }
    }
    assert_eq!(sync_checksum(&machines[0]), sync_checksum(&machines[1]), "both machines play on the same");
}
