# Audio: a mod's own sounds

`claysong/audio` lets a mod play sound files of its own folder: a chime when something happens, a ping on a key, a sound
placed in the world and heard from the camera. [The reference](reference.md#claysongaudio) has every member;
[`sound-cues`](examples/sound-cues) is a worked example. How it works inside the game is
[docs/dev/reference/mods-audio.md](../dev/reference/mods-audio.md).

| Permission | Allows |
|---|---|
| `audio` | `audio.load()`, a sound's `play()`, `playAt()`, `playOn()`, and every method of a `Sound` and a `Voice` |
| `audio.game` | `audio.setGroupVolume()` and `audio.duck()`: how loud the game's own music, sounds and voices are ([below](#the-games-own-sounds)) |

The player is told "Can play its own sounds", and for `audio.game` "Can change how loud the game's own music, sounds
and voices are" (low). A mod hears nothing: the game's own audio and the microphone never reach a
script, and a mod cannot read back what it played. A romfs mod that replaces one of the game's sounds names it by its
file: your game's sounds and music, and the files that hold them, are its `sounds` and `songs` lists
([`Longshot.exe mod data`](tools.md#data)).

## Loading and playing

```js
import audio from "claysong/audio";

const chime = audio.load("sounds/chime.ogg");   // a Sound, at once: decoded off the game's thread
const voice = chime.play({ volume: 0.8 });       // a Voice: this playing of it
```

- **Files.** `.wav` (PCM of 8, 16, 24 or 32 bits, or 32-bit float, `WAVE_FORMAT_EXTENSIBLE` of those) or `.ogg` (Ogg
  Vorbis), mono or stereo (more channels are mixed down to two), from 8,000 to 192,000 Hz. Not MP3, not Opus, not ADPCM.
  The path is relative to the mod's folder, with `/` between folders; it may not leave the folder (`..`) or go through a
  hero. A packaged mod's files are read from its unpacked folder, as its modules are.
- **Loading is not instant.** The file is read and decoded on Claysong's audio thread, so a sound is `loading` at first.
  You need not wait: a voice played while its sound loads starts when the sound is ready (for a short sound, within a
  frame or two). Load your sounds at the start, at the top of your entry module, and play them later.
- **A file that cannot be played is not an error at `load()`.** A missing file, a file that is not WAV or Ogg Vorbis, or
  one over a limit gives a sound whose `state()` is `failed`, with `failure()` saying why; the game's log says so too.
  `load()` itself throws only for a path that is not a path of the mod's folder (`ArgumentError`) and for the limits
  below (`LimitError`).
- `sound.state()` is `loading`, `ready` or `failed`; `sound.duration()` its length in seconds once ready (null before).

## Streaming long music

A sound is decoded whole into memory at its load, so a long one costs its whole length: 3 minutes of stereo is about
the mod's 32 MB. Load music **streamed** instead:

```js
const theme = audio.load("music/theme.ogg", { stream: true });
theme.play({ loop: true, volume: 0.6 });
```

A streamed sound keeps its file as it is (its bytes count against the mod's memory) and each voice of it is decoded
while it plays, a block at a time, on Claysong's audio thread, into a ring of 1.5 s of sound of its own: a 10-minute
track costs its file and 1.5 s a voice, not its length. Otherwise it is a sound like another: `play()`, `playAt()`,
`playOn()`, the options and a voice's setters work the same, a loop goes back to the start, and `duration()` is what the
file's last page says (null when it says nothing).

- **Ogg Vorbis only** (`.ogg`): `{ stream: true }` with another path is an `ArgumentError`. A file of at most 32 MB.
- **At most 8 voices of streamed sounds** a mod at once (`play()` throws `LimitError` past it). Each needs its own
  decoder, so play one voice of a track rather than starting it again and again.
- A voice of a streamed sound starts once its first block is decoded, a frame or two after `play()`.

## Options

`play()`, `playAt()` and `playOn()` take a `PlayOptions` record, every field optional:

| Field | Range | Left out | What |
|---|---|---|---|
| `volume` | 0 to 2 | 1 | The file's level times this |
| `pan` | -1 (left) to 1 (right) | 0 | Where it is heard, left to right; for a placed sound, added to the side its place gives |
| `pitch` | 0.25 to 4 | 1 | The speed it plays at, and its pitch with it: 2 is an octave up and half as long |
| `loop` | | false | Plays again from the start each time it ends, until it is stopped |
| `near` | 0.1 to 1,000 m | 2 | A placed sound is heard at its full volume up to this far from the camera |
| `far` | more than `near`, up to 10,000 m | 50 | A placed sound is silent from this far from the camera on |
| `effects` | `{ lowpass?, reverb? }` | none | A low pass and a reverb ([Effects](#effects)) |

After the voice's volume come the mod's **Sound volume** (a row the game adds to the mod's page in the Mods tab for every
mod that asks for `audio`, 0 to 100%, kept on the PC) and the player's **Volume** (the Audio tab's), and Mute in
background. A mod cannot change either. Mods' sounds go through a limiter of their own, after the game's sound: many loud
voices at once are held under full scale rather than distorting the game's sound.

## A voice

```js
voice.playing();         // true until it ends (by itself, stopped, its sound released, the mod stopped)
voice.setVolume(0.5);    // ramped over a few milliseconds, so it does not click; false once it has ended
voice.setPan(-0.3);
voice.setPitch(1.5);
voice.stop();            // a short fade, then it ends; stopping one that has ended does nothing
```

A voice is not released: it **ends**. Once it has, `playing()` is false and the setters return `false` and change
nothing; nothing throws, so a voice you kept from a sound that finished long ago is safe to ask. (A voice of a sound that
is still loading waits for it and counts as playing meanwhile; one of a `failed` sound has ended at once.)

## Effects

```js
const muffled = door.play({ effects: { lowpass: 600 } });                     // as through a wall
const cave = drip.play({ effects: { reverb: { room: 0.8, wet: 0.4 } } });     // in a big room
muffled.setEffects({ lowpass: 4000 });   // the door opens: brighter (a low pass that moves does not click)
cave.setEffects({});                     // every effect off
```

Two effects, on the mods' own bus only: **the game's own sounds are never filtered**. They are the game's mixer's own
filters (the ones Claysong plays the game's sounds through), run on your voices.

- `lowpass`: a cutoff from 20 to 20,000 Hz. The voice above it is quieter: -3 dB at the cutoff, -12 dB an octave above.
- `reverb`: `{ room, wet }`, each 0 to 1. `wet` (0.3 when left out) is how much of the voice goes into the reverb; the
  voice itself stays as it is beside it. `room` (0.5) is how big the room sounds: 0 a small room whose tail is gone in
  half a second, 1 a hall ringing on for 5 s. **A mod has one reverb**, shared by every voice of it that sends to it:
  its room is the last a voice gave. Its tail rings on after the voice ends. At most 8 mods have a reverb at once: a
  ninth's `play()` with a reverb throws `LimitError` (one without plays).

`voice.setEffects(effects)` replaces a voice's effects from the next audio frame: an effect left out is off. It returns
`false` once the voice has ended, as the other setters do.

## Placing a sound in the world

```js
import { died } from "claysong/actors";

died.on((e) => chime.playOn(e.actor, { near: 3, far: 60 }));   // follows the actor while it plays
explosion.playAt({ x: 10, y: 0, z: -4 });                      // a point, in metres
voice.moveTo(player.state().position);                         // a voice placed (or moved) from now on
```

A placed sound is heard from the camera the game draws with, each frame: panned to the side of the view it is on, at
full volume up to `near`, then quieter as `near / distance`, fading to silence at `far`. With no camera (the title
screen, a load) it keeps the volume and the side it was last heard at; one started then is heard at its full volume, in
the middle. `playOn` follows the actor's position each frame (an `Actor` comes from `claysong/actors`, which needs
`actors.read`); once the actor is gone, the sound stays where it was last.

## The game's own sounds

> **Preview.** Which of the game's sub mixes is its music, its effects and its voices is not known until a game run
> has shown it, so in this build `has("audio.setGroupVolume")` and `has("audio.duck")` are false and both throw
> `NotAvailableError`. Ask `has()` first; the fake game has them once a test calls `game.audio.allowGroups()`.

A mod with `audio.game` can change how loud the game's own groups of sounds are, and hold its music down under a voice of
its own. It never hears them: a script cannot read the game's sound.

```js
import audio from "claysong/audio";
import { has } from "claysong";

if (has("audio.setGroupVolume")) audio.setGroupVolume("music", 0.3, { fade: 2 });   // the music down, over 2 s

using duck = audio.duck({ gain: 0.2, attack: 0.1, release: 0.8 });   // the music under the mod's narration...
narration.play();                                                   // ...back up over 0.8 s once the duck goes
```

- `audio.setGroupVolume(group, gain, { fade })`: `group` is `"music"`, `"effects"` or `"voices"`; `gain` 0 (silent) to 1
  (as the game plays it); `fade` 0 to 30 s, linear (left out: at once, within 5 ms). The group stays there until the
  mod sets it again, or stops (then back to the game's level over a quarter of a second). It takes the claim
  **`audio.groups`**: one mod at a time sets the game's groups (another's call throws `ClaimError` naming it). Setting
  every group back to 1 gives the claim back.
- `audio.duck({ gain, attack, release })`: a **Duck**, the mod's resource. While it stands the game's music is held at
  `gain` (0.25) of its level, reached over `attack` (0.1 s); released (`duck.release()`, a `using` block's end, the mod's
  stop), it comes back over `release` (0.5 s). Ducks need no claim: every mod's stand together, and the music is at the
  lowest one's gain. At most 8 a mod, 32 in all (`LimitError`).
- The music's level is its group's times the ducks'. The player's Volume applies after both, and the mods' own sounds
  are in none of the game's groups.

## The controller speaker

A mod with `audio.pad` chooses which of the game's own sounds play on a DualSense's speaker (on a USB cable), or on
headphones in its jack, as the player's Controller speaker page sets the speaker up. It names them by the game's sound
archives (`Sound/Resource/<archive>.bars.zs`) and the sounds in them, with patterns: `*` for any run of characters,
`?` for one, `|` between alternatives, each matched whole and with case. A sound's name may carry a few bytes of its
metadata before it, so start an asset pattern with `*`.

```js
import audio from "claysong/audio";

// the clayflute's notes on the controller and the TV, the rumble at half while they play
const clayflute = audio.routeToPad("ClayFlute", "*", { mode: "both", rumble: 50 });
// a row of the mod's own moves them: "tv" (with the rest of the game's sound), "pad" or "both"
clayflute.setMode("pad");
```

Claysong reads the player's archives on its audio thread a moment after a route is made or released, so a route
applies from the next sound that starts once they are read; a mode or a rumble change applies within a second. Where
two routes match a sound, the one made first, of any mod, has it: make the narrower route first. At most 32 routes a
mod, 64 in all. Released, or when the mod stops, its sounds play with the rest of the game's again. Claysong knows no
sound by its name: the routes are the mods'. The Controller speaker system mod (`game/mods/controller-speaker`) is the
one Claysong ships, its rows the page's kinds of sound. In the fake game, `game.audio.padRouteOf(archive, asset)` says
which route has a sound.

## Releasing a sound

A `Sound` is the mod's resource: `sound.release()` (or the end of a `using` block, or the mod stopping) gives its memory
back and ends its voices at once. After it, the sound's methods and `play()` throw `StaleHandleError`; `release()` again
does nothing. Release sounds you are done with (a level's music, say), or the limits below catch up with you.

## Limits

| Limit | Value | When it is hit |
|---|---|---|
| Sounds a mod holds (loaded, not released) | 64 | `load()` throws `LimitError` |
| Voices a mod plays at once (or waiting for their sound) | 32 | `play()` throws `LimitError` |
| Voices of every mod together | 128 | `play()` throws `LimitError` |
| Sounds of every mod together | 512 | `load()` throws `LimitError` |
| Mods using `claysong/audio` at once | 64 | `load()` throws `LimitError` |
| Sound a mod holds | 32 MB: decoded 16-bit samples (about 3 minutes of stereo at 48 kHz), a streamed sound's file and 1.5 s of decoded sound for each of its voices | the sound past it is `failed`; a streamed voice past it ends at once (the log says why) |
| One file | 16 MB; 32 MB streamed | the sound is `failed` |
| Voices of streamed sounds a mod plays at once | 8 | `play()` throws `LimitError` |
| Voices of streamed sounds of every mod together | 64 | `play()` throws `LimitError` |
| Files waiting to be decoded, every mod's together | 64 | `load()` throws `LimitError`: load it a little later |

## Testing a mod's sounds in the fake game

Nothing is heard in the fake game. It reads each file's header (as the game decodes it) to know its length, decodes it
at the end of the frame it was loaded in, and records every play:

```js
"an enemy that dies chimes where it fell": async (game, assert) => {
  game.setActor("octo", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 6, y: 1, z: 0 } });
  await game.frames(1);
  game.setActor("octo", { life: 0 });
  await game.frames(1);
  assert.equal(game.audio.plays[0].sound, "sounds/chime.ogg");
  assert.equal(game.audio.plays[0].actor, "octo");
  assert.ok(game.audio.voices[0].side > 0.5);   // to the right of the fake camera's view
},
```

- `game.audio.plays`: every voice the mod started: `{ frame, sound, volume, pan, pitch, loop, at, actor, effects }` (`at` a
  point, `actor` the test's key of the actor, `effects` `{ lowpass, reverb }` with their defaults filled in, or null).
- `game.audio.voices`: the voices playing now, with a placed one's `gain` and `side` from the camera (`game.camera.set`),
  `stream` for a voice of a streamed sound, and its `effects` (as `setEffects` last left them).
- `game.audio.sounds`: the mod's sounds, with their `state`, `duration`, `failure` and `stream`. A streamed sound counts
  its file's bytes, as in the game.
- `game.audio.setSoundVolume(percent)`: the mod's Sound volume row, as the player sets it.
- `game.audio.allowGroups()`: the game's groups as a build that knows them (absent until then, as in the game);
  `game.audio.groups` is `{ music, effects, voices }` as the fades and ducks leave them each frame, and `game.audio.ducks`
  the mod's ducks standing (`{ gain, attack, release }`). `game.claimHeldBy("audio.groups", "other/mod")` stands in for
  another mod holding the claim.

A voice lasts its sound's length at its pitch, in the fake game's time (`game.frames(n, { dt })`).

## Not yet

- Replacing the game's own sounds by name (spec section 4's "Music and sound replacement"): an opaque file replacement
  is a file mod's today ([the file contract](../dev/reference/mods.md)); a converter by name is a later tool.
- Effects on the game's own sounds (a mod's filter on the game's music): the effects are the mods' bus's alone.
