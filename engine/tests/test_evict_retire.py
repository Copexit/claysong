"""Compile and run what the eviction's later passes do with a GPU-drawn texture whose write-back is on the GPU
(gpu/vk/evict_retire.h; no game/GPU)."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]   # (run_all's compiler: CXX, else clang++, g++ or c++)

ROOT = Path(__file__).resolve().parents[1]


def check_source():
    """The eviction pass records the write-backs with the present's uploads and waits for none of them unless the switch
    asks; texture_frame finishes them before any pass, once the GPU is past their copies, and a retiring texture's bytes count
    as going and it is not chosen again"""
    src = (ROOT / "gpu/vk/vk_texture.cpp").read_text(encoding="utf-8")
    for needle in ('#include "evict_retire.h"',
                   'static const bool on = env_on("RX_VK_EVICT_WRITEBACK_WAIT");',
                   "if (!evict_writeback_wait()) {",
                   "if (e.flush && (!retire_room(*e.tex) || retire_record(e.tex, cmd)))",
                   "cmd = upload_cmd();",
                   "if (!flush_record(r.f, cmd)) return false;",
                   "tex->last_value = std::max(tex->last_value, rec_value);",
                   "if (retiring.empty() || retiring.front().value > completed_value) return;",
                   "ts.push_back(!r.remapped && drawn_alive(r.f.clip_lo, t) && t->id == r.id && t->retiring ? t : nullptr);",
                   "retire_cancel_remapped(lo, hi);   // (before the loop",
                   "const std::vector<uint64_t> other = drawn_others(ts);   // (drawn over since it was chosen",
                   "ok = flush_finish(r.f, true);",
                   "destroy_later(*t, completed_value);",
                   "    drawn_writeback_frame();\n    retire_finish();",
                   "uint64_t pending_bytes = evict_retire::pending(retiring_bytes, total_bytes);",
                   "if (tex->last_value > completed || tex->retiring) continue;"):
        if needle not in src:
            raise SystemExit("vk_texture.cpp no longer has: " + needle)
    # (the wait stays only behind the switch: flush_textures is the eviction's only other way)
    head = src.index("if (!evict_writeback_wait()) {")
    if "flush_textures(batch);" not in src[head:head + 3000]:
        raise SystemExit("the eviction's synchronous write-back is no longer behind RX_VK_EVICT_WRITEBACK_WAIT")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX") or "c++")
    args = parser.parse_args()
    check_source()
    with tempfile.TemporaryDirectory(prefix="evict-retire-") as tmp:
        exe = Path(tmp) / "evict-retire"
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror",
                        str(ROOT / "tests/test_evict_retire.cpp"), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
