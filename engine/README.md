# Claysong engine

The engine source of Claysong: the static recompiler, the renderer (`libclaysong_vk.so`) and the on-device builder
(`libclaysong_builder.so`) that the Android app ships. It comes from the upstream recompiler (see [ATTRIBUTION.md](ATTRIBUTION.md)).

- To play, use the Android app: see [the main README](../docs/README.md). Nothing here contains the game.
- To build the native libraries, use NDK `28.2.13676358`; each release publishes them as one checksum-pinned tarball
  (`natives-v2` for v0.1.1).
- What the public export changed in this tree: [PUBLIC-SNAPSHOT.md](PUBLIC-SNAPSHOT.md).

The documents under `docs/` come from the upstream desktop project and describe its Windows and Linux builds, not the
Android app.
