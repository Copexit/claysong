"""A mod's history blend (gfx.programs.blendHistory) runs once after its program's draw, never while it is armed, and only
for the program a hook names (gpu/vk/vk_draw.cpp's HistoryGuard, history_blend; no game, no GPU).

    python -I -B tests/test_history_guard.py --cxx g++
"""
import argparse
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]
p = argparse.ArgumentParser()
p.add_argument('--cxx', required=True)
a = p.parse_args()
source = (ROOT / 'gpu/vk/vk_draw.cpp').read_text(encoding='utf-8')
blend = source[source.index('void history_blend('):source.index('void draw(VkCommandBuffer')]
assert blend.index('end_pass(cmd)') < blend.index('vkCmdPipelineBarrier2(')
assert blend.index('end_pass(cmd)') < blend.index('vkCmdDispatch(')
assert blend.index('std::lock_guard hist_lock(hist_mu);') < blend.index('mask_reap('), 'its state under its lock'
start = source.index('    struct HistoryGuard {')
end = source.index("    // (claysong) the mods' effects after this program's draws", start)
actual = source[start:end]
fixture = r'''
#include "@@ROOT@@/gpu/vk/program_hooks.h"
#include <cassert>
#include <vector>
using VkCommandBuffer = uint64_t;
constexpr VkCommandBuffer VK_NULL_HANDLE = 0;
struct Texture {};
std::shared_ptr<const program_hooks::Table> now;
const program_hooks::Table* program_hooks_now() { return now.get(); }
std::vector<int> events;
float want_weight = 0;
void history_blend(VkCommandBuffer cmd, Texture* tex, uint32_t level, uint32_t layer, const program_hooks::History& hk) {
    assert(cmd == 1 && tex && level == 2 && layer == 3 && hk.weight == want_weight && hk.channels == 6);
    events.push_back(2);
}
void production_draw(uint64_t key, int targets) {
    struct { uint64_t key; } p{key};
    Texture texture;
    struct { int n; Texture* color[1]; uint32_t color_level[1], color_layer[1]; } at{targets, {&texture}, {2}, {3}};
    VkCommandBuffer cmd = 1;
    @@ACTUAL@@
    assert(events.empty());
    events.push_back(1);
}
void check(uint64_t key, int targets, float weight, std::vector<int> expected) {
    events.clear();
    want_weight = weight;
    std::vector<GameProgramHook> hooks;
    if (weight > 0) {
        GameProgramHook h{};
        h.kind = GAME_HOOK_HISTORY, h.program = 0x77, h.history_weight = weight, h.history_channels = 6;
        hooks.push_back(h);
    }
    const GameProgramHookList l{1, (uint32_t)hooks.size(), hooks.data()};
    now = program_hooks::take(&l);
    production_draw(key, targets);
    assert(events == expected);
}
int main() {
    check(0x77, 1, .85f, {1, 2});   // (the draw, then the blend: once)
    check(0x77, 1, 0, {1});         // (no hook)
    check(0x77, 0, .85f, {1});      // (no colour target)
    check(0x78, 1, .85f, {1});      // (another program)
    now.reset();
    events.clear();
    production_draw(0x77, 1);       // (no table at all)
    assert(events == std::vector<int>{1});
}
'''
with tempfile.TemporaryDirectory() as t:
    cpp, exe = Path(t) / 'test.cpp', Path(t) / 'test'
    cpp.write_text(fixture.replace('@@ACTUAL@@', actual).replace('@@ROOT@@', ROOT.as_posix()), encoding='utf-8')
    subprocess.run([a.cxx, '-std=c++20', '-O1', '-Wall', '-Wextra', str(cpp), '-o', str(exe)], check=True)
    subprocess.run([str(exe)], check=True)
print('The history blend runs once after its program\'s draw: PASS')
