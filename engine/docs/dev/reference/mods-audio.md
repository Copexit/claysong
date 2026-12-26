# Mods' audio

How `claysong/audio` works inside the game: a mod's own sounds decoded, mixed and placed in the world, and the game's
sound groups. What a mod sees is [Audio](../../modding/audio.md) in the modding docs.

| What | Where |
|---|---|
| The API: sounds, voices, places, groups and ducks | `game/crates/api/src/services/audio.rs` |
| The mixer, its decoding thread and streams | `game/crates/api/src/services/audio_mix.rs`, `audio_mix/decode.rs`, `audio_mix/ring.rs` |
| The filters and the reverb (the game's mixer's, ported) | `game/crates/api/src/services/audio_mix/dsp.rs` |
| The game's groups as the mods change them | `game/crates/api/src/services/audio_mix/groups.rs` |
| The output into the host's mix (`game_audio_mix`), the Ogg decoder | `game/crates/longshot-game/src/hosts.rs`, `game/game.h` |
| The host's mixer thread that calls it | [`host/nn_audio.c`](../../../host/nn_audio.c) |
| The checks | `cargo test -p api` (`audio_mix/tests.rs`: the mixer with its decoding thread), `cargo test -p longshot-game` (Ogg) |

## Threads

Three threads touch the mix, under one lock held only for a few entries at a time, never across a decode or a file
read:

- **The main thread** (the API, at the acquire phase): loads, plays, a voice's parameters, and each frame every placed
  voice's gain and side (`audio_place`).
- **The decoding thread** (`lsmod-audio`, made at the first load): decodes the files loaded whole (WAV in the crate,
  Ogg Vorbis by the host's decoder) with no lock held, and runs the streamed voices.
- **The host's mixer thread** (`host/nn_audio.c`): after rendering the game's own frame it calls `game_audio_mix`,
  which mixes every mod's voices into that frame. Nothing is allocated or freed there: a voice that ends is only marked,
  and the main thread sweeps it.

With no voice of any mod, no reverb ringing and the limiter at rest, a mix is one atomic load.

## Sounds and voices

A sound is a `.wav` or `.ogg` of the mod's folder. Loaded whole, it is kept as 16-bit PCM at the file's own rate (1 or
2 channels, files up to 16 MiB). Loaded `{ stream: true }`, an Ogg Vorbis file (up to 32 MiB) is kept as its bytes, and
each voice of it gets its own decoder and a ring of 1.5 s, topped up 4,096 frames at a time; a looping stream rewinds
at its end, and a ring run dry gives silence (counted as an underrun) and keeps its place.

Each voice is resampled once from its sound's rate by its pitch (0.25 to 4, linear), its gains ramped across the frame
so a change does not click (a stopped voice fades out over one), through its low pass and its mod's reverb when it has
them, then the mods' bus and the game's frame go through one limiter. The output rate is 48 kHz.

| Limit | Value |
|---|---|
| Sounds a mod, all mods | 64, 512 |
| Voices a mod, all mods | 32, 128 |
| Streams a mod, all mods | 8, 64 |
| Bytes of sound a mod | 32 MiB |
| Ducks a mod | 8 |

## Placed voices

A voice played at a point or on an actor gets its gain and its side each frame from the camera's last view
(`game_core::camera::last`) and the point (an actor's position, read again each frame while it is listed). With no live
camera, it keeps where it was last heard.

## The game's groups

`audio.setGroupVolume` (under the claim `audio.groups`) fades one of the game's groups (music, effects, voices), and
`audio.duck` holds the music down while it stands. Each gain moves linearly over the time asked (a fade of 0 takes one
audio frame); the ducks hold the music at the lowest gain of those standing, reached over that duck's attack, and it
comes back over the release of the last one gone. A stopped mod's groups go back to the game's level over a quarter
second.

The host does not yet tell the game's sub mixes apart: `longshot-game`'s audio output answers `groups_known` false, so
`audio.setGroupVolume` and `audio.duck` are absent features in today's build (`has()` is false).

What a game run showed (2026-11-30, `HOS_AUDIO_STATS=1`, the first map with its music playing): the game's voices all
go through splitters, and the splitters send them straight into the mix the final mix takes; the sub mixes below it
carry next to nothing. The music has no sub mix of its own here, so the groups cannot be told apart, nor scaled, by
sub mix: they need the voices themselves told apart (a streamed voice is likelier music), which is still to find.
