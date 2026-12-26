# Site Rules

Rules at one of the game's hook sites, the second way to answer a site (docs/modding/rules.md, "Rules at hook sites"):

- `mod.toml` declares a snapshot (`snapshot = { fov = "f32" }`) and asks for `hooks.change`;
- `rules.toml` scales `camera.lens`'s `angle` by `snapshot.fov` and captures the angle after it;
- `src/main.ts` publishes the factor once (`publish`), and logs each second the site's hits and time
  (`sites()`) and the newest angle captured (`captures("lens")`).

No build is needed: `camera.lens` is the game's own site. `Longshot.exe mod check` checks each rule against the
site's arguments, the snapshot and the permissions.
