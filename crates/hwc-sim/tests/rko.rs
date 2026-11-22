//! The Naggarok (`dRKO`) of Missions 14 and 17, over the real game data (`HWC_GAME_DIR` or
//! `HWC_EXTRACTED_DIR`; skipped when neither is set): it finds a capital ship, closes in, eats
//! it with its beam (earning missiles for the mission) and flies off; switched off by KAS and
//! shocked with enough EMP charges it drops its meal.

use std::sync::{Arc, OnceLock};

use hwc_formats::big::BigArchive;
use hwc_math::Vector;
use hwc_sim::harness::{Run, Scenario, Spawn};
use hwc_sim::ships::rko;
use hwc_sim::statics::{DataSource, DirSource, LoadOptions, ShipRace, ShipType, StaticWorld};
use hwc_sim::SimTweaks;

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

fn run(d: &Data) -> Run {
    let spawns = vec![
        Spawn { ship_type: ShipType::dRKO, player: 1, position: Vector::new(0.0, 0.0, 0.0) },
        Spawn { ship_type: ShipType::sDestroyer, player: 0, position: Vector::new(0.0, 0.0, 8000.0) },
        // Not a capital ship: never eaten.
        Spawn { ship_type: ShipType::sAcolyte, player: 0, position: Vector::new(0.0, 3000.0, 0.0) },
    ];
    let sc = Scenario { name: "rko", players: vec![ShipRace::Somtaaw, ShipRace::Taiidan], spawns, orders: Vec::new(), resources: Vec::new(), resource_units: Vec::new() };
    Run::new(d.statics.clone(), d.tweaks.clone(), sc).unwrap()
}

#[test]
fn the_naggarok_eats_a_capital_ship_and_flies_off() {
    let Some(d) = data() else { return };
    let mut run = run(d);
    let (rko_id, victim, acolyte) = (run.ids[0], run.ids[1], run.ids[2]);
    let mut consumed_at = None;
    let mut saw_consuming = false;
    for tick in 0..20000u32 {
        run.step();
        let u = &run.universe;
        saw_consuming |= rko::consuming(u, rko_id);
        if u.ship(victim).is_none() {
            consumed_at = Some(tick);
            break;
        }
    }
    let u = &run.universe;
    eprintln!("eaten at tick {consumed_at:?}");
    assert!(saw_consuming, "the Naggarok started eating");
    assert!(consumed_at.is_some(), "the destroyer was eaten");
    assert!(u.ship(acolyte).is_some(), "strike craft are not eaten");
    let gets = u.statics.ship(ShipType::sDestroyer).unwrap().rko_gets_missiles;
    assert_eq!(rko::missiles(u, rko_id), gets, "the meal paid its missiles");
    // It flies off at full speed.
    for _ in 0..80 {
        run.step();
    }
    let s = run.universe.ship(rko_id).unwrap();
    let speed = s.posinfo.velocity.mag_ext();
    assert!(speed > 1.0, "the Naggarok flies off after its meal (speed {speed})");
}

#[test]
fn switched_off_and_shocked_it_drops_its_meal() {
    let Some(d) = data() else { return };
    let mut run = run(d);
    let (rko_id, victim) = (run.ids[0], run.ids[1]);
    for _ in 0..20000 {
        run.step();
        if rko::consuming(&run.universe, rko_id) {
            break;
        }
    }
    assert!(rko::consuming(&run.universe, rko_id), "the Naggarok started eating");
    let u = &mut run.universe;
    u.kas_naggarok_emp = Some(3);
    let s = u.ships.get_mut(rko_id).unwrap();
    s.special_flags2 |= rko::NAGGAROK_OFF;
    s.disable.emp_count = 3;
    for _ in 0..40 {
        run.step();
    }
    assert!(run.universe.ship(victim).is_none(), "the meal dies when the Naggarok is shocked");
    // Switched off, it looks for nothing new.
    for _ in 0..200 {
        run.step();
        assert!(!rko::consuming(&run.universe, rko_id));
    }
}
