"""On Android the seed's file goes once its translation is recorded, and never before.

The preparation's highest storage need is its end: the seed (~570 MB) was still there through the driver's cache step (~1.1 GB).
vk_draw.cpp seed_release_prepared lets it go; this checks where: only right after the record of a whole translation is written
(prepared_write under `if (whole)`), so a start cut short keeps it and prepares again from it; never in play (background) or
with RX_VK_SEED_CHECK; only on Android; and after the seed is closed (seed_close comes first in prepare_run).
python -I -B tests/test_seed_release_prepared.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    src = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    body = src[src.index("static void seed_release_prepared(bool background) {"):]
    body = body[:body.index("\n}\n")]
    assert "#ifdef __ANDROID__" in body, "Android only"
    assert re.search(r"if \(background \|\| env_on\(\"RX_VK_SEED_CHECK\"\)\) return;", body), "not in play, not with SEED_CHECK"
    calls = [m.start() for m in re.finditer(r"seed_release_prepared\(background\)", src)]
    assert len(calls) == 2, f"two calls expected, {len(calls)}"
    for at in calls:
        line = src[src.rindex("\n", 0, at) + 1:src.index("\n", at)]
        assert line.strip() == "if (whole) prepared_write(path, prepared_for), seed_release_prepared(background);", line
    run = src[src.index("bool prepare_run(void (*progress)"):]
    run = run[:run.index("\nvoid state_list_run()")]
    close = run.index("if (!env_on(\"RX_VK_SEED_CHECK\")) seed_close();")
    assert all(run.index(c) > close for c in ["seed_release_prepared(background)"]), "released before the seed was closed"
    assert run.index("seed_release_prepared(background)") < run.index("warm_libraries(progress)) {\n            crash_markers::end(warming);\n            return false;\n        }\n    }"), \
        "released before the driver's cache step"
    print("test_seed_release_prepared: OK")


if __name__ == "__main__":
    main()
