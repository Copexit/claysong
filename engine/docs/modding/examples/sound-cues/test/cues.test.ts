// Sound Cues' tests, against the fake game: nothing is heard there; game.audio.plays is every voice the mod started,
// game.audio.voices those playing now (a placed one with the gain and the side the camera gives it), game.audio.sounds
// the mod's files and whether they decoded. The fake camera looks from (0, 1.6, 3) toward (0, 1, 0) unless a test sets it.

import type { Vec3 } from "claysong";
import type { FakeGame, Tests } from "claysong/testing";

const fell = async (game: FakeGame, key: string, type: string, position: Vec3) => {
  game.setActor(key, { type, life: 8, maxLife: 8, position });
  await game.frames(1);
  game.setActor(key, { life: 0 });
  await game.frames(1);
};

export default {
  "both files decode, from the mod's folder": async (game, assert) => {
    await game.frames(1);
    assert.deepEqual(game.audio.sounds.map((s) => [s.path, s.state]),
      [["sounds/chime.ogg", "ready"], ["sounds/ping.wav", "ready"]]);
    const [chime, ping] = game.audio.sounds;
    const chimeS = chime.duration ?? 0, pingS = ping.duration ?? 0;   // (null until decoded)
    assert.ok(chimeS > 0.45 && chimeS < 0.55, `the chime is half a second (${chime.duration})`);
    assert.ok(pingS > 0.1 && pingS < 0.14, `the ping is 0.12 s (${ping.duration})`);
  },

  "an enemy that dies chimes where it fell, following it": async (game, assert) => {
    game.enterMap("test-field");
    await fell(game, "octo", "Enemy_Octorok", { x: 6, y: 1, z: 0 });
    assert.equal(game.audio.plays.length, 1);
    const [p] = game.audio.plays;
    assert.equal(p.sound, "sounds/chime.ogg");
    assert.equal(p.actor, "octo");
    assert.ok(p.pitch >= 0.9 && p.pitch <= 1.1);
    const [v] = game.audio.voices;
    assert.ok(v.side > 0.5, `to the right of the view (side ${v.side})`);
    assert.ok(v.gain > 0.3 && v.gain < 1, `quieter than at the camera (gain ${v.gain})`);
    game.setActor("octo", { position: { x: -6, y: 1, z: 0 } });
    await game.frames(1);
    assert.ok(game.audio.voices[0].side < -0.5, "it follows the actor to the left");
    await game.frames(40);
    assert.deepEqual(game.audio.voices, [], "the chime ends by itself");
  },

  "a character that is not an enemy is not chimed for": async (game, assert) => {
    game.enterMap("test-field");
    await fell(game, "mido", "Npc_Mido", { x: 0, y: 0, z: -2 });
    assert.deepEqual(game.audio.plays, []);
  },

  "the ping key plays the ping, not placed": async (game, assert) => {
    game.input.holdKey("F7");
    await game.frames(1);
    game.input.releaseKey("F7");
    await game.frames(1);
    assert.deepEqual(game.audio.plays.map((p) => [p.sound, p.volume, p.at, p.actor]), [["sounds/ping.wav", 0.8, null, null]]);
    assert.deepEqual(game.logs, [], "nothing failed");
  },

  "the mod's Sound volume is the player's, squared into its voices' gain": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.audio.soundGain, 1, "100% until set");
    game.audio.setSoundVolume(50);
    assert.equal(game.audio.soundGain, 0.25);
    game.audio.setSoundVolume(0);
    assert.equal(game.audio.soundGain, 0);
  },

} satisfies Tests;
