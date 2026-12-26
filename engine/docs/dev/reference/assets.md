# Assets

How a content mod's skins, models and animations are made into the game's files on the player's PC, and what is known
of those formats. What a mod sees is [Assets](../../modding/assets.md) in the modding docs. Everything is
made from the mod's own files and the player's own game the first time the game starts with the mod, and kept in
`modcache/`: never a file of the game or one made from it in a mod or the repository.

| What | Where |
|---|---|
| Skins and the checks of a mod's model and animations | `game/crates/content/src/assets/mod.rs` |
| Models (BFRES): read, checked, renamed | `game/crates/content/src/assets/bfres.rs` |
| Textures (BNTX), BC7 blocks, a mod's PNG or KTX2 images | `game/crates/content/src/assets/{bntx,bc7,png,ktx2}.rs` |
| A mod's sound made one of the game's streams (BWAV) | `game/crates/content/src/assets/bwav.rs` |
| The output recipes (`bntx:`, `bwav:`, `zs:`) | `game/crates/content/src/assets/recipe.rs` |
| A mod's glTF model, drawn by the world layer (not a game file) | `game/crates/content/src/assets/gltf.rs`; [World](world.md#shapes-and-models-in-the-scene) |
| The checks | `cargo test -p content` |

## Skins

The copied actor's model is `Model/<ModelProjectName>.<FmdbName>.bfres.zs` (its ModelInfo component's names). A skinned
actor's model is a copy of it, `Model/<project>.<FmdbName>.bfres`, `project` being its own `<word>_<id>` (its
ModelInfo's ModelProjectName and its ActorInfo row set to it by the content stage), whose materials name `<project>_<n>`
for each texture the skin gives, in place of the game's. `Tex/<project>_<n>.bntx` is the mod's PNG made a BNTX in the
game texture's own colour space and channels, encoded BC7 or left RGBA8; a texture the game has no file of is taken as
sRGB colour. Every other texture and byte of the model is the game's.

## The formats

- **BFRES** (`bfres.rs`): the header `"FRES    "`, version 10.x (the game's are 10.4.0); a string pool (`_STR`) and a
  relocation table (`_RLT`); one model (FMDL) with its skeleton and materials; a material (FMAT, 0xB0 bytes) names its
  textures by an array of string pointers at +0x20, the count at +0xA2; a skeleton (FSKL) its bones (0x58 bytes each,
  the count at +0x38). A rename changes no structure: the new names are strings added to the pool (in the room between
  the pool and the GPU buffers, or before the relocation table, which moves), and the pointers are set to them. Every
  offset is checked before it is read.
- **BNTX** (`bntx.rs`): header version 4.1.1, platform `"Ounc"`, one BRTI, its data in a BRTD at 0x1000, the
  relocation table after it; the texture block-linear in the Switch 2's GOB (the Tegra X1's with the offset bits 5 and 6
  swapped), the block height of a level the first's lowered to its rows. R8G8B8A8 and BC7, unorm or sRGB, are written;
  BC7 by the port of bc7enc (`bc7`).
- **BWAV** (`bwav.rs`): DSP-ADPCM, one or two channels, with a loop; the layout is the one `host/audio_source.h` reads.

These were read from the game's own files on a PC with the game; each writer remakes the game's files byte for byte, or
renames them leaving every other byte as it was, as the game-free tests check against vectors with no game data.

## Models and animations of a mod

`content.model` serves a model file the mod brings; the start checks it against the copied actor's model and says in the
log which bones the actor's components name that it lacks. An actor's `animations` puts `.anim.bfres` files of the mod in
its Animation component's `AnimationResources`, before or after the game's; each is checked against the actor's model,
and the log names its clips and the bones it moves that the model lacks. `claysong-mod skeleton` writes a model's bones
as glTF from the player's game, and `claysong-mod anim` writes a glTF's animations as an `.anim.bfres` of the mod's own
curves.

## glTF to BFRES: design

There is no converter from glTF to the game's models. The game's models are BFRES 10.4 with data the community's tools
do not write (the mesh programs' per-shape data is one of the open questions), and no code here builds a mesh into
one. What exists today:

- a mod's glTF model is read by `content::assets::gltf` and drawn by the [world layer](world.md#shapes-and-models-in-the-scene)
  as a static mesh, not as a game actor's model;
- `content.model` takes a BFRES file the author made, checked as above;
- skins rename a copied game model and give it new textures, which needs no new mesh.

A converter on the player's PC, built on the copied actor's own model, is not yet built.

## What a game run has to confirm

No game run has shown a skin, a model or a clip of a mod yet. A first run should confirm:

- A skinned actor ([red-cucco](../../modding/examples/red-cucco)) draws with the mod's images, the right way
  up and in the right colour space, with BC7 and RGBA8 both.
- A model given with `content.model` draws, and the bones the log names as missing are the ones that do not move.
- A clip of the mod's ([puffed-cucco](../../modding/examples/puffed-cucco)) plays in place of the game's of the
  same name, with `order: "first"` or `"last"` (which of two clips of one name the game plays).
- A replaced music stream plays and loops (also in [Content](content.md#what-a-game-run-has-to-confirm)).
