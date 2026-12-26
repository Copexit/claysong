// Controller speaker's tests, on the fake game (Longshot.exe mod test game/mods/controller-speaker): its rows and their
// lines in longshot_options.ini, the route each kind of the game's sounds takes (the names as host/audio_source.h's
// classes had them, its tests' cases; made-up names where the game's are its own words), and a row's change moving
// its sounds.

import type { Tests } from "claysong/testing";

/** [archive, asset, the row that has it, or null for a sound left with the rest] */
const CASES: ReadonlyArray<readonly [string, string, string | null]> = [
  ["NV_USen_Custom_Nyxi", "NV_USen_Custom_Nyxi_Attention01", "pad_speaker_guidewisp_voice"],
  ["NV_JPja_Custom_Nyxi", "NV_JPja_Custom_Nyxi_LockOnEnemy02", "pad_speaker_guidewisp_voice"],
  ["NV_USen_Custom_Queen", "NV_USen_Custom_Queen_Laugh00", null],
  ["Npc_Nyxi", "SE_Nyxi_LockOn", "pad_speaker_target"],
  ["Npc_Nyxi", "SE_Nyxi_LockOff00", "pad_speaker_target"],
  ["Npc_Nyxi", "SE_Nyxi_LockOnEnemy", "pad_speaker_target"],
  ["Npc_Nyxi", "SE_Nyxi_FlyApproach", "pad_speaker_guidewisp_sound"],
  ["Npc_Nyxi", "SE_Nyxi_Emote03", "pad_speaker_guidewisp_sound"],
  ["Npc_Nyxi", "SE_Dm_TimeTemple_0065_Nyxi_MV_01", null],
  ["Dm_Npc_Nyxi", "ASE_FDm_Forest_0060_Nyxi_MV_01", null],
  ["Orchida", "Orchida_HighF", "pad_speaker_clayflute"],
  ["Orchida", "PlayNote", "pad_speaker_clayflute"],
  ["Obj_Orchida_Time_A_01", "x", null],
  ["Armor_Child_AgonyStone", "SE_AgonyStone_Near00", "pad_speaker_agony"],
  ["Fairy", "SE_Obj_Fairy_Flying02", "pad_speaker_fairy"],
  ["RevivalFairy", "SE_Fairy_Fly00", "pad_speaker_fairy"],
  ["Npc_Fairy_Fern", "x", null],
  ["Obj_Rupee_Green", "SE_Obj_Rupee_Land00", "pad_speaker_pickup"],
  ["Obj_Heart_Piece", "SE_Heart_Piece_Land_01", "pad_speaker_pickup"],
  ["DropItem", "SE_Obj_DropStart00", "pad_speaker_pickup"],
  ["Item_Bomb", "SE_Item_Bomb_Explosion_Water01", "pad_speaker_item"],
  ["Weapon_Range_SlingShot", "SE_Weapon_Range_SlingShot_Release_00", "pad_speaker_item"],
  ["Weapon_Sword_Master", "x", null],
  ["UI_Static.Product.111", "SE_UI_PickUp_Rupee00", "pad_speaker_pickup"],
  ["UI_Static.Product.111", "SE_Sys_KeySmallGet_00", "pad_speaker_pickup"],
  ["UI_Static.Product.111", "8wRASE_Sys_PeaceOfHeart_5", "pad_speaker_pickup"],
  ["UI_Static.Product.111", "SE_Sys_Cursor00", "pad_speaker_ui"],
  ["UI_Static.Product.111", "SE_UI_EquipmentMenu_Decide_Armor", "pad_speaker_ui"],
  ["UI_Static.Product.111", "NV_FrogTenor_Sad01", null],
  ["Player", "SE_Player_Child_LeafTrack02", null],
  ["Player", "SE_Sys_HeartAlert", "pad_speaker_low_health"],
  ["Player_Adult", "SE_Sys_HeartAlert", null],
  ["Obj_Token_Gold", "SE_Obj_Token_Gold_Get00", "pad_speaker_pickup"],
  ["Obj_MagicJar_Small", "SE_Obj_MagicJar_Land00", "pad_speaker_pickup"],
  ["Weapon_FishingRod", "SE_Weapon_FishingRod_ReelLoop_00", "pad_speaker_fishing"],
  ["Weapon_SinkingLure", "x", "pad_speaker_fishing"],
  ["Animal_Fish_Bass", "SE_Animal_Fish_Bass_Bite_Underwater_S_00", "pad_speaker_fishing"],
  ["Animal_Fish_Bass", "SE_Animal_Fish_Bass_Hooking_00", "pad_speaker_fishing"],
  ["Animal_Fish_Bass", "SE_Animal_Fish_Bass_WaterIn_00", null],
  ["Weapon_Bottle_Bug", "x", "pad_speaker_bottle"],
  ["Obj_Bottle_Letter", "x", null],
];

/** Each row's default, as the menu's page had it: 1 Controller only, 2 Controller + TV. */
const DEFAULTS: Readonly<Record<string, number>> = {
  pad_speaker_guidewisp_voice: 1, pad_speaker_guidewisp_sound: 2, pad_speaker_target: 1, pad_speaker_clayflute: 2,
  pad_speaker_pickup: 1, pad_speaker_item: 2, pad_speaker_fairy: 2, pad_speaker_ui: 1, pad_speaker_agony: 1,
  pad_speaker_low_health: 1, pad_speaker_fishing: 1, pad_speaker_bottle: 1,
};

const MODES = ["tv", "pad", "both"] as const;

export default {
  "the rows are the menu's, with their keys and defaults, kept in the options file": async (game, assert) => {
    await game.frames(1);
    assert.deepEqual(game.faults, [], "no fault");
    for (const [key, value] of Object.entries(DEFAULTS)) {
      const row = game.menuRow(key);
      assert.ok(row, `${key}: its row`);
      assert.equal(row!.tab, "controller_speaker", `${key}: on the Controller speaker page`);
      assert.equal(game.setting(key), value, `${key}: its default`);
    }
    game.setSetting("pad_speaker_clayflute", 0);
    await game.frames(1);
    assert.equal(game.optionsLine("pad_speaker_clayflute"), "0", "kept as pad_speaker_clayflute= in longshot_options.ini");
  },

  "each kind of sound takes its row's route": async (game, assert) => {
    await game.frames(1);
    for (const [archive, asset, row] of CASES) {
      const r = game.audio.padRouteOf(archive, asset);
      if (row === null) {
        assert.equal(r, null, `${archive} ${asset}: with the rest of the game's sound`);
        continue;
      }
      assert.ok(r, `${archive} ${asset}: routed`);
      assert.equal(r!.mode, MODES[DEFAULTS[row]!], `${archive} ${asset}: ${row}'s mode`);
    }
    assert.equal(game.audio.padRouteOf("Orchida", "PlayNote")!.rumble, 50, "the clayflute's notes: the rumble halved");
    assert.equal(game.audio.padRouteOf("Npc_Nyxi", "SE_Nyxi_LockOn")!.rumble, 100);
  },

  "a row's change moves its sounds, and only its": async (game, assert) => {
    await game.frames(1);
    game.setSetting("pad_speaker_pickup", 0);
    await game.frames(1);
    assert.equal(game.audio.padRouteOf("Obj_Rupee_Green", "x")!.mode, "tv");
    assert.equal(game.audio.padRouteOf("UI_Static.Product.111", "SE_UI_PickUp_Rupee00")!.mode, "tv", "both its routes");
    assert.equal(game.audio.padRouteOf("UI_Static.Product.111", "SE_Sys_Cursor00")!.mode, "pad", "the menu's stay");
    game.setSetting("pad_speaker_pickup", 2);
    await game.frames(1);
    assert.equal(game.audio.padRouteOf("DropItem", "x")!.mode, "both");
    assert.deepEqual(game.faults, [], "no fault");
  },
} satisfies Tests;
