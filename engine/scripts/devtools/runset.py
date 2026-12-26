"""A run's settings for the game (#2434), as dev.py's commands pass them: `LONGSHOT_SET`'s entries, `<mod id>:<key>=<value>`
each, commas between them and `\\,` a comma of a value (game/crates/longshot-game/src/run_set.rs reads them; a later
entry of a setting wins). A settings file of the game's form (settings.toml: a table per mod id, a key per setting)
gives the same entries, so a check, a queue job or a measurement takes a file of its own for its run alone. Python's
standard library only."""
import re
import tomllib

SWITCH = "LONGSHOT_SET"
# (a mod's id, `owner/name`, as api::manifest::id_valid takes it; a setting's key)
_ENTRY = re.compile(r"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*:[A-Za-z0-9_.-]+=")


def check(entry):
    """entry, as `--set` takes it; ValueError when it is not `<mod id>:<key>=<value>`"""
    entry = entry.strip()
    if not _ENTRY.match(entry):
        raise ValueError("--set %r: not <mod id>:<key>=<value> (system/graphics:vsync=on)" % entry)
    return entry


def entry(mod_id, key, value):
    """One entry, its value's commas kept as `\\,`; a TOML value as the file writes it (true/false, a number, a name)"""
    if isinstance(value, bool):
        value = "true" if value else "false"
    elif isinstance(value, (dict, list)):
        raise ValueError("%s:%s: a table or a list is no setting's value" % (mod_id, key))
    return check("%s:%s=%s" % (mod_id, key, str(value).replace(",", "\\,")))


def from_file(path):
    """The entries of a settings file (settings.toml's form: ["<mod id>"] tables of settings), in the file's order.
    ValueError for a file that is not TOML or holds what no entry can say (a value outside a mod's table, the [lines]
    table of lines no mod declares)"""
    try:
        with open(path, "rb") as f:
            doc = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise ValueError("%s: %s" % (path, e)) from e
    out = []
    for mod_id, table in doc.items():
        if not isinstance(table, dict) or "/" not in mod_id:
            raise ValueError("%s: %r is not a mod's table of settings (a [\"<mod id>\"] table)" % (path, mod_id))
        out += [entry(mod_id, k, v) for k, v in table.items()]
    return out


def joined(current, entries):
    """LONGSHOT_SET's value: current's entries (the environment's, "" for none), then these, which win over them"""
    parts = [p for p in [(current or "").strip().strip(",")] if p] + list(entries)
    return ",".join(parts)
