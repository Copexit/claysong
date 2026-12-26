# Play profiles

The public source ships no profiles. Both kinds the private tree uses are recorded from play, so they are derived
from the game and stay out of the public snapshot:

- `*_vk.profdata.xz`, the renderer's PGO profile;
- `guest.profile.xz`, the lifted game code's profile (guest addresses, code hashes and counts).

Builds work without them. The renderer build logs that it is built without a profile (`builder/crates/build-compile/src/vk_profile.rs`),
and the lift runs with profiling off (`builder/crates/build-driver/src/stages.rs`). Expect a little less speed in play
and a slower first build. CI builds of this snapshot are non-PGO builds.

To build with your own profiles, record them with your own copy of the game (docs/dev/reference/build.md,
"Record the guest profile", and docs/dev/developing.md, "Record the renderer's play profile"), then pass them with
`RX_VK_PGO=<file>` and `--guest-profile <file>`. Do not commit them to a public tree.
