# SPDX-License-Identifier: GPL-3.0-or-later
"""The texel route's BC3 group (gpu/vk/vk_texture.cpp, bc3_group) records its encodes and copies into the command buffer its
decodes went into, so it must be flushed before that command buffer ends. An upload command buffer ends mid-recording only in
replay_flush_upload (gpu/vk/vk_replay.cpp), which must flush the group (texture_upload_chunk_ending) before anything else, and at
the recording's end in texture_uploads_recorded. An RGBA8 ASTC upload's chunk flush once ended a command buffer with a group
pending, and the next BC3 upload recorded the group into the ended one: RADV read a null pointer (lab, RX 580, 2026-12-01).
Game-free: reads the source.

python -I -B tests/test_bc3_group_flush.py
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block   # noqa: E402

ROOT = Path(__file__).resolve().parents[1]


def need(ok, why):
    if not ok:
        sys.exit("FAIL: " + why)


def main():
    replay = (ROOT / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    tex = (ROOT / "gpu/vk/vk_texture.cpp").read_text(encoding="utf-8")
    flush = block(replay, "bool replay_flush_upload(VkCommandBuffer& cur) {", where=ROOT / "gpu/vk/vk_replay.cpp")
    hook = flush.find("texture_upload_chunk_ending();")
    need(hook >= 0, "replay_flush_upload does not flush the BC3 group: a pending group would be recorded into an ended command buffer")
    for later in ("vkEndCommandBuffer(", "full_barrier("):
        at = flush.find(later)
        need(at < 0 or hook < at, f"replay_flush_upload flushes the BC3 group after its {later.rstrip('(')}: the group must come first")
    need("bc3_group_flush();" in block(tex, "void texture_upload_chunk_ending() {", where=ROOT / "gpu/vk/vk_texture.cpp"),
         "texture_upload_chunk_ending does not flush the BC3 group")
    need("bc3_group_flush();" in block(tex, "bool texture_uploads_recorded() {", where=ROOT / "gpu/vk/vk_texture.cpp"),
         "texture_uploads_recorded does not flush the BC3 group before the recording ends")
    print("PASS: the BC3 group is flushed before an upload chunk's command buffer ends and at the recording's end")


if __name__ == "__main__":
    main()
