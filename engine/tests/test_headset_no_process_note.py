"""A headset runtime the confined game cannot reach has the log say the sandbox's part (gpu/vk/vk_headset.cpp): the
confined game starts no process, so a runtime whose client starts its own service from the game (SteamVR's vrstartup)
does not start. Each failure of connect() to reach the runtime (no instance, no system) says it; sandbox.md and the
player's advanced.md say it too. No game, GPU or headset required.

    python -I -B tests/test_headset_no_process_note.py
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def main() -> None:
    src = (ROOT / "gpu/vk/vk_headset.cpp").read_text(encoding="utf-8")
    start = src.find("bool connect() {")
    if start < 0:
        raise SystemExit("FAIL: vk_headset.cpp's connect() is not found")
    body = src[start:src.find("\n}\n", start)]
    if "the game starts no process" not in src:
        raise SystemExit("FAIL: no log line says the confined game starts no process")
    for at in ("create(&ci, &s.instance)", "xrGetSystem(s.instance"):
        i = body.find(at)
        if i < 0 or "say_no_process()" not in body[i:i + 300]:
            raise SystemExit(f"FAIL: connect()'s failure at {at} does not say the sandbox's part")
    for doc in ("docs/dev/reference/sandbox.md", "docs/user/advanced.md"):
        text = (ROOT / doc).read_text(encoding="utf-8")
        if "SteamVR" not in text or "start" not in text or "process" not in text and "programs" not in text:
            raise SystemExit(f"FAIL: {doc} does not say a runtime that starts its own service does not start")
    print("ok")


if __name__ == "__main__":
    main()
