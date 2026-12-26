# Renderer settings (`system/renderer-settings`)

A system mod, always on and required: the renderer's hidden settings, each an environment switch before: the GPU replay, the pipelines and shaders, draws, presents and the device's rules.

## Settings and switches

Every setting is hidden (`hidden = true`): it has no row in the Insert menu, and a run sets it with its old environment
switch (its `"switch"`, in the game's environment (the builder resolves `claysong_env.txt` into it)), with `LONGSHOT_SET=system/renderer-settings:<key>=<value>` or
with `--set`. `claysong --list-settings` lists them. The switch's row in `gpu/vk/switches.def` is a `SETTING` row naming
the setting ([switches](../../../docs/dev/reference/switches.md)).

## API and permissions

A Rust system mod with no code and no permission. Its settings' effects are the renderer's and the host's, which read
the generated snapshot (`game/settings_abi.h`, made by `schema-gen` from the area mods' `mod.toml`).
