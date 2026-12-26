"""The headset's rules (gpu/vk/headset_rules.h): where the screen stands for any head, which copy of the game's picture is
written and which is shown, what each session state asks for, and the lists read from the runtime; and, read from the
sources, that nothing of OpenXR is linked, the session states are openxr.h's, every runtime call that may use the queue is
made under its lock, and with the row off each call from outside is one test. Each rule is then broken on purpose and the check must fail.
No game, GPU, headset or OpenXR runtime required.

python -I -B tests/test_headset_rules.py [--cxx g++]
"""
import argparse
import re
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

PROGRAM = r'''
#include "headset_rules.h"
#include <cstdio>

using namespace mkwvk::headset_rules;
static int failed = 0;
#define CHECK(what, cond) do { if (!(cond)) { std::printf("FAIL %s (line %d)\n", what, __LINE__); failed++; } } while (0)

static bool near(float a, float b) { return std::fabs(a - b) < 1e-3f; }
static Quat about(float x, float y, float z, float degrees) {
    const float h = degrees / 57.29578f / 2;
    return {x * std::sin(h), y * std::sin(h), z * std::sin(h), std::cos(h)};
}
static Quat mul(const Quat& a, const Quat& b) {
    return {a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y, a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w, a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z};
}

int main() {
    // the screen: for every turn of the head it is upright, at its height, kScreenMetres away, facing it, where the head looks
    const Vec3 at{1, 1.6f, -2};
    for (int yaw = -180; yaw <= 180; yaw += 15)
        for (int pitch = -85; pitch <= 85; pitch += 17)
            for (int roll = -60; roll <= 60; roll += 30) {
                const Quat turn = mul(mul(about(0, 1, 0, (float)yaw), about(1, 0, 0, (float)pitch)), about(0, 0, 1, (float)roll));
                const Pose p = screen_place({turn, at});
                const Vec3 up = rotate(p.turn, {0, 1, 0}), face = rotate(p.turn, {0, 0, 1});
                const float a = (float)yaw / 57.29578f;
                CHECK("upright", near(up.x, 0) && near(up.y, 1) && near(up.z, 0));
                CHECK("at the head's height", near(p.place.y, at.y));
                CHECK("where the head looks", near(p.place.x, at.x - std::sin(a) * kScreenMetres) &&
                                                  near(p.place.z, at.z - std::cos(a) * kScreenMetres));
                CHECK("facing the head", near(face.x, std::sin(a)) && near(face.z, std::cos(a)));
            }
    for (const float pitch : {90.0f, -90.0f}) {   // (straight up, straight down: the way the rest of the head points)
        const Pose p = screen_place({mul(about(0, 1, 0, 40), about(1, 0, 0, pitch)), {}});
        const float a = 40 / 57.29578f;
        CHECK("straight up or down", near(p.place.x, -std::sin(a) * kScreenMetres) && near(p.place.z, -std::cos(a) * kScreenMetres) &&
                                         near(p.place.y, 0));
    }
    const Size wide = screen_size(1920, 1080), odd = screen_size(2389, 1000);
    CHECK("the picture's shape", near(wide.w / wide.h, 16.0f / 9) && near(odd.w / odd.h, 2.389f) && near(wide.w, odd.w));
    CHECK("70 degrees", near(2 * std::atan(wide.w / 2 / kScreenMetres) * 57.29578f, 70));
    // an eye of its own turn, either way round, and a straight one
    CHECK("canted", eye_turned(about(0, 1, 0, 5)) && eye_turned(about(0, -1, 0, 5)) && eye_turned(about(0, 0, 1, 3)));
    CHECK("straight", !eye_turned({}) && !eye_turned({0, 0, 0, -1}) && !eye_turned(about(0, 1, 0, 0.2f)));
    // the slots
    {
        const uint64_t none[4] = {0, 0, 0, 0}, some[4] = {7, 9, 8, 12}, all[4] = {10, 11, 12, 13};
        CHECK("nothing yet", newest_slot(none, 4, 50) == -1 && free_slot(none, 4, 0, -1) == 0);
        CHECK("the newest done", newest_slot(some, 4, 11) == 1 && newest_slot(some, 4, 12) == 3 && newest_slot(some, 4, 6) == -1);
        CHECK("the lowest free", free_slot(some, 4, 11, -1) == 0);
        CHECK("not the one read", free_slot(some, 4, 11, 0) == 2);
        CHECK("not one still pending", free_slot(all, 4, 10, -1) == -1 && free_slot(all, 4, 11, -1) == 0);
        CHECK("not the newest", free_slot(all, 4, 10, 2) == -1 && free_slot(all, 4, 11, 0) == -1);
    }
    {   // (a run: the game ahead of the GPU by up to 3 pictures, the reader slow: one being read is never written, and
        // the newest done is never lost)
        uint64_t values[6] = {}, done = 0, value = 0;
        int reading = -1, left_out = 0;
        uint64_t read_value = 0;
        for (int step = 0; step < 5000; step++) {
            if (step % 7 < 4 && value < done + 3) {
                const int before = newest_slot(values, 6, done);
                const int k = free_slot(values, 6, done, reading);
                value++;
                if (k < 0) left_out++;
                else {
                    CHECK("a picture being read is never written", k != reading);
                    CHECK("the newest is kept", k != before);
                    values[k] = value;
                }
            }
            if (step % 3 == 0 && done < value) done++;
            if (step % 11 == 0) reading = newest_slot(values, 6, done), read_value = reading >= 0 ? values[reading] : 0;
            CHECK("the picture read is the same until given back", reading < 0 || values[reading] == read_value);
            if (step % 11 == 8) reading = -1;
        }
        CHECK("six are enough for three ahead", left_out == 0);
    }
    // the session: every state there is
    for (int state = 0; state <= 8; state++) {
        const Act want = state == 2 ? Act::Begin : state == 6 ? Act::End : state >= 7 ? Act::Quit : Act::None;
        CHECK("session state", session_act(state) == want);
        CHECK("placed again", session_places(state) == (state == 3));
    }
    // the lists
    CHECK("a format", pick<int64_t>({43, 50, 37}, {37, 44, 50}, 0) == 50 && pick<int64_t>({43}, {44}, 0) == 0 &&
                          pick<int64_t>({43}, {}, 0) == 0);
    const auto w = words(std::string("VK_KHR_a VK_KHR_b  VK_KHR_c\0", 28));
    CHECK("extension names", w.size() == 3 && w[0] == "VK_KHR_a" && w[1] == "VK_KHR_b" && w[2] == "VK_KHR_c");
    CHECK("no names", words("").empty() && words(std::string("\0", 1)).empty() && words(" ").empty());
    if (failed) return 1;
    std::printf("headset rules: ok\n");
    return 0;
}
'''

# (each rule broken on purpose: the program must fail, so it is the rule that is checked and not the program's own sums)
BROKEN = (
    ("head.place.y, head.place.z + ahead.z", "head.place.y + ahead.y, head.place.z - ahead.z"),
    ("if (flat < 0.05f) {", "if (false) {"),
    ("const float yaw = std::atan2(-ahead.x, -ahead.z);", "const float yaw = std::atan2(ahead.x, -ahead.z);"),
    ("std::fabs(eye.w) < 0.99996f", "eye.w < 0.99996f"),
    ("width * (float)h / (float)w", "width * (float)w / (float)h"),
    ("values[i] <= done && (k < 0", "(k < 0"),
    ("i != reading && i != newest", "i != newest"),
    ("i != reading && i != newest", "i != reading"),
    ("i != newest && values[i] <= done) return i;", "i != newest) return i;"),
    ("case 6: return Act::End;", "case 6: return Act::None;"),
    ("case 7:                      // LOSS_PENDING", ""),
    ("return state == 3;", "return state == 4;"),
    ("list[end] != ' ' && list[end]", "list[end] != ' '"),
)


def code(text):
    return re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)


def check_sources():
    rules = (VK / "headset_rules.h").read_text(encoding="utf-8")
    api = (ROOT / "third_party" / "openxr" / "include" / "openxr" / "openxr.h").read_text(encoding="utf-8")
    for number, name in re.findall(r"case (\d):[^/\n]*// (\w+)", rules):   # (the states' numbers are openxr.h's)
        if "XR_SESSION_STATE_%s = %s," % (name, number) not in api:
            raise SystemExit("headset_rules.h: session state %s is not %s in openxr.h" % (name, number))
    if "XR_SESSION_STATE_SYNCHRONIZED = 3," not in api:
        raise SystemExit("headset_rules.h session_places: SYNCHRONIZED is not 3 in openxr.h")
    cpp = VK / "vk_headset.cpp"
    if not cpp.exists():
        return
    text = code(cpp.read_text(encoding="utf-8"))
    # OpenXR is loaded by name at run time, never linked
    build = "".join(p.read_text(encoding="utf-8") for p in sorted((ROOT / "builder" / "crates" / "build-compile" / "src").rglob("*.rs")))
    if re.search(r"openxr_loader|-lopenxr", build) or not re.search(r"#define XR_NO_PROTOTYPES", text):
        raise SystemExit("the OpenXR loader must be loaded by name at run time, never linked")
    # (XR_KHR_vulkan_enable: the runtime may use the session's queue inside these. held() takes the queue's lock)
    for call in ("xrBeginFrame", "xrEndFrame", "xrAcquireSwapchainImage", "xrReleaseSwapchainImage", "xrCreateSwapchain",
                 "xrDestroySwapchain", "xrCreateSession", "xrDestroySession", "xrBeginSession", "xrEndSession"):
        if not re.search(r"held\(%s," % call, text) or re.search(r"(?<!\w)%s\(" % call, text):
            raise SystemExit("vk_headset.cpp: %s is not made through held() alone" % call)
    for wait in ("xrWaitFrame", "xrWaitSwapchainImage", "vkWaitForFences"):
        if not re.search(r"(?<!held\()(?<!\w)%s\(" % wait, text) or "held(%s" % wait in text:
            raise SystemExit("vk_headset.cpp: %s is a wait: never under the queue's lock" % wait)
    # off: the outside's calls each begin with one test (close's under the lock it shares with start), and OpenXR is reached
    # only past the row
    for first in (r"void start\(\) \{\s*if \(!wanted\) return;", r"\{\s*wanted = asked\(\) && connect\(\)",
                  r"void device_extensions\([^)]*\) \{\s*if \(!wanted\) return;",
                  r"void close\(\) \{\s*std::unique_lock lk\(life\);\s*close_asked = true;\s*if \(!worker\.joinable\(\)\) return;"):
        if not re.search(first, text):
            raise SystemExit("vk_headset.cpp: with the row off more than one test is made (%s)" % first)
    replay = code((VK / "vk_replay.cpp").read_text(encoding="utf-8"))
    if replay.count("headset::present(") != 1 or "if (src && headset::on()) headset::present(" not in replay:
        raise SystemExit("vk_replay.cpp: the headset's copy is not behind headset::on()")


def run(cxx, rules, tmp, warnings=("-Wall", "-Wextra", "-Werror")):
    (tmp / "headset_rules.h").write_text(rules, encoding="utf-8")
    src, exe = tmp / "headset_rules_test.cpp", tmp / "headset-rules"
    src.write_text(PROGRAM, encoding="utf-8")
    subprocess.run([cxx, "-std=c++20", *warnings, "-I", str(tmp), str(src), "-o", str(exe)], check=True)
    return subprocess.run([str(exe)], capture_output=True, text=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    check_sources()
    rules = (VK / "headset_rules.h").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="headset-rules-") as tmp:
        out = run(args.cxx, rules, Path(tmp))
        print(out.stdout, end="")
        if out.returncode:
            raise SystemExit(1)
        for old, new in BROKEN:
            if rules.count(old) != 1:
                raise SystemExit("headset_rules.h: the line to break is not found once: " + old)
            if run(args.cxx, rules.replace(old, new), Path(tmp), ()).returncode == 0:
                raise SystemExit("a broken rule was not noticed: %s -> %s" % (old, new))
    print("each of %d broken rules noticed" % len(BROKEN))


if __name__ == "__main__":
    main()
