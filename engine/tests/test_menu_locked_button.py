"""A button that is locked does nothing when pressed (#1633; #2434 f: the game's settings-host presses it).

The menu system mod presses a row by its key (settingsHost.press, api services/settings_host.rs press). A row locked now
(its mod's lock, or a renderer module's MENU_LOCK, which the capabilities' locked list gives) is refused before anything
runs: not the recordings' press, not the renderer's typed press (LS_ACTION_PRESS, its MENU_PRESS table), not a mod's
button. A locked button must not run, nor fall through to another row's press.

    python -I -B tests/test_menu_locked_button.py
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
REFUSED = "let lock = self.service_row(key).filter(|r| !r.locked.is_empty());"
RUNS = ("super::recordings::owns(key)", "connection::action(connection::Action::Press(key))", "r.kind == SettingKind::Button")


def fail(why):
    raise SystemExit("FAIL: " + why)


def main():
    host = (ROOT / "game/crates/api/src/services/settings_host.rs").read_text(encoding="utf-8")
    press = block(host, "fn press(&self, _cx: &mut CallCx<'_>, key: &str, promise: Promise) -> ApiResult<()> {")
    if press.count(REFUSED) != 1 or "promise.reject(locked(&row));" not in press:
        fail("settings_host.rs press: a locked row is not refused")
    for part in RUNS:
        if part not in press or press.index(part) < press.index("promise.reject(locked(&row));"):
            fail("settings_host.rs press: %s runs before a locked row is refused" % part)
    print("PASS: a locked button is refused before any press runs")


if __name__ == "__main__":
    main()
