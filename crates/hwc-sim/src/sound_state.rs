//! What a ship's sounds depend on (`soundEventUpdate`'s reads of the ship), gathered for the
//! front end, which plays the engine, ambience and special loops (the sound code is not part
//! of the simulation).

use crate::object::ShipId;
use crate::ships::ShipSpec;
use crate::statics::ShipType;
use crate::universe::Universe;

/// The ship state `soundEventUpdate` reads, by the original's offsets.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ShipSoundState {
    /// A Mimic in its disguise (+0x760 == 1): the type it looks like.
    pub disguise: Option<ShipType>,
    /// The Leech's state (+0x638; 7 draining RUs, 8 draining health).
    pub leech_state: u8,
    /// The ramming frigate's state (+0x638; 3 charging, 5 pushing), whether it rams an enemy
    /// (+0x6b0) and has the ram upgrade.
    pub ram_state: u8,
    pub ram_enemy: bool,
    pub ram_upgrade: bool,
    /// A worker's harvesting state (+0x353; 4 and 5 harvest), its salvage beam (+0x650) and
    /// its repair beam (+0x678).
    pub harvest_state: u8,
    pub salvage_beam: bool,
    pub repair_beam: bool,
    /// A sentinel's field is up (`SentinelFieldIsUp`).
    pub field_up: bool,
    /// The Somtaaw mothership's Siege Cannon state (+0x674; 4 charging).
    pub big_gun_state: u8,
    /// A cloaker fully cloaked (+0x664 <= 0).
    pub cloaked: bool,
    /// A gravity well generator's field is on (+0x638).
    pub gravwell_on: bool,
    /// A slipgate's effect state (+0x63c: 0 closed, 1 opening, 2 open, 3 closing).
    pub gate_state: u8,
    /// A crystal a depot is processing (+0x640).
    pub crystal_processed: bool,
    /// The Nomad Moon's field pulse (+0x640 == 1).
    pub nomad_pulse: bool,
    /// The EMP flicker of a KAS-flagged ship (+0x4d0 != 0).
    pub flicker: bool,
    /// Shocked by an EMP (+0x528).
    pub emp_shocked: bool,
    /// Still being built (`specialFlags2 & 8`).
    pub under_construction: bool,
    /// A salvaged ship being retrofitted (+0x504..).
    pub retrofitting: bool,
    /// The Naggarok is eating a ship (+0x660 == 0x10).
    pub rko_consuming: bool,
}

/// The ship's sound state.
pub fn of(u: &Universe, id: ShipId) -> ShipSoundState {
    let Some(s) = u.ships.get(id) else { return ShipSoundState::default() };
    let mut st = ShipSoundState {
        harvest_state: s.base.harvest_state,
        salvage_beam: s.base.harvest_effect && s.base.salvage.target.is_some(),
        flicker: s.flicker.state != 0,
        emp_shocked: s.disable.emp_shocked,
        under_construction: s.special_flags2 & crate::base::special2::UNDER_CONSTRUCTION != 0,
        retrofitting: crate::salvage::retrofit_look(u, id).is_some(),
        cloaked: crate::cloak::is_cloaked(s),
        ..Default::default()
    };
    if crate::ships::mimic::is_disguised(u, id) && crate::ships::mimic::state_code(u, id) == crate::ships::mimic::state::DISGUISED {
        st.disguise = crate::ships::mimic::apparent_ship_type(u, id);
    }
    st.repair_beam = s.worker_repair.beam;
    match &s.spec {
        ShipSpec::Leech(l) => st.leech_state = l.state,
        ShipSpec::Ramming(r) => {
            st.ram_state = r.state;
            st.ram_enemy = r.enemy_target;
            st.ram_upgrade = crate::ships::ramming::has_ram_upgrade(u, id);
        }
        ShipSpec::Sentinel(_) => st.field_up = crate::ships::sentinel::field_is_up(u, id),
        ShipSpec::Mothership(_) => st.big_gun_state = crate::ships::mothership::state(u, id),
        ShipSpec::GravWell(g) => st.gravwell_on = g.field_on,
        ShipSpec::Slipgate(_) => st.gate_state = crate::ships::slipgate::state(u, id),
        ShipSpec::Crystal(c) => st.crystal_processed = c.processing,
        ShipSpec::NomadMoon(n) => st.nomad_pulse = n.pulse == 1,
        ShipSpec::Rko(_) => st.rko_consuming = crate::ships::rko::consuming(u, id),
        _ => {}
    }
    st
}
