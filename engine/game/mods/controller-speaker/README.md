# Controller speaker (`system/controller-speaker`)

A system mod, in TypeScript.

Which of the game's own sounds play on a DualSense's speaker (on a USB cable), or on headphones in its jack: GuideWisp's
voice and flight, Z-targeting, the clayflute, pick-ups, items, fairies, the menus, the Stone of Agony, the low-health
alarm, fishing and bottles, each where its row of the Controller speaker page says.

## Settings and keys

Twelve choices on the Controller speaker page (Audio tab), each Off, Controller only or Controller + TV, kept in
`longshot_options.ini` under the keys the Insert menu's rows had (`pad_speaker_guidewisp_voice` ... `pad_speaker_bottle`,
`tests/test_menu_ini_keys.py`). No keys. The speaker's volume, its sync and the headphones' rows are the Audio area
mod's: the host reads them.

## API and permissions

`audio.pad`: `claysong/audio`'s `routeToPad`, one route a kind of sound (two for pick-ups and fishing), each by the
names of the game's sound archives and of the sounds in them (`src/sounds.ts`); a row's change sets its routes' mode.
The host reads the player's archives and plays each sound a route matches on the pad; it knows no sound's name.

## Sites and hooks

None.

## Testing

```sh
Longshot.exe mod test game/mods/controller-speaker
```

## Why it is built in

It replaces `host/audio_source.h`'s classes and the renderer's Controller speaker rows for them; the speaker itself
stays the host's (`host/pad_speaker.c`).
