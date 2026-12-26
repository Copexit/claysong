# Graphics (`system/graphics`)

A system mod, always on and required: the declarations of the engine's graphics settings (#2434).

The renderer's picture settings: the Quality preset, output and upscaling, the screen, detail, post-processing, frame generation and latency, and the GPU.

## Settings and keys

Its `mod.toml` declares each setting with its key in `longshot_options.ini` as players' files hold it
(`tests/test_menu_ini_keys.py`'s FROZEN). Besides any mod's fields, Claysong's own area mods say who reads a setting
natively (`"abi"`: the renderer, the host), what it needs of the PC (`"needs"`, `"choiceNeeds"`), the list its choices
continue with (`"choicesFrom"`), how its line is written (`"codec"`, `"first"`) and when its row shows (`"shownIn"`):
[settings.md](../../../docs/modding/settings.md).

## API and permissions

A Rust system mod with no code and no permission. Its settings' effects are the renderer's and the host's, which read
the generated snapshot (`game/settings_abi.h`, made by `schema-gen` from the area mods' `mod.toml`).

The HDR settings are the hdr system mod's (`game/mods/hdr`), with the same keys.
