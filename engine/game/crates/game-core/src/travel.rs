//! Travel: the Debug tab's teleports and age switch, the destinations, the control bridge's (and the API's) queue of
//! map changes, where Hero is (the map lock's map, state and numbers), the performance summary's place, and the
//! Inventory page's pouch counts.
//!
//! # How a teleport goes
//!
//! A map change in this game only runs through an event: an entrance actor asks for the `Dm_SY_BancChangeGo` event
//! with `NextBanc`, `NextStartPos` and `BootEventName` arguments, the event calls GameSystemActor's
//! ReserveBancChange, and the sequence's ChangeBancOnEvent loads the map when the event ends. The teleport sends that
//! same request ([`Traveller::teleport`]). It is asked for by the Debug tab, the control bridge, the input movie or a
//! mod, and always made at Hero's next update, on the game's thread that updates him ([`crate::debug::player_update`]).
//! A request the game answers 0 and then drops (nothing reserved, no event, Hero still where he was) is sent once
//! more 1.5 s later ([`dropped`]).
//!
//! The asks from other threads (the bridge, the API, the input movie) go through one queue ([`ask_teleport`],
//! [`ask_age`]): one at a time, a later ask replacing one not taken yet; what came of each is kept by its [`Ticket`]
//! ([`ticket_state`]).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use guest::GuestCtx;
use host_sys::log;

use crate::call::travel as calls;
use crate::flags::{FlagKind, GameData};
use crate::layout::travel as layout;
use crate::locations::Location;
use crate::mem;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- the destinations ----

/// Where a teleport takes Hero for one age: the map, the start position in it, and the event that plays on arrival.
/// Each is the game's name, or a label of [`PINNED_PLACES`] ([`crate::pins`]): matched by its hash, sent as the
/// player's own name ([`place`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrival {
    /// The map (`NextBanc`).
    pub map: &'static str,
    /// The start position in it (`NextStartPos`).
    pub start: &'static str,
    /// The event that plays on arrival (`BootEventName`).
    pub boot: &'static str,
}

/// `HrlField_HasEnteredFirstTime_Adult`: holds the clock while set and the quest that ends the first adult night
/// (`Meet_DekuTree`) is not Ready (Claysong #1064, #2636). (Not `HrlField_isFirstNightTime_Adult`, 0xf1024b60, which
/// the clock never reads.)
const FIRST_NIGHT_FLAG: u32 = 0x8592_aa82;

/// What [`first_night_fix`] does with the first adult night's time lock in a map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstNight {
    /// The flag is left as it is.
    Leave,
    /// The flag is cleared through the game's Bool setter.
    Clear,
    /// The flag would be cleared, but this game build has no Bool setter: left, and said once.
    NoSetter,
}

/// The rule of [`first_night_fix`], without the game: `map` the map's name, `child` Hero's age (`None`: not read),
/// `set` the flag (`None`: not read), `event` whether an event plays, `setter` whether the game's Bool setter is known.
///
/// The Sanctuary's event (`Dm_TimeTemple_0055`) sets the flag when Hero becomes adult, and only the arrival
/// `Dm_SY_BancChangeArrive_OverworldField_02` clears it: adult Hero walking out of the Market's main gate onto the field.
/// Every other way out (a warp song, Gale's Wind, the Debug tab's teleport, a save made in the field with it set)
/// keeps the clock held for good, Overworld Field included. So the flag is cleared anywhere but where the game keeps the
/// lock itself: the Market's maps (the Sanctuary is inside them) and the Chamber of Sages, with Hero adult or
/// his age not read there. Never while an event plays (the field's arrival event clears it itself).
fn first_night_rule(map: &str, child: Option<bool>, set: Option<bool>, event: bool, setter: bool) -> FirstNight {
    if map.is_empty() || event || set != Some(true) {
        return FirstNight::Leave;
    }
    if (map.starts_with("Market") || map.starts_with("SageRoom")) && child != Some(true) {
        return FirstNight::Leave;
    }
    if setter { FirstNight::Clear } else { FirstNight::NoSetter }
}

/// The first adult night's time lock (Claysong #1064, #2636), from the map refresh: [`first_night_rule`] says where.
/// The flag is cleared through the game's own Bool setter, which queues the save's copy too (writing the live byte
/// alone left the save holding the lock, so every load needed the repair again: #2636's log). Said each time it clears;
/// a game build without the setter is said once and the flag left. `HOS_GAME_FIRST_NIGHT_FIX=0` leaves it for a run.
/// Whether it cleared the flag.
fn first_night_fix(g: &mut GuestCtx<'_>, mgr: Option<GameData>, map: &str, child: Option<bool>) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SAID_NO_SETTER: AtomicBool = AtomicBool::new(false);
    let on = *ON.get_or_init(|| {
        !matches!(host_sys::paths::switch("HOS_GAME_FIRST_NIGHT_FIX").as_deref(), Some("0" | "off" | "false" | "no"))
    });
    let Some(mgr) = mgr.filter(|_| on && !map.is_empty()) else { return false };
    let set = mgr.bool(FIRST_NIGHT_FLAG);
    let setter = Location::flags_setBool.func().is_some();
    match first_night_rule(map, child, set, set == Some(true) && event_playing(), setter) {
        FirstNight::Leave => false,
        FirstNight::NoSetter => {
            // (another game build: said, so a report's log shows why the night stayed)
            if !SAID_NO_SETTER.swap(true, Ordering::Relaxed) {
                log::info(&format!(
                    "game: the first adult night's time lock is set in {map}, but the game's Bool setter was not \
                     found: left"
                ));
            }
            false
        }
        FirstNight::Clear => {
            if mgr.set_bool_queued(g, FIRST_NIGHT_FLAG, false).is_err() {
                return false;
            }
            log::info(&format!(
                "game: cleared the first adult night's time lock (the save was in {map}, away from the Temple and the \
                 ruined Market)"
            ));
            true
        }
    }
}

/// One of the Debug tab's destinations: where it takes the child and the adult (`None`: no map for that age).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Destination {
    /// The destination's name, as the Debug tab lists it.
    pub name: &'static str,
    /// Where the child arrives.
    pub child: Option<Arrival>,
    /// Where the adult arrives.
    pub adult: Option<Arrival>,
}

impl Destination {
    /// Where Hero arrives at his age.
    #[must_use]
    pub fn arrival(&self, child: bool) -> Option<Arrival> {
        if child { self.child } else { self.adult }
    }

    /// Whether `map` is this destination's map for either age.
    #[must_use]
    pub fn has_map(&self, map: &str) -> bool {
        self.child.is_some_and(|a| same_place(a.map, map)) || self.adult.is_some_and(|a| same_place(a.map, map))
    }
}

const fn both(name: &'static str, child: Arrival, adult: Arrival) -> Destination {
    Destination { name, child: Some(child), adult: Some(adult) }
}

const fn at(map: &'static str, start: &'static str, boot: &'static str) -> Arrival {
    Arrival { map, start, boot }
}

/// The Debug tab's destinations, in its order (the menu's teleport names follow it; generated by
/// work/game-teleport-tools/write_destinations.py). Market (3) holds the Sanctuary.
pub const DESTINATIONS: &[Destination] = &[
    both(
        "Forest Village",
        at("ForestFolkForest_Child", "LostWoodBridge_FrontOfOverworldField", "Dm_SY_BancChangeArrive"),
        at("ForestFolkForest_Adult", "LostWoodBridge_FrontOfOverworldField", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Overworld Field",
        at("OverworldField_Child", "OverworldField_FrontOfLostWoodBridge", "Dm_SY_BancChangeArrive"),
        at("OverworldField_Adult", "OverworldField_FrontOfLostWoodBridge", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Hill Village",
        at("HillVillageVillage_Child", "HillVillageVillage_Entrance", "Dm_SY_BancChangeArrive_HillVillageVillage_01"),
        at("HillVillageVillage_Adult", "HillVillageVillage_Entrance", "Dm_SY_BancChangeArrive_HillVillageVillage_01"),
    ),
    both(
        "Market",
        at("Market_Child", "Market_Entrance", "Dm_SY_BancChangeArrive_Market_02"),
        at("Market_Adult", "Market_Entrance", "Dm_SY_BancChangeArrive_Market_02"),
    ),
    both(
        "Overworld Castle",
        at("OverworldCastle", "OverworldCastle_Entrance", "Dm_SY_BancChangeArrive_OverworldCastle_01"),
        at("ShadowKingCastle", "ShadowKingCastleEntrance", "Dm_SY_BancChangeArrive_ShadowKingCastle_01"),
    ),
    both(
        "DeepWoods",
        at("LostWood_Child", "LostWood_FrontOfSacredForestMeadow", "Dm_SY_BancChangeArrive_LostWood"),
        at("LostWood_Adult", "LostWood_FrontOfSacredForestMeadow", "Dm_SY_BancChangeArrive_LostWood"),
    ),
    both(
        "Sacred Forest Meadow",
        at("SacredForestMeadow_Child", "OutsideOfForestTemple", "Dm_SY_BancChangeArrive_SacredForestMeadow_01"),
        at("SacredForestMeadow_Adult", "OutsideOfForestTemple", "Dm_SY_BancChangeArrive_SacredForestMeadow_01"),
    ),
    both(
        "GreatLake",
        at("OverworldField_Child", "GreatLake_FromDesertClanValley", "Dm_SY_BancChangeArrive_GreatLake_02"),
        at("OverworldField_Adult", "GreatLake_FromDesertClanValley", "Dm_SY_BancChangeArrive_GreatLake_02"),
    ),
    both(
        "Graveyard",
        at("Graveyard_Child", "GraveYard_HillVillageSide", "Dm_SY_BancChangeArrive_Graveyard_01"),
        at("Graveyard_Adult", "GraveYard_HillVillageSide", "Dm_SY_BancChangeArrive_Graveyard_01"),
    ),
    both(
        "VolcanoPeak Trail",
        at("VolcanoPeakTrail_Child", "MountainTrail_HillVillageSide", "Dm_SY_BancChangeArrive_VolcanoPeakTrail_01"),
        at("VolcanoPeakTrail_Adult", "MountainTrail_HillVillageSide", "Dm_SY_BancChangeArrive_VolcanoPeakTrail_01"),
    ),
    both(
        "VolcanoPeak Crater",
        at("VolcanoPeakCrater_Child", "Crater_StoneClanCitySide", "VolcanoPeakCrater_Arrive"),
        at("VolcanoPeakCrater_Adult", "Crater_StoneClanCitySide", "VolcanoPeakCrater_Arrive"),
    ),
    both(
        "StoneClan City",
        at("StoneClanCity_Child", "StoneClanCity_MountainTrailSide", "Dm_SY_BancChangeArrive_StoneClanCity_01"),
        at("StoneClanCity_Adult", "StoneClanCity_MountainTrailSide", "Dm_SY_BancChangeArrive_StoneClanCity_01"),
    ),
    both(
        "RiverClan's River",
        at("RiverClanRiver_Child", "RiverClanRiver_Entrance", "Dm_SY_BancChangeArrive"),
        at("RiverClanRiver_Adult", "RiverClanRiver_Entrance", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "RiverClan's Domain",
        at("RiverClanDomain_Child", "RiverClanDomain_FromRiverClanRiver", "Dm_SY_BancChangeArrive"),
        at("RiverClanDomain_Adult", "RiverClanDomain_FromRiverClanRiver", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "RiverClan's Fountain",
        at("RiverClanFountain_Child", "RiverClanFountain_FromRiverClanDomain", "Dm_SY_BancChangeArrive"),
        at("RiverClanFountain_Adult", "RiverClanFountain_FromRiverClanDomain", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "DesertClan Valley",
        at("DesertClanValley_Child", "DesertClanValley_Entrance", "FromOverworldField_ArriveDesertClanValley"),
        at("DesertClanValley_Adult", "DesertClanValley_Entrance", "FromOverworldField_ArriveDesertClanValley"),
    ),
    Destination {
        name: "DesertClan Fortress",
        child: None,
        adult: Some(at(
            "DesertClanFortress_Adult",
            "DesertClanFortress_FromHountedWasteland",
            "Dm_SY_BancChangeArrive_DesertClanFortress_02",
        )),
    },
    both(
        "Haunted Wasteland",
        at("HountedWasteland_Child", "HountedWasteland_FromDesertClanFortress", "FromDesertClanFortress_ArriveWateland"),
        at("HountedWasteland_Adult", "HountedWasteland_FromDesertClanFortress", "FromDesertClanFortress_ArriveWateland"),
    ),
    both(
        "Desert Colossus",
        at("DesertColossus_Child", "DesertColossus_FromHountedWasteland", "Dm_SY_BancChangeArrive_DesertColossus_01"),
        at("DesertColossus_Adult", "DesertColossus_FromHountedWasteland", "Dm_SY_BancChangeArrive_DesertColossus_01"),
    ),
    both(
        "Inside the Great Tree",
        at("InsideTheGreatTreeTree", "Entrance", "Dm_SY_BancChangeArrive_InsideTheGreatTreeTree_01"),
        at("InsideTheGreatTreeTree", "Entrance", "Dm_SY_BancChangeArrive_InsideTheGreatTreeTree_01"),
    ),
    both(
        "Cave Lizard's Cavern",
        at("CaveLizardCavern", "CaveLizardCavern_MountainTrailSide", "Dm_SY_BancChangeArrive"),
        at("CaveLizardCavern", "CaveLizardCavern_MountainTrailSide", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Jabu-Jabu's Belly",
        at("InsideJabuJabuBelly", "InsideJabuJabuBelly_FromRiverClanFountain", "Dm_SY_BancChangeArrive"),
        at("InsideJabuJabuBelly", "InsideJabuJabuBelly_FromRiverClanFountain", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Forest Temple",
        at("ForestTemple", "ForestTemple", "Dm_SY_BancChangeArrive"),
        at("ForestTemple", "ForestTemple", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Fire Temple",
        at("FireTemple", "FireTemple", "Dm_SY_BancChangeArrive"),
        at("FireTemple", "FireTemple", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Water Temple",
        at("WaterTemple", "WaterTemple_FromGreatLake", "SageOfWater_Arrival_WaterTemple"),
        at("WaterTemple", "WaterTemple_FromGreatLake", "SageOfWater_Arrival_WaterTemple"),
    ),
    both(
        "Shadow Temple",
        at("ShadowTemple", "Entrance", "ShadowTemple_Arrive"),
        at("ShadowTemple", "Entrance", "ShadowTemple_Arrive"),
    ),
    both(
        "Spirit Temple",
        at("SpiritTemple", "SpiritTemple_FromRightHand", "Dm_SY_BancChangeArrive"),
        at("SpiritTemple", "SpiritTemple_FromRightHand", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Bottom of the Well",
        at("BottomOfTheWell", "Well_HillVillageSide", "Dm_SY_BancChangeArrive"),
        at("BottomOfTheWell", "Well_HillVillageSide", "Dm_SY_BancChangeArrive"),
    ),
    both(
        "Ice Cavern",
        at("IceCavern", "IceCavern_FromRiverClanFountain", "SageOfWater_Arrival_IceCavern"),
        at("IceCavern", "IceCavern_FromRiverClanFountain", "SageOfWater_Arrival_IceCavern"),
    ),
    both(
        "DesertClan Training Ground",
        at(
            "DesertClanTrainingGround",
            "DesertClanTrainingGround_FromDesertClanFortress",
            "FromDesertClanFortress_ArriveTrainingGround",
        ),
        at(
            "DesertClanTrainingGround",
            "DesertClanTrainingGround_FromDesertClanFortress",
            "FromDesertClanFortress_ArriveTrainingGround",
        ),
    ),
    both(
        "ShadowKing's Castle",
        at("InsideShadowKingCastle", "Entrance", "Dm_SY_BancChangeArrive_InsideShadowKingCastle_01"),
        at("InsideShadowKingCastle", "Entrance", "Dm_SY_BancChangeArrive_InsideShadowKingCastle_01"),
    ),
    both(
        "ForestFolk Village",
        at("ForestFolkForest_Child", "ForestFolkForest_FrontOfLostWood", "Dm_SY_BancChangeArrive"),
        at("ForestFolkForest_Adult", "ForestFolkForest_FrontOfLostWood", "Dm_SY_BancChangeArrive"),
    ),
];

/// The places' names of [`DESTINATIONS`] (maps, start positions, arrival events) the source keeps by hash, each its
/// label and the hash of the game's name ([`crate::pins`]).
pub const PINNED_PLACES: [crate::pins::Pin; 63] = [
    ("ForestFolkForest_Child", 0xa984_d405),
    ("LostWoodBridge_FrontOfOverworldField", 0x5c9b_0499),
    ("ForestFolkForest_Adult", 0x07e1_ff07),
    ("OverworldField_Child", 0xe27a_1699),
    ("OverworldField_FrontOfLostWoodBridge", 0x5d28_5708),
    ("OverworldField_Adult", 0x3de8_7bd1),
    ("HillVillageVillage_Child", 0x1c80_59a5),
    ("HillVillageVillage_Entrance", 0x4829_b017),
    ("Dm_SY_BancChangeArrive_HillVillageVillage_01", 0x9aaa_d880),
    ("HillVillageVillage_Adult", 0xfe57_5f02),
    ("OverworldCastle", 0x6b69_6847),
    ("OverworldCastle_Entrance", 0x9be1_6a27),
    ("Dm_SY_BancChangeArrive_OverworldCastle_01", 0xdb0b_b414),
    ("ShadowKingCastle", 0xa199_9368),
    ("ShadowKingCastleEntrance", 0x209e_ad0b),
    ("Dm_SY_BancChangeArrive_ShadowKingCastle_01", 0x6d2e_0a43),
    ("GreatLake_FromDesertClanValley", 0x6ca9_e614),
    ("Dm_SY_BancChangeArrive_GreatLake_02", 0xbe10_d1ba),
    ("GraveYard_HillVillageSide", 0x7388_fe54),
    ("VolcanoPeakTrail_Child", 0x23c4_fe5b),
    ("MountainTrail_HillVillageSide", 0x2c55_870b),
    ("Dm_SY_BancChangeArrive_VolcanoPeakTrail_01", 0xf923_6598),
    ("VolcanoPeakTrail_Adult", 0xb70e_fe22),
    ("VolcanoPeakCrater_Child", 0x034d_89bf),
    ("Crater_StoneClanCitySide", 0xe939_6684),
    ("VolcanoPeakCrater_Arrive", 0x0331_87fa),
    ("VolcanoPeakCrater_Adult", 0xe4cf_bbdc),
    ("StoneClanCity_Child", 0x9fbd_1435),
    ("StoneClanCity_MountainTrailSide", 0xcc70_2f19),
    ("Dm_SY_BancChangeArrive_StoneClanCity_01", 0xdb7c_00e1),
    ("StoneClanCity_Adult", 0xc7b6_556c),
    ("RiverClanRiver_Child", 0xcd56_b9eb),
    ("RiverClanRiver_Entrance", 0x1230_d86d),
    ("RiverClanRiver_Adult", 0x2ea0_02e3),
    ("RiverClanDomain_Child", 0x6ddf_8444),
    ("RiverClanDomain_FromRiverClanRiver", 0xbd4e_7694),
    ("RiverClanDomain_Adult", 0x767a_8c14),
    ("RiverClanFountain_Child", 0xfbd0_6ffd),
    ("RiverClanFountain_FromRiverClanDomain", 0xe21a_f5e2),
    ("RiverClanFountain_Adult", 0x4171_a316),
    ("DesertClanValley_Child", 0x31c6_b452),
    ("DesertClanValley_Entrance", 0x1538_5bbe),
    ("FromOverworldField_ArriveDesertClanValley", 0x570b_3346),
    ("DesertClanValley_Adult", 0xd855_e57c),
    ("DesertClanFortress_Adult", 0x6767_d5c4),
    ("DesertClanFortress_FromHountedWasteland", 0x136d_d472),
    ("Dm_SY_BancChangeArrive_DesertClanFortress_02", 0x2b0a_71fb),
    ("HountedWasteland_FromDesertClanFortress", 0x40d7_8582),
    ("FromDesertClanFortress_ArriveWateland", 0xfdba_b252),
    ("InsideTheGreatTreeTree", 0xa51f_a350),
    ("Dm_SY_BancChangeArrive_InsideTheGreatTreeTree_01", 0x0bc6_44cc),
    ("CaveLizardCavern", 0xa045_d7be),
    ("CaveLizardCavern_MountainTrailSide", 0x9647_5c3c),
    ("InsideJabuJabuBelly_FromRiverClanFountain", 0x1220_8b98),
    ("WaterTemple_FromGreatLake", 0x608f_f22c),
    ("Well_HillVillageSide", 0x2096_c362),
    ("IceCavern_FromRiverClanFountain", 0xd048_6661),
    ("DesertClanTrainingGround", 0x2937_dffe),
    ("DesertClanTrainingGround_FromDesertClanFortress", 0xaf0f_f3ee),
    ("FromDesertClanFortress_ArriveTrainingGround", 0xa75d_ecd9),
    ("InsideShadowKingCastle", 0x0a30_2cf6),
    ("Dm_SY_BancChangeArrive_InsideShadowKingCastle_01", 0x03a8_a52e),
    ("ForestFolkForest_FrontOfLostWood", 0x88d6_c271),
];

/// Whether `map` (the game's name) is the place `label` of [`DESTINATIONS`] names.
fn same_place(label: &str, map: &str) -> bool {
    crate::pins::same(label, &PINNED_PLACES, map)
}

/// The game's name of the place `label` of [`DESTINATIONS`]: itself when not pinned, else the player's name of its
/// hash, kept once found: a map of `Banc/`, an event of the event table, or a name of one of `maps` (the maps it is
/// in: a start position). The label when none has it.
#[must_use]
pub fn place(label: &'static str, maps: &[&str]) -> &'static str {
    let Some(h) = crate::pins::hash_of(label, &PINNED_PLACES) else { return label };
    crate::pins::kept(h, || {
        crate::pins::map_of_hash(h)
            .or_else(|| crate::songs::event_of_hash(h))
            .or_else(|| maps.iter().find_map(|m| crate::pins::in_map(m, h)))
    })
    .unwrap_or(label)
}

/// The destination the age switch reloads through when Hero's map is none of them: the Market (the Sanctuary is
/// in it).
pub const MARKET: usize = 3;

/// A destination's maps for the child and the adult (`hos_game_destination`), `None` past the last.
#[must_use]
pub fn destination_maps(index: usize) -> Option<(Option<&'static str>, Option<&'static str>)> {
    DESTINATIONS.get(index).map(|d| (d.child.map(|a| place(a.map, &[])), d.adult.map(|a| place(a.map, &[]))))
}

/// The destination an input recording that starts on `map` is taken to, and the age it starts with (the input movie's
/// run-time playback, `hos_input_play_start`): the first destination whose map for that age (either, when `child` is
/// not known) is `map`. A recording of no age takes the age whose map it is, when only one's is.
#[must_use]
pub fn destination_of_map(map: &str, child: Option<bool>) -> Option<(usize, Option<bool>)> {
    if map.is_empty() {
        return None;
    }
    DESTINATIONS.iter().enumerate().find_map(|(i, d)| {
        let as_child = d.child.is_some_and(|a| same_place(a.map, map));
        let as_adult = d.adult.is_some_and(|a| same_place(a.map, map));
        let hit = (child != Some(false) && as_child) || (child != Some(true) && as_adult);
        hit.then(|| (i, if child.is_none() && as_child != as_adult { Some(as_child) } else { child }))
    })
}

/// The destination the age switch reloads the map through: the first whose map for the other age exists and whose
/// map for either age is `current`; the Market when none is.
#[must_use]
pub fn age_switch_target(current: &str, child: bool) -> usize {
    DESTINATIONS.iter().position(|d| d.arrival(!child).is_some() && d.has_map(current)).unwrap_or(MARKET)
}

// ---- why a teleport was not sent ----

/// Why a teleport or an age switch was not sent (the control bridge's and the API's reply says it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// No destination of that number.
    #[error("no such destination")]
    NoSuchDestination,
    /// The last request is less than 8 s old.
    #[error("another teleport is still in progress (one every 8 s)")]
    InProgress,
    /// The game's event manager (or one of the calls) is not there.
    #[error("the game's event manager is not there yet")]
    NoEventManager,
    /// An event plays.
    #[error("an event is playing (a cutscene, a map change's)")]
    EventPlaying,
    /// A map loads.
    #[error("a map is loading")]
    Loading,
    /// The destination has no map for the child.
    #[error("this destination has no map for the child")]
    NoChildMap,
    /// The destination has no map for the adult.
    #[error("this destination has no map for the adult")]
    NoAdultMap,
    /// No guest memory for the request's strings.
    #[error("out of memory")]
    OutOfMemory,
    /// The request's arg could not be built.
    #[error("the game's event request could not be built")]
    NotBuilt,
    /// The age switch found no `Sequence_IsChildhood`.
    #[error("Hero's age is not in the game's data (Sequence_IsChildhood not found)")]
    AgeUnknown,
    /// The age switch could not write `Sequence_IsChildhood`.
    #[error("Hero's age could not be written (Sequence_IsChildhood)")]
    AgeNotWritten,
    /// An input recording plays: it takes its own teleports and age switches, no others.
    #[error("an input recording is playing: its own teleports and age switches are taken")]
    RecordingPlays,
}

impl Refusal {
    /// A stable number for the refusal: 1 no such destination ... 12 a recording plays.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            Refusal::NoSuchDestination => 1,
            Refusal::InProgress => 2,
            Refusal::NoEventManager => 3,
            Refusal::EventPlaying => 4,
            Refusal::Loading => 5,
            Refusal::NoChildMap => 6,
            Refusal::NoAdultMap => 7,
            Refusal::OutOfMemory => 8,
            Refusal::NotBuilt => 9,
            Refusal::AgeUnknown => 10,
            Refusal::AgeNotWritten => 11,
            Refusal::RecordingPlays => 12,
        }
    }
}

/// A map change sent: the map it goes to, and whether the game's event manager took the request (0 is sometimes
/// only slow: the follow-up checks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    /// The map.
    pub map: &'static str,
    /// Whether the event manager answered other than 0.
    pub accepted: bool,
}

/// Whether the teleport's follow-up sends a request again.
///
/// A request is sometimes answered 0 and then dropped by the game: nothing is reserved (`Sequence_ReservedNextBanc`
/// ""), no event plays and Hero is still where he was, so the map never changes and the control bridge's
/// `teleport --arrive` times out. In scripted runs on an RTX 3080 that was 6 of 159 requests, 4 of them the first one
/// a few frames after a save had loaded. Such a request is sent once more; one the game answered other than 0, one
/// under way (a map reserved, an event playing, the map loading) or arrived is left alone, and one resent already is
/// not sent a third time. `wanted`: the map the request was for (`None` when none was sent).
#[must_use]
pub fn dropped(
    reserved: &str,
    current: &str,
    wanted: Option<&str>,
    event_playing: bool,
    loading: bool,
    answer: u64,
    resent: bool,
) -> bool {
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else { return false };
    if answer != 0 || resent || event_playing || loading || !reserved.is_empty() {
        return false;
    }
    current != wanted
}

// ---- the game's state, read ----

/// The game's event manager, `None` before it is made.
#[must_use]
pub fn event_manager() -> Option<u64> {
    let holder = mem::read_ptr(Location::state_eventMgr.addr(), 0)?;
    mem::read_ptr(holder, 0)
}

/// Whether an event (a cutscene, a map change's) plays: the Main sequence's "Event" test.
#[must_use]
pub fn event_playing() -> bool {
    event_manager().and_then(|e| layout::EVENT_PLAYING.read(e)).is_some_and(|v| v != 0)
}

fn child_now(mgr: Option<GameData>) -> Option<bool> {
    mgr?.bool(layout::SEQ_IS_CHILDHOOD)
}

fn text_of(mgr: Option<GameData>, hash: u32) -> String {
    mgr.and_then(|m| m.text(hash)).unwrap_or_default()
}

/// The event a teleport plays (the C's `HOS_GAME_TELEPORT_EVENT`, a C-era experiment's switch, is gone).
fn teleport_event() -> &'static str {
    "Dm_SY_BancChangeGo"
}

/// Whether a teleport sets the event's starter (the C's `HOS_GAME_TELEPORT_STARTER`, gone with the other).
fn teleport_with_starter() -> bool {
    true
}

// ---- the teleport's state and what Hero's update does with it ----

/// A teleport sent no more often than this.
pub const TELEPORT_GAP_NS: i64 = 8_000_000_000;
/// The follow-up looks at a request this long after it was sent.
pub const TELEPORT_CHECK_NS: i64 = 1_500_000_000;

/// The last request's state, for the 8 s guard and the follow-up.
#[derive(Debug, Default)]
struct Teleport {
    requested_at: i64,
    check_at: i64,
    destination: usize,
    /// The event manager's answer to the last request.
    answer: u64,
    /// The follow-up sent this request again: not a third time.
    resent: bool,
    /// The map of the last request sent, which the follow-up checks (a later call that is refused does not cancel its
    /// retry).
    pending: Option<&'static str>,
}

/// What Hero's update keeps for travel: the teleport's state, the guest memory of its strings, and the refreshes'
/// clocks. One, owned by the Debug tab's tools ([`crate::debug`]), which hold it only on the game thread updating
/// Hero.
#[derive(Debug)]
pub struct Traveller {
    last: Teleport,
    /// The request's strings (guest memory that stays): 0 until first needed.
    strings: u64,
    inventory_next: i64,
    probed: bool,
    /// The last map line logged.
    logged: String,
    map_next: i64,
    refreshes: u32,
    tokens: Option<i32>,
    pieces: Option<i32>,
    pose_last: i64,
}

impl Default for Traveller {
    fn default() -> Self {
        Self::new()
    }
}

impl Traveller {
    /// Nothing asked yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last: Teleport { requested_at: 0, check_at: 0, destination: 0, answer: 0, resent: false, pending: None },
            strings: 0,
            inventory_next: 0,
            probed: false,
            logged: String::new(),
            map_next: 0,
            refreshes: 0,
            tokens: None,
            pieces: None,
            pose_last: 0,
        }
    }

    /// Sends the event request that takes Hero to destination `index` for his age (`game_teleport`), from his update
    /// (`actor` is his, the event's starter). What the request's answer is, is only logged and kept for the
    /// follow-up: [`Sent::accepted`].
    pub fn teleport(&mut self, g: &mut GuestCtx<'_>, actor: u64, index: usize) -> Result<Sent, Refusal> {
        let d = DESTINATIONS.get(index).ok_or(Refusal::NoSuchDestination)?;
        let now = host_sys::time::now_ns();
        if self.last.requested_at != 0 && now - self.last.requested_at < TELEPORT_GAP_NS {
            log::info("cheats: teleport ignored, a request is still in progress");
            return Err(Refusal::InProgress);
        }
        let events = event_manager();
        let Some(events) = events.filter(|_| calls::has_event_request()) else {
            log::info(&format!("cheats: teleport unavailable (event manager {:#x})", events.unwrap_or(0)));
            return Err(Refusal::NoEventManager);
        };
        if layout::EVENT_PLAYING.read(events).is_some_and(|v| v != 0) {
            log::info("cheats: teleport waits until the current event ends");
            return Err(Refusal::EventPlaying);
        }
        let mgr = GameData::current();
        if mgr.and_then(|m| m.bool(layout::SEQ_IS_LOADING_BANC)) == Some(true) {
            log::info("cheats: teleport ignored while a map loads");
            return Err(Refusal::Loading);
        }
        let child = child_now(mgr).unwrap_or_else(|| {
            log::info("cheats: Sequence_IsChildhood not found, using child maps");
            true
        });
        let age = if child { "child" } else { "adult" };
        let Some(to) = d.arrival(child) else {
            log::info(&format!("cheats: teleport {index} has no {age} map"));
            return Err(if child { Refusal::NoChildMap } else { Refusal::NoAdultMap });
        };
        // (the game's names: a start position is looked for in the map, then in the other age's)
        let map = place(to.map, &[]);
        let other = d.arrival(!child).map(|a| place(a.map, &[]));
        let maps: Vec<&str> = core::iter::once(map).chain(other).collect();
        let to = Arrival { map, start: place(to.start, &maps), boot: place(to.boot, &maps) };

        // The event reads its string arguments after this request returns, so they live in memory that stays.
        if self.strings == 0 {
            self.strings = host_sys::mem::sys_alloc(layout::STRINGS_SIZE, layout::STRINGS_ALIGN).unwrap_or(0);
        }
        let strings = self.strings;
        if strings == 0 {
            return Err(Refusal::OutOfMemory);
        }
        let _ = mem::write_bytes(strings, 0, &[0u8; layout::STRINGS_SIZE as usize]);
        let _ = mem::write_bytes(strings, 0, &with_nul(to.map));
        let _ = mem::write_bytes(strings, layout::STRINGS_START_AT, &with_nul(to.start));
        let _ = mem::write_bytes(strings, layout::STRINGS_BOOT_AT, &with_nul(to.boot));

        let event = teleport_event();
        let with_starter = teleport_with_starter();
        let arg = (g.sp().wrapping_sub(layout::EVENT_ARG_SIZE + layout::EVENT_ARG_GAP)) & !0xf;
        let mut ok = calls::make_arg(g, arg).is_ok();
        {
            // the event's name: the arg points at its buffer, with the buffer's capacity beside it
            let name = with_nul(event);
            let buf = layout::ARG_EVENT_NAME.read_ptr(arg).unwrap_or(0);
            let cap = layout::ARG_EVENT_NAME_CAP.read(arg).unwrap_or(0);
            let fits = buf != 0 && name.len() as u64 <= u64::from(cap) && mem::at(buf, 0, name.len() as u64).is_some();
            if !fits {
                ok = false;
            } else if ok {
                ok = mem::write_bytes(buf, 0, &name);
            }
        }
        ok = ok && event_arg(arg, "NextBanc", EventArg::Text(strings));
        ok = ok && event_arg(arg, "NextStartPos", EventArg::Text(strings + layout::STRINGS_START_AT));
        ok = ok && event_arg(arg, "BootEventName", EventArg::Text(strings + layout::STRINGS_BOOT_AT));
        ok = ok && event_arg(arg, "IsCheckAir", EventArg::Bool(false));
        if ok && with_starter {
            // the starter actor, as OneShotEventMemberRequestEventByEventName sets it
            let _ = calls::set_connection(g, arg, arg + layout::ARG_STARTER_CONNECTION, actor);
        }
        let answer = if ok { calls::request(g, events, arg).unwrap_or(0) } else { 0 };
        // SeqOneShotRequestEvent's clean-up of the arg's two actor links
        for hero in [layout::ARG_OTHER_CONNECTION, layout::ARG_STARTER_CONNECTION] {
            let _ = mem::write::<u64>(arg, hero, layout::HERO_RELEASED);
            let _ = calls::release_connection(g, arg, arg + hero);
        }
        // A map-hiding area can leave this saved flag set when a debug teleport skips its exit. Only clear it once
        // the event manager takes the request; the destination may hide its own minimap. The game's Bool setter
        // queues the change for the live value and the save's copy (writing only the live byte restores the HUD until
        // the next load, but the save keeps the old hidden value).
        if ok && answer != 0 && mgr.and_then(|m| m.bool(layout::MAP_ICON_DEACTIVATE)) == Some(true) {
            let setter = Location::flags_setBool.func().is_some();
            match mgr {
                Some(m) if setter => {
                    let _ = m.set_bool_queued(g, layout::MAP_ICON_DEACTIVATE, false);
                    log::info(
                        "cheats: teleport: the area left had hidden the minimap (MapIconDeactivateByAreaActor): \
                         restore queued",
                    );
                }
                // (another game build: said, so a report's log shows why the minimap stayed away)
                _ => log::info(&format!(
                    "cheats: teleport: the area left had hidden the minimap (MapIconDeactivateByAreaActor): {} not \
                     found, left hidden",
                    if setter { "the game data manager" } else { "the game's Bool setter" }
                )),
            }
        }
        self.last.requested_at = now;
        self.last.check_at = now + TELEPORT_CHECK_NS;
        self.last.resent = false; // (a new request: the follow-up may send it once more)
        self.last.destination = index;
        self.last.pending = ok.then_some(to.map);
        self.last.answer = answer;
        log::info(&format!(
            "cheats: teleport {age} to {} at {} (boot {}, event {event}, starter {}): request {}, result {answer:#x}",
            to.map,
            to.start,
            to.boot,
            u8::from(with_starter),
            if ok { "sent" } else { "not built" },
        ));
        if ok { Ok(Sent { map: to.map, accepted: answer != 0 }) } else { Err(Refusal::NotBuilt) }
    }

    /// The age switch (`game_toggle_age`): flips `Sequence_IsChildhood` (what the Sanctuary's event sets) and
    /// reloads Hero's map through the teleport, or the Market when his map is no destination's, so the other age's
    /// map and Hero load. Undone when the map change is not sent.
    pub fn toggle_age(&mut self, g: &mut GuestCtx<'_>, actor: u64) -> Result<Sent, Refusal> {
        let mgr = GameData::current();
        let Some(child) = child_now(mgr) else {
            log::info("cheats: age toggle: Sequence_IsChildhood not found");
            return Err(Refusal::AgeUnknown);
        };
        let current = text_of(mgr, layout::SEQ_CURRENT_BANC);
        let target = age_switch_target(&current, child);
        let Some(m) = mgr.filter(|m| m.set_bool(layout::SEQ_IS_CHILDHOOD, !child).is_ok()) else {
            log::info("cheats: age toggle: could not write Sequence_IsChildhood");
            return Err(Refusal::AgeNotWritten);
        };
        log::info(&format!(
            "cheats: age toggle: {} -> {}, reloading via destination {target} (current map \"{current}\")",
            if child { "child" } else { "adult" },
            if child { "adult" } else { "child" },
        ));
        self.teleport(g, actor, target).inspect_err(|_| {
            let _ = m.set_bool(layout::SEQ_IS_CHILDHOOD, child);
            log::info("cheats: age toggle undone, the map change was not requested");
        })
    }

    /// The teleport's follow-up (`game_teleport_followup`), 1.5 s after a request: one the game dropped is sent once
    /// more, the 8 s guard aside, so the control bridge's wait for the map sees it arrive.
    pub fn followup(&mut self, g: &mut GuestCtx<'_>, actor: u64) {
        if self.last.check_at == 0 || host_sys::time::now_ns() < self.last.check_at {
            return;
        }
        self.last.check_at = 0;
        let mgr = GameData::current();
        let next = text_of(mgr, layout::SEQ_RESERVED_NEXT_BANC);
        let current = text_of(mgr, layout::SEQ_CURRENT_BANC);
        let playing = event_playing();
        let loading = mgr.and_then(|m| m.bool(layout::SEQ_IS_LOADING_BANC)).unwrap_or(false);
        log::info(&format!(
            "cheats: teleport check: reserved \"{next}\", current \"{current}\", event playing {}",
            u8::from(playing)
        ));
        let t = &self.last;
        if dropped(&next, &current, t.pending, playing, loading, t.answer, t.resent) {
            let pending = t.pending.unwrap_or_default();
            log::info(&format!(
                "cheats: teleport to {pending} dropped by the game (answered 0, nothing reserved, no event): \
                 sending it again"
            ));
            self.last.requested_at = 0;
            let destination = self.last.destination;
            let sent = self.teleport(g, actor, destination);
            self.last.resent = true; // (teleport set it for a new request: this one is the same)
            if let Err(why) = sent {
                log::info(&format!("cheats: teleport to {pending}: not sent again: {why}"));
            }
        }
    }

    /// The Inventory page's counts and Hero's age for the Debug tab, twice a second, published for the menu
    /// ([`inventory`]); the map line logged when Hero's map or age changes (where a log's problem happened: the bug
    /// report's "Where in the game" reads the last such line); and once, the inventory probe.
    pub fn refresh_inventory(&mut self, g: &mut GuestCtx<'_>, now: i64) {
        if now < self.inventory_next {
            return;
        }
        self.inventory_next = now + 500_000_000;
        let counts: Vec<Option<i32>> = INVENTORY_ITEMS.iter().map(|name| item_count(g, name)).collect();
        // (a save's counts read: the first item's is known)
        let loaded = counts.first().copied().flatten().is_some();
        let mgr = GameData::current();
        let child = child_now(mgr);
        // (Hero's age for the Debug tab's Switch age row, none with no save loaded: Sequence_IsChildhood)
        let age = if loaded { child.map(Age::of_child) } else { None };
        *lock(&INVENTORY) = Inventory { counts, age };
        if !loaded && !self.logged.is_empty() {
            // back at the title or the file select: the summary's time there is not the last map's, nor is Hero's
            // last place in the field
            self.logged.clear();
            let mut p = lock(&PERF);
            p.map.clear();
            p.pose = None;
            p.turf = None;
        }
        if loaded && let Some(map) = mgr.and_then(|m| m.text(layout::SEQ_CURRENT_BANC)).filter(|m| !m.is_empty()) {
            let age = match child {
                Some(true) => "child",
                Some(false) => "adult",
                None => "age not known",
            };
            first_night_fix(g, mgr, &map, child);
            let line = format!("{map} ({age})");
            if line != self.logged {
                log::info(&format!("map: {line}"));
                let mut p = lock(&PERF);
                p.map.clone_from(&line);
                // (the pose is of the map before: the next update of Hero's gives this one's; the turf's place too)
                p.pose = None;
                p.turf = None;
                self.logged = line;
            }
        }
        if !self.probed && pouch_count(g, "Item_GreatTreeSeed").is_some() {
            // (each editor value, then the other pouch spellings: several short lines, the log cuts long ones)
            self.probed = true;
            let total = INVENTORY_ITEMS.len() + INVENTORY_PROBES.len();
            let mut line = String::new();
            for i in 0..total {
                let (name, count) = if let Some(name) = INVENTORY_ITEMS.get(i) {
                    (*name, item_count(g, name))
                } else {
                    let name = INVENTORY_PROBES[i - INVENTORY_ITEMS.len()];
                    (name, pouch_count(g, name))
                };
                line.push_str(&format!(" {name}={}", count.unwrap_or(-1)));
                if line.len() > 300 || i + 1 == total {
                    log::info(&format!("cheats: inventory probe:{line}"));
                    line.clear();
                }
            }
        }
    }

    /// Where Hero is, every 250 ms, for the control bridge's thread, the input movie and the Discord status
    /// (`game_map_refresh`): his map (the last one known: it stays through loads and menus, where Hero is not
    /// updated), whether an event plays, a map loads, he is the child, and his numbers. His Gold Spider tokens and
    /// pieces of heart are counted by a call into the game, so every 2 s, and handed to the player service too.
    pub fn refresh_map(&mut self, g: &mut GuestCtx<'_>, now: i64) {
        if now < self.map_next {
            return;
        }
        self.map_next = now + 250_000_000;
        let mgr = GameData::current();
        let Some(map) = mgr.and_then(|m| m.text(layout::SEQ_CURRENT_BANC)).filter(|m| !m.is_empty()) else {
            return;
        };
        // (a flag not found reads as the game's getter wrote it: not loading, the adult)
        let situation = Situation {
            event: event_playing(),
            loading: mgr.and_then(|m| m.bool(layout::SEQ_IS_LOADING_BANC)).unwrap_or(false),
            child: child_now(mgr).unwrap_or(false),
        };
        let number = |hash: u32| {
            mgr.and_then(|m| m.number(FlagKind::Int, hash)).filter(|v| (0..100_000).contains(v)).map(|v| v as i32)
        };
        let max_life = number(layout::PLAYER_MAX_LIFE);
        if self.refreshes.is_multiple_of(8) {
            // (the Gold Spider tokens, as the Inventory page counts them; the pieces of heart he found: from those
            // he holds, 0-3, his most life and the boss containers he took)
            self.tokens = pouch_count(g, "Item_Token_Gold");
            let containers = heart_containers_taken();
            self.pieces = heart_pieces_total(max_life, containers, pouch_count(g, "Obj_Heart_Piece"));
            crate::player::progress(
                self.tokens.and_then(|n| u32::try_from(n).ok()),
                self.pieces.and_then(|n| u32::try_from(n).ok()),
            );
        }
        self.refreshes = self.refreshes.wrapping_add(1);
        let stats = Stats {
            life: number(layout::PLAYER_LIFE),
            max_life,
            rupees: number(layout::PLAYER_RUPEES),
            tokens: self.tokens,
            pieces: self.pieces,
        };
        *lock(&WHERE) = Where { map, situation: Some(situation), stats };
    }

    /// The performance summary's pose (`game_perf_pose`): Hero's position and the gameplay camera's yaw and pitch, at
    /// most every 250 ms while the summary tracks ([`perf_tracking`]); no game memory is read while it does not. While
    /// an event plays there is no pose (the event's camera keeps its authored angle), nor for a value no place or
    /// view has (a stray read).
    pub fn perf_pose(&mut self, actor: u64) {
        if !PERF_ON.load(Ordering::Relaxed) {
            return;
        }
        let now = host_sys::time::now_ns();
        if now - self.pose_last < PERF_POSE_EVERY_NS {
            return;
        }
        self.pose_last = now;
        // (camera zero's view is the gameplay one only while it is that type, as the flight and the free camera check)
        let pose = (!event_playing())
            .then(crate::debug::gameplay_view)
            .flatten()
            .filter(|&view| crate::debug::is_gameplay_view(view))
            .and_then(crate::debug::camera_angles)
            .and_then(|(yaw, pitch)| {
                let pos = read_pos(actor)?;
                Some([pos[0], pos[1], pos[2], yaw, pitch])
            });
        lock(&PERF).pose = pose.map(|p| (p, now));
    }

    /// Hero's position for the renderer's simulated turf around him (#2772, `game_turf_actor_position`): at each of his
    /// updates, whatever the camera; none for a value no place has (a stray read).
    pub fn turf_actor(actor: u64) {
        let now = host_sys::time::now_ns();
        lock(&PERF).turf = read_pos(actor).map(|p| (p, now));
    }
}

/// Hero's position as the simulated turf around him follows it (#2772): fresh (updated within a second) and on a map;
/// `None` before play, at the title, after a load until his next update.
#[must_use]
pub fn turf_actor_position() -> Option<[f32; 3]> {
    let now = host_sys::time::now_ns();
    let p = lock(&PERF);
    p.turf.filter(|&(_, when)| !p.map.is_empty() && now - when < PERF_POSE_STALE_NS).map(|(pos, _)| pos)
}

fn with_nul(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

/// Hero's position, when every coordinate is a place (finite, within 1e6).
fn read_pos(actor: u64) -> Option<[f32; 3]> {
    let mut pos = [0f32; 3];
    for (i, p) in pos.iter_mut().enumerate() {
        *p = mem::read::<f32>(actor, layout::ACTOR_POS + 4 * i as u64).filter(|v| v.is_finite() && v.abs() <= 1e6)?;
    }
    Some(pos)
}

/// One argument of an event request's arg: a string's pointer (which the request does not copy) or a bool.
#[derive(Debug, Clone, Copy)]
enum EventArg {
    Text(u64),
    Bool(bool),
}

/// Adds one argument to the request's arg at `arg`, as `QueryBancChangeEventRequestArg` fills them: `false` when the
/// arg is full or the name does not fit its entry's buffer.
fn event_arg(arg: u64, name: &str, value: EventArg) -> bool {
    let capacity = layout::ARG_CAPACITY.read(arg).unwrap_or(0);
    let count = layout::ARG_COUNT.read(arg).unwrap_or(0);
    if count >= capacity {
        return false;
    }
    let Some(entries) = layout::ARG_ENTRIES.read(arg) else { return false };
    let entry = entries.wrapping_add(u64::from(count) * layout::ARG_ENTRY_SIZE);
    let buf = layout::ENTRY_NAME.read_ptr(entry).unwrap_or(0);
    let cap = layout::ENTRY_NAME_CAP.read(entry).unwrap_or(0);
    let name = with_nul(name);
    if buf == 0 || name.len() as u64 > u64::from(cap) || !mem::write_bytes(buf, 0, &name) {
        return false;
    }
    let (kind, written) = match value {
        EventArg::Bool(b) => (layout::ARG_BOOL, layout::ENTRY_VALUE_BOOL.write(entry, u8::from(b))),
        EventArg::Text(p) => (layout::ARG_STRING, layout::ENTRY_VALUE.write(entry, p)),
    };
    written && layout::ENTRY_TYPE.write(entry, kind) && layout::ARG_COUNT.write(arg, count + 1)
}

// ---- the queue of map changes asked from other threads (the control bridge, the API, the input movie) ----

/// An ask's number: what came of it is read by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket(pub i32);

/// What was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// A teleport to the destination of that number.
    Teleport(usize),
    /// The age switch, to the adult (`true`) or the child. The age wanted is checked when it is taken (the asker's
    /// sample of Hero's age can be old): Hero already that age, nothing is done.
    Age {
        /// The adult wanted.
        adult: bool,
    },
}

/// What came of an ask that was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The map change was sent: the map it goes to, and whether the game's event manager took the request.
    Sent {
        /// The map.
        map: String,
        /// The event manager's answer was not 0.
        accepted: bool,
    },
    /// Not sent, and why.
    Refused(Refusal),
    /// (The age switch) Hero was that age already: nothing done.
    AlreadyThatAge,
}

impl Outcome {
    /// The outcome of a teleport or age switch made.
    #[must_use]
    pub fn of(r: Result<Sent, Refusal>) -> Self {
        match r {
            Ok(s) => Outcome::Sent { map: s.map.to_owned(), accepted: s.accepted },
            Err(why) => Outcome::Refused(why),
        }
    }
}

/// Where an ask is (`hos_game_teleport_result`'s answer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketState {
    /// Not taken yet, or being taken.
    Waiting,
    /// Taken, and what came of it.
    Done(Outcome),
    /// Replaced by a later ask, or cancelled (or no such ticket).
    Gone,
}

/// The queue: one ask waiting at most (a later one replaces it), the one being taken, and the last one done.
#[derive(Debug, Default)]
struct BridgeQueue {
    asked: Option<Ask>,
    ticket: i32,
    /// The ticket taken by Hero's update and not done yet (not replaced meanwhile).
    taking: i32,
    done: Option<(i32, Outcome)>,
}

impl BridgeQueue {
    const fn new() -> Self {
        Self { asked: None, ticket: 0, taking: 0, done: None }
    }

    fn ask(&mut self, a: Ask) -> Ticket {
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.asked = Some(a);
        Ticket(self.ticket)
    }

    fn state(&self, t: Ticket) -> TicketState {
        match &self.done {
            Some((done, outcome)) if *done == t.0 => TicketState::Done(outcome.clone()),
            // (taking 0 is none taken: no ticket is 0)
            _ if (self.taking != 0 && self.taking == t.0) || (self.ticket == t.0 && self.asked.is_some()) => {
                TicketState::Waiting
            }
            _ => TicketState::Gone,
        }
    }

    fn cancel(&mut self, t: Ticket) {
        if self.ticket == t.0 {
            self.asked = None;
        }
    }

    fn take(&mut self) -> Option<(Ticket, Ask)> {
        let a = self.asked.take()?;
        self.taking = self.ticket;
        Some((Ticket(self.ticket), a))
    }

    fn finish(&mut self, t: Ticket, outcome: Outcome) {
        self.done = Some((t.0, outcome));
        self.taking = 0;
    }
}

static BRIDGE: Mutex<BridgeQueue> = Mutex::new(BridgeQueue::new());
/// Whether an ask waits: Hero's every update reads this one word, not the lock.
static BRIDGE_ASKED: AtomicBool = AtomicBool::new(false);

fn ask(a: Ask) -> Ticket {
    let mut q = lock(&BRIDGE);
    let t = q.ask(a);
    BRIDGE_ASKED.store(true, Ordering::Release);
    t
}

/// Asks for a teleport to destination `index` (`hos_game_teleport_ask`), taken at Hero's next update in play; `None`
/// for no such destination. A later ask replaces one not taken yet.
pub fn ask_teleport(index: usize) -> Option<Ticket> {
    (index < DESTINATIONS.len()).then(|| ask(Ask::Teleport(index)))
}

/// Asks for the age switch to the adult (`true`) or the child (`hos_game_age_ask`), as a teleport is asked.
pub fn ask_age(adult: bool) -> Ticket {
    ask(Ask::Age { adult })
}

/// Where an ask is (`hos_game_teleport_result`).
#[must_use]
pub fn ticket_state(t: Ticket) -> TicketState {
    lock(&BRIDGE).state(t)
}

/// Drops an ask not taken yet (`hos_game_teleport_cancel`: the asker gave up waiting; it is not taken later behind
/// its back).
pub fn cancel(t: Ticket) {
    let mut q = lock(&BRIDGE);
    q.cancel(t);
    if q.asked.is_none() {
        BRIDGE_ASKED.store(false, Ordering::Release);
    }
}

/// The ask waiting, taken (Hero's update): it stays "waiting" to the asker until [`finish`].
pub(crate) fn take() -> Option<(Ticket, Ask)> {
    if !BRIDGE_ASKED.load(Ordering::Acquire) {
        return None;
    }
    let mut q = lock(&BRIDGE);
    BRIDGE_ASKED.store(false, Ordering::Release);
    q.take()
}

/// What came of an ask taken.
pub(crate) fn finish(t: Ticket, outcome: Outcome) {
    lock(&BRIDGE).finish(t, outcome);
}

// ---- where Hero is: the map lock's ----

/// Whether an event plays, a map loads, Hero is the child, as last read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Situation {
    /// An event (a cutscene, a map change's) plays.
    pub event: bool,
    /// A map loads.
    pub loading: bool,
    /// Hero is the child.
    pub child: bool,
}

/// Hero's numbers, each `None` when not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// His life, in quarter hearts.
    pub life: Option<i32>,
    /// His most life, in quarter hearts.
    pub max_life: Option<i32>,
    /// His rupees.
    pub rupees: Option<i32>,
    /// His Gold Spider tokens.
    pub tokens: Option<i32>,
    /// The pieces of heart he found in all.
    pub pieces: Option<i32>,
}

#[derive(Debug, Default)]
struct Where {
    map: String,
    situation: Option<Situation>,
    stats: Stats,
}

static WHERE: Mutex<Where> = Mutex::new(Where { map: String::new(), situation: None, stats: STATS_NONE });
const STATS_NONE: Stats = Stats { life: None, max_life: None, rupees: None, tokens: None, pieces: None };

/// The map Hero was last seen in (`hos_game_current_map`), `None` before any.
#[must_use]
pub fn current_map() -> Option<String> {
    let w = lock(&WHERE);
    (!w.map.is_empty()).then(|| w.map.clone())
}

/// Whether an event plays, a map loads, Hero is the child, with the map (`hos_game_state`); `None` before any.
#[must_use]
pub fn situation() -> Option<Situation> {
    lock(&WHERE).situation
}

/// Hero's numbers, with the map (`hos_game_stats`, the Discord status's); `None` before any.
#[must_use]
pub fn stats() -> Option<Stats> {
    let w = lock(&WHERE);
    w.situation.map(|_| w.stats)
}

// ---- the pieces of heart ----

/// The boss heart containers there are (one in each of the eight dungeons with a boss).
pub const HEART_CONTAINERS: i32 = 8;

/// The pieces of heart found in all (`heart_pieces_total`), from Hero's most life in quarter hearts, the boss
/// containers he has taken and the pieces he holds (0 to 3): `4 * (hearts - 3 - containers) + held`. `None` when one
/// is not known or they do not add up.
#[must_use]
pub fn heart_pieces_total(max_life: Option<i32>, containers: Option<i32>, held: Option<i32>) -> Option<i32> {
    let (max_life, containers, held) = (max_life?, containers?, held?);
    if max_life < 12 || max_life % 4 != 0 || !(0..=HEART_CONTAINERS).contains(&containers) || !(0..=3).contains(&held) {
        return None;
    }
    Some(4 * (max_life / 4 - 3 - containers) + held).filter(|t| (0..=99).contains(t))
}

/// The boss containers Hero has taken, as a mod counts them (`player.provideStat("heartContainers")`, the system mod
/// Heart containers'), -1 while none gives it.
static HEART_CONTAINERS_TAKEN: AtomicI32 = AtomicI32::new(-1);

/// The boss containers Hero has taken, as a mod gives them (any thread; the map refresh reads it every 2 s): `None`
/// while no mod gives them, so the pieces of heart are not known. A count outside 0 to 8 is not taken.
pub fn set_heart_containers_taken(taken: Option<i32>) {
    let v = taken.filter(|n| (0..=HEART_CONTAINERS).contains(n)).unwrap_or(-1);
    HEART_CONTAINERS_TAKEN.store(v, Ordering::Relaxed);
}

/// The boss containers Hero has taken, as a mod gave them last ([`set_heart_containers_taken`]).
#[must_use]
pub fn heart_containers_taken() -> Option<i32> {
    Some(HEART_CONTAINERS_TAKEN.load(Ordering::Relaxed)).filter(|&n| n >= 0)
}

// ---- the Inventory page's counts ----

/// The Inventory page's items by their pouch names, in the menu's order (gpu/vk/game_cheat_items.h's `GAME_ITEM`s: an
/// edit's action names an item by its place here). The pouch names come from the game's own event flows and actor
/// packs.
pub const INVENTORY_ITEMS: &[&str] = &[
    // Equipment
    "Weapon_Sword_ForestFolk",
    "Weapon_Sword_Master",
    "Weapon_Sword_Giant",
    "Weapon_Sword_BigStoneClan",
    "Weapon_Shield_GreatTree",
    "Weapon_Shield_Highland",
    "Weapon_Shield_Mirror",
    "Armor_Adult_StoneClan",
    "Armor_Adult_RiverClan",
    "Armor_Adult_HeavyBoot",
    "Armor_Adult_HoverBoot",
    // Items
    "Item_GreatTreeStick",
    "Item_GreatTreeNut",
    "Item_Bomb",
    "Item_Bombchu",
    "Weapon_Range_SlingShot",
    "Item_GreatTreeSeed",
    "Weapon_Range_Bow",
    "Item_Arrow_Normal",
    "Item_Arrow_Fire",
    "Item_Arrow_Ice",
    "Item_Arrow_Light",
    "Item_DinFire",
    "Item_GaleWind",
    "Item_AegisLove",
    "Item_ClayFlute_Fairy",
    "Item_ClayFlute_Time",
    "Item_Grapple",
    "Item_LongGrapple",
    "Item_Boomerang",
    "Item_GlassTruth",
    "Item_PlantBean",
    "Item_Hammer",
    "Item_Bottle",
    "Item_MonarchLetter",
    // Masks
    "Armor_Child_Mask_Keaton",
    "Armor_Child_Mask_Skull",
    "Armor_Child_Mask_Spooky",
    "Armor_Child_Mask_Bunny",
    "Armor_Child_Mask_StoneClan",
    "Armor_Child_Mask_RiverClan",
    "Armor_Child_Mask_DesertClan",
    "Armor_Child_Mask_Truth",
    // Upgrades
    "Item_Gauntlet_StoneClan",
    "Armor_Adult_Gauntlet_Silver",
    "Armor_Adult_Gauntlet_Gold",
    "Item_Scale_Silver",
    "Item_Scale_Gold",
    "Item_BombBag_Small",
    "Item_BombBag_Medium",
    "Item_BombBag_Large",
    "Item_Quiver_Small",
    "Item_Quiver_Medium",
    "Item_Quiver_Large",
    "Item_BulletBag_Small",
    "Item_BulletBag_Medium",
    "Item_BulletBag_Large",
    "Item_Wallet_Medium",
    "Item_Wallet_Large",
    "Item_FairyBless_MP",
    "Item_FairyBless_MPDouble",
    "Item_FairyBless_DefenseDouble",
    // Quest
    "Item_Stone_Forest",
    "Item_Stone_Fire",
    "Item_Stone_Water",
    "Item_Medal_Forest",
    "Item_Medal_Fire",
    "Item_Medal_Water",
    "Item_Medal_Shadow",
    "Item_Medal_Spirit",
    "Item_Medal_Light",
    "Item_Melody_MonarchLullaby",
    "Item_Melody_SteedSong",
    "Item_Melody_ForestFriendSong",
    "Item_Melody_SunSong",
    "Item_Melody_TimeSong",
    "Item_Melody_StormSong",
    "Item_Melody_ForestMinuet",
    "Item_Melody_FireBolero",
    "Item_Melody_WaterSerenade",
    "Item_Melody_ShadowNocturne",
    "Item_Melody_SpiritRequiem",
    "Item_Melody_LightPrelude",
    "Item_AgonyStone",
    "Item_Token_DesertClan",
    "Item_Token_Gold",
    // More Upgrades (after the rest: an item's place is in its edits' codes, so new items go last)
    "Item_StickBag_Small",
    "Item_StickBag_Medium",
    "Item_StickBag_Large",
    "Item_NutBag_Small",
    "Item_NutBag_Medium",
    "Item_NutBag_Large",
];

/// Other spellings the game might use for the same items: logged once with the counts, for checking
/// (`GAME_CHEAT_ITEM_PROBES`).
pub const INVENTORY_PROBES: &[&str] = &[
    "Item_Sword_ForestFolk",
    "Item_Sword_Giant",
    "Item_Sword_BigStoneClan",
    "Item_Shield_Mirror",
    "Item_Range_Bow",
    "Item_Range_SlingShot",
    "Weapon_Range_Grapple",
    "Weapon_Range_LongGrapple",
    "Weapon_Boomerang",
    "Weapon_Hammer",
    "Item_HeavyBoot",
    "Item_HoverBoot",
    "Item_Mask_Keaton",
    "Item_Gauntlet_Silver",
    "Armor_GlassTruth",
    "Armor_Child_GlassTruth",
    "Armor_Adult_GlassTruth",
    "Armor_Child_Gauntlet_StoneClan",
    "Item_Wallet_Small",
];

/// Hero's age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    /// The child.
    Child,
    /// The adult.
    Adult,
}

impl Age {
    /// The age of `Sequence_IsChildhood`'s value.
    #[must_use]
    pub const fn of_child(child: bool) -> Self {
        if child { Age::Child } else { Age::Adult }
    }
}

/// The Inventory page's counts (by [`INVENTORY_ITEMS`]' order, `None` not known) and Hero's age for the Switch age
/// row (`None`: no save loaded), as Hero's update last read them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Each item's count.
    pub counts: Vec<Option<i32>>,
    /// Hero's age.
    pub age: Option<Age>,
}

static INVENTORY: Mutex<Inventory> = Mutex::new(Inventory { counts: Vec::new(), age: None });

/// The Inventory page's counts and Hero's age as last read (the C's `rx_option_set(GAME_CHEAT_ITEM_BASE + i, ...)`
/// and `GAME_CHEAT_AGE_ID`: the menu reads these now).
#[must_use]
pub fn inventory() -> Inventory {
    lock(&INVENTORY).clone()
}

/// A learned song's flag (a saved `IsGet.<actor>` Bool), by its pouch name; `None` for an item that is no song.
#[must_use]
pub fn song_flag(name: &str) -> Option<u32> {
    layout::SONG_FLAGS.iter().find(|(n, _)| *n == name).map(|&(_, h)| h)
}

/// A mask's other spelling. Masks share one slot (the Happy Mask Shop lends one at a time): the game takes
/// `Item_Mask_X` when adding one and may keep it as `Armor_Child_Mask_X`, so both spellings count.
#[must_use]
pub fn mask_alias(name: &str) -> Option<String> {
    name.strip_prefix("Armor_Child_Mask_").map(|x| format!("Item_Mask_{x}"))
}

/// Inventory names the source keeps by hash, each its label and the hash ([`crate::flags::hash`]) of the game's own
/// name ([`crate::pins`]): the pouch calls find these items by the hash, as the actor of the player's table.
pub const PINNED_ITEMS: [crate::pins::Pin; 33] = [
    ("Item_GreatTreeSeed", 0x312a_9456),
    ("Weapon_Sword_ForestFolk", 0x6780_5fdc),
    ("Weapon_Sword_BigStoneClan", 0xa135_a65c),
    ("Weapon_Shield_GreatTree", 0x63f5_aafb),
    ("Weapon_Shield_Highland", 0x9c54_0f59),
    ("Armor_Adult_StoneClan", 0x50b5_ca70),
    ("Armor_Adult_RiverClan", 0xd140_fe79),
    ("Item_GreatTreeStick", 0x24b4_0603),
    ("Item_GreatTreeNut", 0xf639_c56c),
    ("Item_GaleWind", 0x04f7_34f8),
    ("Item_AegisLove", 0xeafa_3741),
    ("Item_ClayFlute_Fairy", 0xd816_6666),
    ("Item_ClayFlute_Time", 0x51e8_1571),
    ("Item_Grapple", 0x0f30_765c),
    ("Item_LongGrapple", 0x276b_a478),
    ("Item_PlantBean", 0x666d_3b67),
    ("Item_MonarchLetter", 0xffd0_d8f1),
    ("Armor_Child_Mask_StoneClan", 0xbfb7_86d0),
    ("Armor_Child_Mask_RiverClan", 0x168b_40d4),
    ("Armor_Child_Mask_DesertClan", 0x01ba_2992),
    ("Item_Gauntlet_StoneClan", 0x7f0c_519b),
    ("Item_Melody_MonarchLullaby", 0x0f88_f970),
    ("Item_Melody_SteedSong", 0xaa18_cb49),
    ("Item_Melody_ForestFriendSong", 0x1e2d_f183),
    ("Item_Token_DesertClan", 0xaa7d_41d4),
    ("Item_Sword_ForestFolk", 0xd6c6_825a),
    ("Item_Sword_BigStoneClan", 0x3077_631a),
    ("Weapon_Range_Grapple", 0xf19f_90ab),
    ("Weapon_Range_LongGrapple", 0xa475_f662),
    ("Armor_Child_Gauntlet_StoneClan", 0x2374_5682),
    ("Item_Mask_StoneClan", 0x1b3d_69ba),
    ("Item_Mask_RiverClan", 0x9e1b_9dcc),
    ("Item_Mask_DesertClan", 0xc8b5_16ae),
];

/// The name the game knows an inventory item by: the name itself, or for a pinned one the player's actor of its hash.
#[must_use]
pub fn game_name(name: &str) -> std::borrow::Cow<'_, str> {
    crate::pins::real(name, &PINNED_ITEMS, crate::songs::actor_of_hash)
}

/// How many of one pouch content Hero holds (the item service's count), `None` when not known.
pub(crate) fn pouch_count(g: &mut GuestCtx<'_>, name: &str) -> Option<i32> {
    crate::items::pouch_count(g, &game_name(name))
}

/// One pouch content added (`delta > 0`) or removed through the item service: the event's status, `None` when the
/// pouch is not ready.
pub(crate) fn pouch_change(g: &mut GuestCtx<'_>, name: &str, delta: i32) -> Option<i32> {
    crate::items::pouch_change(g, &game_name(name), delta)
}

/// Ammunition and the bags that hold it, smallest first. The game keeps as many as the largest bag held holds and
/// clamps an add past it, so with no bag an add does nothing (the Debug tab's amounts stayed 0: #871, #2335). Seen in
/// the game: a Bomb Bag given comes with 20 bombs (the bigger ones 30, 40; Bombchus need one too), a Bullet Bag with 30
/// seeds, a Quiver with 30 arrows (40, 50); the smallest GreatTree Stick or Nut Bag comes empty (it holds 10 sticks, 20
/// nuts), the bigger ones filled (20 sticks, 30 nuts).
pub const AMMO_BAGS: &[(&str, [&str; 3])] = &[
    ("Item_GreatTreeStick", ["Item_StickBag_Small", "Item_StickBag_Medium", "Item_StickBag_Large"]),
    ("Item_GreatTreeNut", ["Item_NutBag_Small", "Item_NutBag_Medium", "Item_NutBag_Large"]),
    ("Item_Bomb", ["Item_BombBag_Small", "Item_BombBag_Medium", "Item_BombBag_Large"]),
    ("Item_Bombchu", ["Item_BombBag_Small", "Item_BombBag_Medium", "Item_BombBag_Large"]),
    ("Item_GreatTreeSeed", ["Item_BulletBag_Small", "Item_BulletBag_Medium", "Item_BulletBag_Large"]),
    ("Item_Arrow_Normal", ["Item_Quiver_Small", "Item_Quiver_Medium", "Item_Quiver_Large"]),
];

/// A removal of `-delta` cut to what Hero holds (`held`, `None` not known): the game refuses one of more, whole
/// (status 3: Bombchus -3 with 2 held stayed 2). An add is as it is.
#[must_use]
pub fn removal_cut(delta: i32, held: Option<i32>) -> i32 {
    match held {
        Some(h) if delta < 0 && h >= 0 && -delta > h => -h,
        _ => delta,
    }
}

/// The weapons that shoot ammunition, and it: the Fairy Bow and the Fairy Slingshot. Unlocked with none of its bags
/// held, every arrow or seed picked up after stayed 0 (#2416), so a weapon added gives its smallest bag first, as the
/// game's chest does.
pub const WEAPON_AMMO: &[(&str, &str)] =
    &[("Weapon_Range_Bow", "Item_Arrow_Normal"), ("Weapon_Range_SlingShot", "Item_GreatTreeSeed")];

/// The bags that hold `name`, smallest first ([`AMMO_BAGS`]): its own for ammunition, its ammunition's for a weapon
/// that shoots it ([`WEAPON_AMMO`]), `None` for anything else.
#[must_use]
pub fn bags_of(name: &str) -> Option<&'static [&'static str; 3]> {
    let ammo = WEAPON_AMMO.iter().find(|(weapon, _)| *weapon == name).map_or(name, |&(_, ammo)| ammo);
    AMMO_BAGS.iter().find(|(a, _)| *a == ammo).map(|(_, bags)| bags)
}

/// The bag an add of ammunition `name`, or of a weapon that shoots it, needs first: the smallest of its bags, when none
/// of them is held (`counts`, each bag's count in [`bags_of`]' order, `None` not known; with none known, none is
/// given). `None` for anything else.
#[must_use]
pub fn bag_needed(name: &str, counts: [Option<i32>; 3]) -> Option<&'static str> {
    let bags = bags_of(name)?;
    let known = counts.iter().any(Option::is_some);
    let held = counts.iter().any(|c| c.is_some_and(|n| n > 0));
    (known && !held).then_some(bags[0])
}

/// Adds or removes ammunition or any other pouch content (the C's pouch add): the event's status, `None` when
/// nothing was sent. An add of ammunition, or of the weapon that shoots it, with none of its bags held gives the
/// smallest bag first (the add alone would be clamped to nothing), then the add, which the game applies after it. A removal is cut to what Hero holds
/// ([`removal_cut`]).
pub(crate) fn pouch_add(g: &mut GuestCtx<'_>, name: &str, delta: i32) -> Option<i32> {
    let delta = if delta < 0 { removal_cut(delta, pouch_count(g, name)) } else { delta };
    if delta == 0 {
        return None;
    }
    if delta > 0
        && let Some(bags) = bags_of(name)
    {
        let counts = bags.map(|b| pouch_count(g, b));
        if let Some(bag) = bag_needed(name, counts) {
            let status = pouch_change(g, bag, 1).unwrap_or(-1);
            log::info(&format!("cheats: {name} needs a bag: gave {bag} first (event status {status})"));
        }
    }
    pouch_change(g, name, delta)
}

// ---- bottles ----

/// Bottles. The game keeps them in five slots, not as a pouch content: its count by name reads 0 for `Item_Bottle`,
/// `Weapon_Bottle` and every `Item_Bottle_*` with bottles held, and it refuses the removal of one (status 3), so the
/// Empty Bottle row showed 0 and Left did nothing (#803, #2335). Slot X (A to E) is the struct
/// `PlayerStatus.AssignableItem.BottleInfo.BottleX`: the Bool `.IsValid` (a bottle is there) and the Enum `.BottleItem`
/// (what is in it, by the hash of its name: Empty, RedPotion, GreenPotion, BluePotion, BlueFire, Fish, Letter, BigPoe,
/// Poe, Bug, Fairy, MaxMilk, HalfMilk; Empty while no bottle is there too). Seen in the game: `Item_Bottle` +1 (the add,
/// which stays the game's own) set BottleA's IsValid, then BottleB's, each with Empty, and added 1 to
/// [`BOTTLES_HELD`], which the HUD reads to show the bottle button (at 1 or more).
/// `PlayerStatus.AssignableItem.Child` and `.Adult` (Enum) name the item on the item button for each age, a bottle by
/// its slot ("BottleB").
pub const BOTTLE_ITEM: &str = "Item_Bottle";
/// The bottles' slots.
pub const BOTTLE_SLOTS: [&str; 5] = ["BottleA", "BottleB", "BottleC", "BottleD", "BottleE"];
/// An Int whose name is not known: the bottles held.
pub const BOTTLES_HELD: u32 = 0x8a5e_eacf;
/// The item buttons' Enums, each naming a bottle by its slot when one is on it.
const BOTTLE_BUTTONS: [&str; 2] = ["PlayerStatus.AssignableItem.Child", "PlayerStatus.AssignableItem.Adult"];

/// The five slots: a bottle there, what is in it (the hash of its name), and the slot it was in when read (`None`:
/// none, taken).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bottles {
    /// A bottle in each slot.
    pub valid: [bool; 5],
    /// What each holds.
    pub item: [u32; 5],
    /// The slot each came from.
    pub from: [Option<usize>; 5],
}

fn name_hash(name: &str) -> u32 {
    crate::flags::hash(name.as_bytes())
}

fn bottle_flag(slot: usize, member: &str) -> u32 {
    name_hash(&format!("PlayerStatus.AssignableItem.BottleInfo.{}.{member}", BOTTLE_SLOTS[slot]))
}

impl Bottles {
    /// The five slots as the game has them: `None` when no save is loaded (no such flags).
    #[must_use]
    pub fn read(mgr: GameData) -> Option<Self> {
        let mut b = Bottles { valid: [false; 5], item: [0; 5], from: [None; 5] };
        for i in 0..BOTTLE_SLOTS.len() {
            b.valid[i] = mgr.bool(bottle_flag(i, "IsValid"))?;
            b.item[i] = u32::try_from(mgr.number(FlagKind::Enum, bottle_flag(i, "BottleItem"))?).ok()?;
            b.from[i] = Some(i);
        }
        Some(b)
    }

    /// The empty bottles held.
    #[must_use]
    pub fn empty(&self) -> i32 {
        let empty = name_hash("Empty");
        (0..5).filter(|&i| self.valid[i] && self.item[i] == empty).count() as i32
    }

    /// Takes up to `n` empty bottles, one at a time: the last empty one goes, and the last bottle held moves into its
    /// slot, so the bottles held stay the first slots (the game gives the next bottle the first slot not held). How
    /// many were taken.
    pub fn take(&mut self, n: i32) -> i32 {
        let empty = name_hash("Empty");
        let mut taken = 0;
        while taken < n {
            let (mut last, mut hole) = (None, None);
            for i in 0..5 {
                if self.valid[i] {
                    last = Some(i);
                    if self.item[i] == empty {
                        hole = Some(i);
                    }
                }
            }
            let (Some(hole), Some(last)) = (hole, last) else { break };
            self.item[hole] = self.item[last];
            self.from[hole] = self.from[last];
            self.valid[last] = false;
            self.item[last] = empty;
            self.from[last] = None;
            taken += 1;
        }
        taken
    }
}

/// Left on the Empty Bottle row: `n` empty bottles taken ([`Bottles::take`]) and written with the game's setters, which
/// the next save keeps: each slot changed, an item button that named a bottle moved or taken (to its new slot, or Empty:
/// no item), and the bottles held, lowered by as many (not below 0). How many were taken, `None` when nothing was
/// written for want of a save or a setter.
pub(crate) fn bottles_remove(g: &mut GuestCtx<'_>, n: i32) -> Option<i32> {
    let missing = [
        (Location::flags_setBool, "the game's Bool setter"),
        (Location::flags_setEnum, "the game's Enum setter"),
        (Location::flags_addInt, "the game's Int adder"),
    ]
    .into_iter()
    .find(|(l, _)| l.func().is_none())
    .map(|(_, what)| what);
    let mgr = GameData::current();
    let (Some(mgr), None) = (mgr, missing) else {
        log::info(&format!("cheats: bottles: {} not found", missing.unwrap_or("the game data manager")));
        return None;
    };
    let was = Bottles::read(mgr)?;
    let mut now = was;
    let taken = now.take(n);
    let mut failed: Option<String> = None;
    let mut fail = |r: Result<(), crate::flags::FlagError>| {
        if let Err(e) = r {
            failed.get_or_insert(e.to_string());
        }
    };
    if taken > 0 {
        for i in 0..5 {
            if now.item[i] != was.item[i] {
                fail(mgr.set_enum_queued(g, bottle_flag(i, "BottleItem"), now.item[i]));
            }
            if now.valid[i] != was.valid[i] {
                fail(mgr.set_bool_queued(g, bottle_flag(i, "IsValid"), now.valid[i]));
            }
        }
        for button in BOTTLE_BUTTONS {
            let Some(on) = mgr.number(FlagKind::Enum, name_hash(button)) else { continue };
            let Some(i) = (0..5).find(|&i| on == i64::from(name_hash(BOTTLE_SLOTS[i]))) else { continue };
            // (where slot i's bottle is now)
            let to = (0..5).find(|&j| now.valid[j] && now.from[j] == Some(i));
            if to != Some(i) {
                fail(mgr.set_enum_queued(g, name_hash(button), name_hash(to.map_or("Empty", |j| BOTTLE_SLOTS[j]))));
            }
        }
    }
    let held = mgr.number(FlagKind::Int, BOTTLES_HELD).unwrap_or(0);
    if taken > 0 && held > 0 {
        fail(mgr.add_int_queued(g, BOTTLES_HELD, -(held.min(i64::from(taken)) as i32)));
    }
    let line: String =
        (0..5).map(|i| if now.valid[i] { char::from(b'A' + now.from[i].unwrap_or(0) as u8) } else { '.' }).collect();
    log::info(&format!(
        "cheats: bottles: took {taken} empty of {n} asked (slots now {line}, by the slot each came from; bottles held \
         before {held}){}",
        failed.as_ref().map(|f| format!(", stopped: {f}")).unwrap_or_default()
    ));
    failed.is_none().then_some(taken)
}

/// An Inventory page item's count (`game_item_count`): a song's learned flag (0 or 1), the empty bottles held (the
/// bottles' slots: [`Bottles`]), a mask under either spelling (the larger), any other its pouch count; `None` when not
/// known.
pub fn item_count(g: &mut GuestCtx<'_>, name: &str) -> Option<i32> {
    if let Some(song) = song_flag(name) {
        return GameData::current().and_then(|m| m.bool(song)).map(i32::from);
    }
    if name == BOTTLE_ITEM
        && let Some(b) = GameData::current().and_then(Bottles::read)
    {
        return Some(b.empty());
    }
    let n = pouch_count(g, name);
    match mask_alias(name) {
        Some(alias) => n.max(pouch_count(g, &alias)),
        None => n,
    }
}

// ---- the performance summary's place ----

/// Hero's pose is read at most this often while the summary tracks.
pub const PERF_POSE_EVERY_NS: i64 = 250_000_000;
/// A pose not set for this long is no pose: Hero isn't updating (the title, the file select, a reset, a load).
pub const PERF_POSE_STALE_NS: i64 = 1_000_000_000;

#[derive(Debug)]
struct Perf {
    /// The map line ("<map> (<age>)"), "" while no save is loaded.
    map: String,
    /// Hero's position and the camera's yaw and pitch, and when.
    pose: Option<([f32; 5], i64)>,
    /// Hero's position for the simulated turf around him, and when (#2772: [`turf_actor_position`]).
    turf: Option<([f32; 3], i64)>,
}

static PERF: Mutex<Perf> = Mutex::new(Perf { map: String::new(), pose: None, turf: None });
static PERF_ON: AtomicBool = AtomicBool::new(false);

/// The performance summary's place: the map line, and Hero's pose when it is fresh and for that map.
#[derive(Debug, Clone, PartialEq)]
pub struct PerfPlace {
    /// The map Hero is in and his age ("" while no save is loaded).
    pub map: String,
    /// Hero's x, y, z, and the gameplay camera's yaw and pitch in radians (yaw 0 toward +z, pi/2 toward +x;
    /// pitch positive looking up).
    pub pose: Option<[f32; 5]>,
}

/// The performance summary's place (`hos_perf_info`'s game part; the version and the movie's numbers are the host's).
#[must_use]
pub fn perf_place() -> PerfPlace {
    let now = host_sys::time::now_ns();
    let p = lock(&PERF);
    let pose = p.pose.filter(|&(_, when)| !p.map.is_empty() && now - when < PERF_POSE_STALE_NS).map(|(pose, _)| pose);
    PerfPlace { map: p.map.clone(), pose }
}

/// Whether the opt-in performance sample tracks Hero's pose (`hos_perf_tracking`); off clears it.
pub fn perf_tracking(on: bool) {
    PERF_ON.store(on, Ordering::Relaxed);
    if !on {
        lock(&PERF).pose = None;
    }
}

// ---- the input movie's run-time playback ----

/// What a run-time playback does before it starts (the input movie's `movie_prep_step`, at Hero's update): it takes
/// Hero to the recording's age and map first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prep {
    /// A load or an event: wait for its end.
    Wait,
    /// Hero is there (his map, when known): the start is after his next update.
    There(Option<String>),
    /// Hero is the other age: the age switch first.
    SwitchAge {
        /// Hero is the child now.
        child_now: bool,
    },
    /// Hero is on another map: the teleport there first.
    Teleport {
        /// The map he is on.
        from: String,
    },
}

/// The next step of a run-time playback's preparation, from where Hero is: `want_child` the recording's age (`None`
/// either), `start_map` its first map.
#[must_use]
pub fn prep_step(want_child: Option<bool>, start_map: &str) -> Prep {
    let Some(s) = situation() else { return Prep::Wait };
    if s.event || s.loading {
        return Prep::Wait;
    }
    let map = current_map();
    if want_child.is_some_and(|w| w != s.child) {
        return Prep::SwitchAge { child_now: s.child };
    }
    match map {
        Some(m) if m != start_map => Prep::Teleport { from: m },
        m => Prep::There(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn pinned_names_are_labels_found_by_hash() {
        for (name, _) in PINNED_ITEMS {
            let alias = name.strip_prefix("Item_Mask_").map(|x| format!("Armor_Child_Mask_{x}"));
            let listed = |n: &str| INVENTORY_ITEMS.contains(&n) || INVENTORY_PROBES.contains(&n);
            assert!(listed(name) || alias.is_some_and(|a| listed(&a)), "{name}");
        }
        // (a label is never the game's name: the hash names another)
        for (label, h) in PINNED_ITEMS.iter().chain(&PINNED_PLACES) {
            assert_ne!(crate::flags::hash(label.as_bytes()), *h, "{label}");
        }
        let mut seen = std::collections::BTreeSet::new();
        assert!(PINNED_PLACES.iter().all(|(l, _)| seen.insert(*l)), "a label once");
        // (no RomFS here: a pinned name stays its label, one not pinned is itself)
        assert_eq!(game_name("Item_Bomb"), "Item_Bomb");
        assert_eq!(place("Market_Child", &[]), "Market_Child");
        let (label, _) = PINNED_PLACES[0];
        assert_eq!(place(label, &[]), label);
        assert!(!same_place(label, label));
        assert!(same_place("Market_Child", "Market_Child"));
    }

    #[test]
    fn the_first_nights_lock_is_cleared_away_from_the_temple_and_the_ruined_market() {
        use FirstNight::{Clear, Leave, NoSetter};
        let adult = Some(false);
        let rule = |map, child, set| first_night_rule(map, child, set, false, true);
        // (the field: where players were stuck, the lock kept by every way in but the Market's gate)
        assert_eq!(rule("OverworldField_Adult", adult, Some(true)), Clear, "the field as adult");
        assert_eq!(rule("OverworldField_Child", adult, Some(true)), Clear, "the field (the child's map name)");
        assert_eq!(rule("HillVillage_Adult", adult, Some(true)), Clear, "another map");
        assert_eq!(rule("OverworldField_Adult", None, Some(true)), Clear, "the field, the age not read");
        // (the game's own lock: the Sanctuary is inside the Market's maps, and the Chamber of Sages)
        assert_eq!(rule("Market_Adult", adult, Some(true)), Leave, "the ruined Market as adult");
        assert_eq!(rule("Market_Child", adult, Some(true)), Leave, "the Market's other map as adult");
        assert_eq!(rule("SageRoom", adult, Some(true)), Leave, "the Chamber of Sages as adult");
        assert_eq!(rule("Market_Adult", None, Some(true)), Leave, "the Market, the age not read");
        assert_eq!(rule("Market_Child", Some(true), Some(true)), Clear, "the Market as a child");
        // (nothing to clear, or nowhere)
        assert_eq!(rule("OverworldField_Adult", adult, Some(false)), Leave, "the flag already clear");
        assert_eq!(rule("OverworldField_Adult", adult, None), Leave, "the flag not read");
        assert_eq!(rule("", adult, Some(true)), Leave, "no map");
        // (an event plays: the field's arrival event clears it itself)
        assert_eq!(first_night_rule("OverworldField_Adult", adult, Some(true), true, true), Leave, "an event");
        // (another game build: no setter, so nothing is written)
        assert_eq!(first_night_rule("OverworldField_Adult", adult, Some(true), false, false), NoSetter, "no setter");
        assert_eq!(first_night_rule("Market_Adult", adult, Some(true), false, false), Leave, "no setter, the Market");
        // (the flag's real name: #2298 called it HrlField_isFirstNightTime_Adult, another Bool the clock never reads)
        assert_eq!(crate::flags::hash(b"HrlField_HasEnteredFirstTime_Adult"), FIRST_NIGHT_FLAG);
        assert_ne!(crate::flags::hash(b"HrlField_isFirstNightTime_Adult"), FIRST_NIGHT_FLAG);
    }

    #[test]
    fn the_destinations_are_the_menus() {
        assert_eq!(DESTINATIONS.len(), 32);
        assert_eq!(DESTINATIONS[MARKET].name, "Market");
        // (no RomFS here: a pinned map stays its label)
        assert_eq!(destination_maps(16), Some((None, Some("DesertClanFortress_Adult"))), "the fortress has no child map");
        assert_eq!(destination_maps(4), Some((Some("OverworldCastle"), Some("ShadowKingCastle"))));
        assert_eq!(destination_maps(3), Some((Some("Market_Child"), Some("Market_Adult"))));
        assert_eq!(destination_maps(31), Some((Some("ForestFolkForest_Child"), Some("ForestFolkForest_Adult"))));
        assert_eq!(destination_maps(32), None);
        for d in DESTINATIONS {
            for a in [d.child, d.adult].into_iter().flatten() {
                // (each string fits its 128 bytes of the request's block, its NUL included)
                assert!(a.map.len() < 128 && a.start.len() < 128 && a.boot.len() < 128, "{}", d.name);
            }
        }
    }

    #[test]
    fn the_age_switch_reloads_the_map_or_the_market() {
        // (pinned maps are matched by their hash)
        assert_eq!(age_switch_target("Market_Child", true), MARKET);
        assert_eq!(age_switch_target("ForestTemple", true), 22);
        assert_eq!(age_switch_target("Graveyard_Adult", false), 8);
        assert_eq!(age_switch_target("", true), MARKET);
        assert_eq!(age_switch_target("SomewhereElse", false), MARKET);
        assert_eq!(age_switch_target("ForestFolkForest_Child", true), MARKET, "a label is not the game's map");
    }

    #[test]
    fn a_recording_starts_at_its_maps_destination() {
        assert_eq!(destination_of_map("Market_Child", Some(true)), Some((3, Some(true))));
        assert_eq!(destination_of_map("Market_Child", Some(false)), None, "the adult's market is another map");
        assert_eq!(destination_of_map("ForestTemple", None), Some((22, None)), "both ages' map: no age");
        assert_eq!(destination_of_map("", None), None);
    }

    #[test]
    fn only_a_dropped_request_is_sent_again() {
        let m = Some("Market_Child");
        assert!(dropped("", "ForestFolkForest_Child", m, false, false, 0, false));
        assert!(!dropped("", "Market_Child", m, false, false, 0, false), "arrived");
        assert!(!dropped("Market_Child", "ForestFolkForest_Child", m, false, false, 0, false), "reserved: under way");
        assert!(!dropped("", "ForestFolkForest_Child", m, true, false, 0, false), "an event plays");
        assert!(!dropped("", "ForestFolkForest_Child", m, false, true, 0, false), "loading");
        assert!(!dropped("", "ForestFolkForest_Child", m, false, false, 0x80, false), "taken, only slow");
        assert!(!dropped("", "ForestFolkForest_Child", m, false, false, 0, true), "not a third time");
        assert!(!dropped("", "ForestFolkForest_Child", None, false, false, 0, false), "nothing sent");
        assert!(!dropped("", "ForestFolkForest_Child", Some(""), false, false, 0, false));
    }

    #[test]
    fn the_pieces_of_heart_add_up() {
        assert_eq!(heart_pieces_total(Some(12), Some(0), Some(0)), Some(0));
        assert_eq!(heart_pieces_total(Some(20), Some(1), Some(3)), Some(4 + 3));
        assert_eq!(heart_pieces_total(Some(13), Some(0), Some(0)), None, "not whole hearts");
        assert_eq!(heart_pieces_total(Some(12), Some(1), Some(0)), None, "fewer than none");
        assert_eq!(heart_pieces_total(Some(80), Some(9), Some(0)), None, "nine containers");
        assert_eq!(heart_pieces_total(Some(80), None, Some(0)), None);
    }

    #[test]
    fn a_mods_count_of_the_containers_is_taken_in_range() {
        // (the one test that sets it: the count is shared by every test thread)
        set_heart_containers_taken(Some(5));
        assert_eq!(heart_containers_taken(), Some(5));
        set_heart_containers_taken(Some(9));
        assert_eq!(heart_containers_taken(), None, "nine containers: not taken");
        set_heart_containers_taken(Some(8));
        set_heart_containers_taken(None);
        assert_eq!(heart_containers_taken(), None, "no mod gives it");
    }

    #[test]
    fn the_queue_keeps_one_ask_and_its_outcome() {
        let mut q = BridgeQueue::new();
        let first = q.ask(Ask::Teleport(2));
        let second = q.ask(Ask::Age { adult: true });
        assert_eq!(q.state(first), TicketState::Gone, "replaced by a later ask");
        assert_eq!(q.state(second), TicketState::Waiting);
        assert_eq!(q.take(), Some((second, Ask::Age { adult: true })));
        assert_eq!(q.take(), None);
        assert_eq!(q.state(second), TicketState::Waiting, "being taken");
        let third = q.ask(Ask::Teleport(5));
        q.finish(second, Outcome::AlreadyThatAge);
        assert_eq!(q.state(second), TicketState::Done(Outcome::AlreadyThatAge));
        q.cancel(third);
        assert_eq!(q.state(third), TicketState::Gone);
        assert_eq!(q.take(), None, "a cancelled ask is not taken");
        assert_eq!(q.state(Ticket(0)), TicketState::Gone);
    }

    #[test]
    fn ammunition_gets_its_smallest_bag_first_and_a_removal_is_cut_to_what_is_held() {
        assert_eq!(bag_needed("Item_Bomb", [Some(0), Some(0), Some(0)]), Some("Item_BombBag_Small"));
        assert_eq!(bag_needed("Item_Bombchu", [Some(0), Some(1), Some(0)]), None, "a bag is held");
        assert_eq!(bag_needed("Item_GreatTreeStick", [Some(0), None, None]), Some("Item_StickBag_Small"));
        assert_eq!(bag_needed("Item_Arrow_Normal", [None, None, None]), None, "nothing known: no bag given");
        assert_eq!(bag_needed("Item_Grapple", [Some(0), Some(0), Some(0)]), None, "no ammunition");
        // (#2416: the Fairy Bow and the Fairy Slingshot unlocked with no bag: every arrow or seed picked up after stayed 0)
        assert_eq!(bag_needed("Weapon_Range_Bow", [Some(0), Some(0), Some(0)]), Some("Item_Quiver_Small"), "the Bow");
        assert_eq!(bag_needed("Weapon_Range_SlingShot", [Some(0), None, None]), Some("Item_BulletBag_Small"));
        assert_eq!(bag_needed("Weapon_Range_Bow", [Some(0), Some(1), Some(0)]), None, "a Quiver is held");
        assert_eq!(removal_cut(-3, Some(2)), -2);
        assert_eq!(removal_cut(-3, Some(5)), -3);
        assert_eq!(removal_cut(-3, None), -3);
        assert_eq!(removal_cut(4, Some(0)), 4);
        for (_, bags) in AMMO_BAGS {
            for bag in bags {
                assert!(INVENTORY_ITEMS.contains(bag), "{bag} is on the inventory page");
            }
        }
        for (weapon, ammo) in WEAPON_AMMO {
            assert!(INVENTORY_ITEMS.contains(weapon) && bags_of(ammo).is_some(), "{weapon} shoots {ammo}");
        }
    }

    #[test]
    fn an_empty_bottle_taken_moves_the_last_bottle_into_its_slot() {
        let empty = name_hash("Empty");
        let fish = name_hash("Fish");
        let mut b = Bottles {
            valid: [true, true, true, false, false],
            item: [empty, fish, empty, empty, empty],
            from: [Some(0), Some(1), Some(2), Some(3), Some(4)],
        };
        assert_eq!(b.empty(), 2);
        assert_eq!(b.take(1), 1);
        assert_eq!(b.valid, [true, true, false, false, false], "the last empty one went");
        assert_eq!(b.take(5), 1);
        assert_eq!(b.valid, [true, false, false, false, false]);
        assert_eq!((b.item[0], b.from[0]), (fish, Some(1)), "the fish moved into the first slot");
        assert_eq!(b.take(1), 0, "a bottle with something in it stays");
    }

    #[test]
    fn songs_and_masks_are_counted_their_way() {
        assert_eq!(song_flag("Item_Melody_SunSong"), Some(0x165d_d1ad));
        assert_eq!(song_flag("Item_Bomb"), None);
        assert_eq!(mask_alias("Armor_Child_Mask_Keaton").as_deref(), Some("Item_Mask_Keaton"));
        assert_eq!(mask_alias("Item_Bomb"), None);
        assert!(INVENTORY_ITEMS.contains(&"Item_GreatTreeSeed"));
        for (song, _) in layout::SONG_FLAGS {
            assert!(INVENTORY_ITEMS.contains(&song), "{song}");
        }
    }

    #[test]
    fn an_event_argument_is_added_at_the_count() {
        fake::reset();
        const ARG: u64 = 0x8000_0000;
        let entries = ARG + 0x100;
        let name_buf = ARG + 0x400;
        fake::map(ARG, 0x1000);
        fake::write_u32(ARG + layout::ARG_CAPACITY.offset(), 2);
        fake::write_u64(ARG + layout::ARG_ENTRIES.offset(), entries);
        fake::write_u32(ARG + layout::ARG_COUNT.offset(), 1);
        let second = entries + layout::ARG_ENTRY_SIZE;
        fake::write_u64(second + layout::ENTRY_NAME.offset(), name_buf);
        fake::write_u32(second + layout::ENTRY_NAME_CAP.offset(), 9);
        assert!(event_arg(ARG, "NextBanc", EventArg::Text(0x1234)));
        assert_eq!(fake::read(name_buf, 9), b"NextBanc\0");
        assert_eq!(fake::read(second + layout::ENTRY_VALUE.offset(), 8), 0x1234u64.to_le_bytes());
        assert_eq!(fake::read(second + layout::ENTRY_TYPE.offset(), 4), layout::ARG_STRING.to_le_bytes());
        assert_eq!(fake::read(ARG + layout::ARG_COUNT.offset(), 4), 2u32.to_le_bytes());
        assert!(!event_arg(ARG, "IsCheckAir", EventArg::Bool(false)), "full");
    }

    #[test]
    fn a_name_that_does_not_fit_is_refused() {
        fake::reset();
        const ARG: u64 = 0x8000_0000;
        fake::map(ARG, 0x1000);
        fake::write_u32(ARG + layout::ARG_CAPACITY.offset(), 4);
        fake::write_u64(ARG + layout::ARG_ENTRIES.offset(), ARG + 0x100);
        fake::write_u64(ARG + 0x100 + layout::ENTRY_NAME.offset(), ARG + 0x400);
        fake::write_u32(ARG + 0x100 + layout::ENTRY_NAME_CAP.offset(), 8);
        assert!(!event_arg(ARG, "NextBanc", EventArg::Text(1)), "9 bytes with its NUL");
        assert_eq!(fake::read(ARG + layout::ARG_COUNT.offset(), 4), [0; 4]);
    }

    #[test]
    fn a_teleport_without_the_event_manager_is_refused() {
        fake::reset();
        crate::locations::fake::reset();
        let mut t = Traveller::new();
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        assert_eq!(t.teleport(&mut g, 0, 99), Err(Refusal::NoSuchDestination));
        assert_eq!(t.teleport(&mut g, 0, 0), Err(Refusal::NoEventManager));
        assert!(fake::log_lines().iter().any(|(_, l)| l == "cheats: teleport unavailable (event manager 0x0)"));
        assert_eq!(Refusal::NoEventManager.to_string(), "the game's event manager is not there yet");
    }
}
