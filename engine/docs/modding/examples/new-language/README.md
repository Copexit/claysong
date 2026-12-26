# English (Pirate)

An example [game language](../../i18n.md#game-languages) mod: `gameLanguages` in `mod.toml` adds "English (Pirate)" to
the Game language row, played in English (US), and `languages/en-US-x-pirate/ActorMsg/Npc.msbt.json` holds its texts
of one of the game's message files, by label. Chosen and the game started again, English (US)'s text archive has these
texts in place of the game's; every other language, English (US) included, stays as the game has it.

Its two labels are made up, so no text of the game's changes: a run's log names each label the game's file does not
have. A real language's labels are the ones you read from your own game's message files. It has no script, so no `mod
test`: `Longshot.exe mod check docs/modding/examples/new-language` checks the manifest and each texts file as the game
reads them.
