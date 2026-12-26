"""The presents on a queue of a compute family of their own only when the Debug tab's Present queue row asks for it (off by
default on every PC; a run's LONGSHOT_SET=system/developer:present_queue=true sets the row for that run).

On the replay's queue a present waits behind the game's next frame, so frame generation's frames, each presented at its own
time, reached the screen together: with V-Sync Off at 3x a third of them under 2 ms after the one before (an RTX 5090 on
621.24), 0.1% or less on a queue of their own. #1476 made the queue the default with NVIDIA's driver 621.24 and newer on
Windows; a tester's RTX 5080 on that driver then lost the GPU with frame generation on (2x and 3x, Built-in FG and DLSS
FG, mailbox and FIFO), and the crashes stopped with the queue off (#1491, another RTX 5080, looks the same).
v2.0.9 had turned it off after an RTX 4090 on 621.14 had a black screen with it (Upstream issue 1161). So it is opt-in.

The behaviour (gpu/vk/vk_main.cpp create_device's queue choice, cut out and compiled, its Windows branch included on any
host): the row's value in the game's snapshot as the run started (settings_start().present_queue: the run's --set or
LONGSHOT_SET over the file's), Off: no family, for NVIDIA's driver 621.24 and newer too; On: the first compute family
without graphics, none where there is no such family; before the game's snapshot (all zero), Off.
The text checks: the row is the developer mod's declaration (a toggle, off, applied after a restart, the Quality preset
left alone, on the Debug tab) the threads module takes at the start; RX_VK_PRESENT_QUEUE is a GONE switch; the
device-lost message names the row while the queue is in use; DLSS Frame Gen's exit takes no queue's lock (a present stuck
on its queue would hold it); docs/dev/reference/architecture.md's frame generation rule 5 names
the row and its default.

    python -I -B tests/test_present_queue_default.py --cxx clang++ --headers <Vulkan-Headers include>
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between  # noqa: E402
from area_settings import SETTINGS_CXX, setting  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r"""
/* SETTINGS */
#define VK_NO_PROTOTYPES   // (the device call below is the fixture's own)
#include <vulkan/vulkan.h>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
#include "claysong_env.h"

static VkDriverId driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY;
static struct { VkPhysicalDevice physical = nullptr; VkPhysicalDeviceProperties props{}; } dev;
static void logf(const char*, ...) {}
static int& row = mkwvk::test_settings().present_queue;   // (the Present queue row in the game's snapshot as the run started)
static void vkGetPhysicalDeviceProperties2(VkPhysicalDevice, VkPhysicalDeviceProperties2* p) {
    auto* d = static_cast<VkPhysicalDeviceDriverProperties*>(p->pNext);
    if (d) d->driverID = driver_id;
}
static uint32_t choose(const std::vector<VkQueueFamilyProperties>& families) {
    const uint32_t n = (uint32_t)families.size();
    /* CHOICE */
    return compute_family;
}
static int fails = 0;
static void expect(const char* what, uint32_t got, uint32_t want) {
    if (got != want) {
        std::printf("FAIL: %s: family %d, expected %d (-1: the replay's queue)\n", what, (int)got, (int)want);
        fails++;
    }
}
int main() {
    const VkQueueFlags gfx = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT;
    std::vector<VkQueueFamilyProperties> nvidia(3), no_compute(2);
    nvidia[0].queueFlags = gfx, nvidia[1].queueFlags = VK_QUEUE_TRANSFER_BIT,
    nvidia[2].queueFlags = VK_QUEUE_COMPUTE_BIT | VK_QUEUE_TRANSFER_BIT;   // (an NVIDIA GPU's: graphics, transfer, compute)
    no_compute[0].queueFlags = gfx, no_compute[1].queueFlags = VK_QUEUE_TRANSFER_BIT;
    const uint32_t none = UINT32_MAX;
    for (uint32_t version : {(621u << 22) | (14u << 14), (621u << 22) | (24u << 14), (630u << 22)}) {
        dev.props.driverVersion = version;
        driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY;
        row = 0;
        expect("NVIDIA, the row Off (its default)", choose(nvidia), none);
        row = 1;
        expect("NVIDIA, the row On", choose(nvidia), 2);
    }
    driver_id = VK_DRIVER_ID_AMD_PROPRIETARY;
    row = 0;
    expect("AMD, the row Off", choose(nvidia), none);
    row = 1;
    expect("AMD, the row On", choose(nvidia), 2);
    expect("no compute-only family, the row On", choose(no_compute), none);
    mkwvk::test_settings() = LsSettings{};   // (before the game's snapshot: all zero, Off)
    expect("no snapshot yet", choose(nvidia), none);
    if (fails) return 1;
    std::puts("PASS: the presents' own queue only when the Present queue row asks for it");
    return 0;
}
"""


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    p.add_argument("--headers", type=Path, required=True)
    a = p.parse_args()
    main_cpp = (ROOT / "gpu" / "vk" / "vk_main.cpp").read_text(encoding="utf-8")
    choice = between(main_cpp, "uint32_t compute_family = UINT32_MAX;", "    static const float priorities[2] = {1.0f, 1.0f};",
                     where="gpu/vk/vk_main.cpp create_device")
    # (the Windows branch, where there is one, on any host: the default it sets is what is checked)
    fixture = FIXTURE.replace("/* SETTINGS */", SETTINGS_CXX).replace("/* CHOICE */", choice.replace("#ifdef _WIN32", "#if 1"))
    with tempfile.TemporaryDirectory(prefix="present-queue-default-") as tmp:
        cpp, exe = Path(tmp) / "fixture.cpp", Path(tmp) / ("fixture.exe" if os.name == "nt" else "fixture")
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                        "-Wno-unused-parameter", "-Wno-missing-field-initializers", "-I" + str(a.headers), "-I" + str(ROOT / "gpu" / "vk" / "compat"),
                        str(cpp), "-o", str(exe)], check=True)
        run = subprocess.run([str(exe)], capture_output=True, text=True, timeout=20, cwd=tmp)
        sys.stdout.write(run.stdout)
        assert run.returncode == 0, "create_device's queue choice: the presents' own queue only when the Present queue row asks"
    assert "settings_start().present_queue" in choice and "getenv(" not in choice, \
        "create_device: the row as the game had it when the run started, no switch"
    assert "opts.present_queue" not in (ROOT / "gpu" / "vk" / "vk_main.cpp").read_text(encoding="utf-8"), \
        "vk_main.cpp: the row read from a copy of the renderer's, not the game's"
    decl = setting("present_queue")
    assert decl and decl.get("type") == "toggle" and not decl.get("default") and decl.get("restart") and \
        decl.get("presetExempt") and decl["place"]["tab"] == "debug", \
        "the Debug tab's Present queue row: Off or On, applied after a restart, the Quality preset left alone"
    arch = (ROOT / "docs" / "dev" / "reference" / "architecture.md").read_text(encoding="utf-8")
    rule = arch[arch.find("5. **A present waits on the queue it is made on.**"):]
    rule = " ".join(rule[:rule.find("\n6. ")].split())
    assert rule.startswith("5. ") and "Present queue row" in rule and "off by default on every PC" in rule, \
        "docs/dev/reference/architecture.md: frame generation's rule 5 names the Present queue row and its default"
    sw = (ROOT / "gpu" / "vk" / "switches.def").read_text(encoding="utf-8")
    assert "GONE(RX_VK_PRESENT_QUEUE," in sw and "SW(RX_VK_PRESENT_QUEUE," not in sw, \
        "gpu/vk/switches.def: RX_VK_PRESENT_QUEUE is gone (LONGSHOT_SET sets the row for a run)"
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    lost = between(replay, "[[noreturn]] void device_lost(const char* why) {", "\n}\n", where="gpu/vk/vk_replay.cpp")
    assert "dev.present_queue_supported ?" in lost and "Present queue" in lost and "replay_fatal(lost);" in lost, \
        "device_lost: the way back named while the presents are on their own queue"
    dlss = (ROOT / "gpu" / "vk" / "vk_dlss.cpp").read_text(encoding="utf-8")
    close = between(dlss, "void dlss_fg_close() {\n    // (not only where it is asked for now", "\n}\n", where="gpu/vk/vk_dlss.cpp")
    assert "_queue_mu" not in close and "wait_idle" not in close and "present_mu" not in close, \
        "dlss_fg_close: no queue's lock taken and no idle wait, which a present stuck on its queue would hold (test_dlss_fg_exit.py)"
    print("PASS: the presents on their own compute queue only with the Present queue row On")


if __name__ == "__main__":
    main()
