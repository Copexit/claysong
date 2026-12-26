# Discord status (`system/discord`)

A script system mod: the player's Discord status. Its guide is
[docs/modding/system-mods.md](../../../docs/modding/system-mods.md#the-discord-status).

**`discord_status` has no menu row and no place.** The mod is switched in the Mods tab (`profile.json`), and a
player's old `discord_status=` line is not read. `tests/test_menu_ini_keys.py` keeps the key retired, never reused.
