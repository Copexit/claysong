# One Patch

An example [ExeFS patch](../../unsafe.md) mod: `exefs/one-patch.pchtxt`, one IPSwitch line writing one AArch64 NOP. Its
`@nsobid` is made up, so it is for no game and the build applies nothing; a real patch names the game's main build id.
`exefs` is of the unsafe tier: the player accepts the mod's code before the build applies it.

A patch has no script, so it has no `mod test`: `Longshot.exe mod check docs/modding/examples/one-patch` parses each
patch file as the build does. Whether its build id is the game's, and whether a write would stop one of the game's hook
sites resolving, need the game's main: the build checks them, and the Mods tab lists what applied.
