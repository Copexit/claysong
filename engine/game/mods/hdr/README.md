# HDR (`system/hdr`)

A system mod, always on (the player may switch it off): HDR10 out on an HDR display, and RenoDX's PsychoV35 tone map for the game's own
HDR (#2434; it was the renderer's Tone mapper row and its `scene_tonemap_pass.h` and `psychov35.h`).

## Settings and keys

Its `mod.toml` declares the HDR section's rows with their keys in `longshot_options.ini` as players' files hold them
(`tests/test_menu_ini_keys.py`'s FROZEN): `hdr`, `hdr_paper_white`, `hdr_peak_brightness`, `hdr_contrast` and
`hdr_tone_mapper`. The first four are the renderer's values (`"abi"`: the settings snapshot): the HDR10 swapchain, the
paper white and peak the game is told, the Expanded picture's grade. The menu system mod draws the rows in the HDR section,
with the HDR row's hint of why HDR stays SDR.

## What it does

With HDR on Native, an HDR display (the renderer's `hdr`) and the tone mapper on PsychoV35:

- a curve patch (`gfx.programs.patchCurve`, `gfx.curve`): the game's scene mapping programs, found by their Narkowicz
  fit's five constants and the luminance weights of its channels, take PsychoV35 (`src/psychov35.rs`, built as a list
  of float operations with `api::services::curve::CurveBuilder`) in place of the fit; the renderer knows neither;
- the scene buffer in RGBA16F (`game_core::render::want_scene_rgba16f`, the hook site `render.sceneFormat`), for the curve's
  highlights past 1. The host takes it with Native HDR alone, and the upscalers take that scene.

Vanilla, Expanded, Off or an SDR display keep the game's fit and its R11G11B10F scene. Stopping the mod releases the
patch and takes the RGBA16F scene back.

## Tests

`cargo test -p sysmod-hdr`: the manifest and its keys, the plan for each setting, the scene asked for reaching the host,
and the curve against RenoDX's own path (`src/reference.rs`, a port of its HLSL in f64, 3000 colours and more).

## Licence

GPL-3.0-or-later; `src/psychov35.rs` and `src/reference.rs` are MIT (RenoDX, `LICENSE-renodx.md`).
