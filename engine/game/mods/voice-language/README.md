# Voice language (`system/voice-language`)

A system mod.

Applies the game's Voice Language option, saved in an earlier session, to the voices from the start. The game reads
`option.sav` after its voice resource has already picked the text language's voices, so without this mod a saved
Voice Language shows in the Options screen while the voices stay the text language's.

## Settings and keys

None. No keys.

## API and permissions

A Rust system mod with no permission: it sets no handler. Its engine callback is installed by `longshot-game` at the
start beside the core's, and follows the option while the mod runs; its stop sets it back (the game as shipped)
through the undo journal.

## Sites and hooks

Its own site (`sites.toml`): `options.voiceWritten`, an outcome site: nothing may set a handler on it at run time.

## Testing

```sh
cargo test -p sysmod-voice-language
Longshot.exe mod check game/mods/voice-language
```

## Why it is built in

It replaces the switch `HOS_VOICE_OPTION_FOLLOW`: turning the mod off is what `=0` did.
