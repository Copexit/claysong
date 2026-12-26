"""Fullscreen monitor identity/menu regression fixture; no game or display server needed.

Compiles actual menu refresh/selection functions and the shared identity helper. Run only when
test compilation is authorized: python -I -B tests/test_fullscreen_monitor_menu.py --cxx clang++
"""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from srccut import block
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402


PREFIX = r'''
#include "monitor_choice.h"
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
using namespace mkwvk;
#define CHECK(x) do { if (!(x)) { fprintf(stderr,"FAIL %d: %s\n",__LINE__,#x); exit(1); } } while (0)
namespace i18n { static const char* tr(const char* text) { return text; } }
struct MkwVkMonitor { char id[512],name[256]; int width,height,flags; };
struct Host {
    int (*monitor_count)();
    int (*monitor_info)(int,MkwVkMonitor*);
    void (*monitor_select)(const char*);
};
static Host *host;
std::vector<monitor_choice::Choice> fullscreen_monitors;
int monitor_pick=0;
std::string monitor_want,monitor_saved_name;
bool monitor_missing=false;
bool menu_refresh=false;
// (what the display module asks the renderer, vk_menu.cpp's: a redraw)
void menu_redraw() { menu_refresh=true; }

'''

FIXTURE = r'''
// (the game's snapshot's fullscreen_monitor_id after the player chose one: the display module's applier, as
// MENU_SETTINGS(display) has it)
void applied(const char* chosen) {
    const std::string id = monitor_choice::id_key(chosen);
    if (id != monitor_want && can_monitors()) {
        monitor_want = id;
        if (id.empty()) monitor_saved_name.clear();
        host->monitor_select(monitor_want.c_str());
        refresh_monitors();
    }
}
static std::vector<MkwVkMonitor> connected;
static std::string requested;
static int count() { return (int)connected.size(); }
static int info(int index,MkwVkMonitor* out) {
    if (index<0 || index>=(int)connected.size()) return 0;
    *out=connected[index]; return 1;
}
static void select_monitor(const char* id) { requested=id; }
static MkwVkMonitor monitor(const char* id,const char* name,int flags=0) {
    MkwVkMonitor m{};
    snprintf(m.id,sizeof m.id,"%s",id); snprintf(m.name,sizeof m.name,"%s",name);
    m.width=2560; m.height=1440; m.flags=flags; return m;
}
int main() {
    Host h{count,info,select_monitor}; host=&h;
    connected={monitor("display:A","Panel",1),monitor("display:B","Panel")};
    monitor_want="display:B"; refresh_monitors();
    CHECK(monitor_pick==2 && !monitor_missing && monitor_saved_name=="Panel");
    CHECK(monitor_choice::current_id(fullscreen_monitors)=="display:A");
    std::reverse(connected.begin(),connected.end()); refresh_monitors();
    CHECK(monitor_pick==1 && monitor_want=="display:B");
    connected.erase(connected.begin()); refresh_monitors();
    CHECK(monitor_missing && monitor_pick==2);
    CHECK(monitor_want=="display:B" && monitor_saved_name=="Panel");   // unavailable selection stays intact
    connected.push_back(monitor("display:B","Panel")); refresh_monitors();
    CHECK(!monitor_missing && monitor_pick==2);
    applied(""); CHECK(requested.empty() && monitor_want.empty());
    CHECK(monitor_saved_name.empty() && monitor_pick==0);
    applied("display:A"); CHECK(requested=="display:A" && monitor_want=="display:A");
    connected.clear(); refresh_monitors(); CHECK(monitor_missing && monitor_want=="display:A");
    host=nullptr; applied("display:B"); CHECK(monitor_want=="display:A");
    CHECK(monitor_choice::id_key("display:A\r\n")=="display:A");
    CHECK(monitor_choice::id_key("bad\nidentity").empty());
    CHECK(monitor_choice::id_key(std::string(512,'x').c_str()).empty());
    std::vector<monitor_choice::Choice> duplicate={{"same","A"},{"same","B"}};
    CHECK(monitor_choice::pick(duplicate,"same")==3);
    CHECK(monitor_choice::pick(duplicate,"")==0);
    puts("fullscreen monitor menu fixture: passed");
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="clang++")
    args = p.parse_args()
    # (vk_menu.cpp and its modules, #1633: output_name_key, the device names' cleaning, is gpu/vk/menu/audio.cpp's)
    menu = menu_sources(ROOT)
    display = (ROOT / "gpu/vk/menu/display.cpp").read_text(encoding="utf-8")
    funcs = ["bool can_monitors() {", "std::string output_name_key(const char* text)", "void refresh_monitors() {"]
    source = PREFIX + "\n".join(block(menu, name) for name in funcs) + FIXTURE
    # (the monitor's id and name lines are the game's, written from this PC's lists in the capabilities (service.rs
    # options_lines); the renderer reads the id from the game's snapshot at the start, never writes a line)
    service = (ROOT / "game/crates/api/src/settings/service.rs").read_text(encoding="utf-8")
    lines = service[service.index("fn options_lines("):]
    lines = lines[lines.index("Codec::Monitor | Codec::Device => {"):]
    lines = lines[:lines.index("\n        }\n")]
    assert "device_keys(n.codec)" in lines and "caps.monitor_ids(), caps.monitors()" in lines, "the game writes the monitor lines"
    init = block(menu, "void menu_init() {")
    assert "monitor_want = monitor_choice::id_key(now.fullscreen_monitor_id);" in init, "the start's monitor from the snapshot"
    assert '"fullscreen_monitor_id"' not in menu and '"fullscreen_monitor_name"' not in menu, "the renderer writes no monitor line"
    follow = block(menu, "void outputs_follow_screen()")
    assert "previous_monitor == current_monitor" in follow  # equal-sized different monitors refresh modes
    # (#2434: the game owns the row: system/graphics declares it, Auto then the monitors, saved as the monitor's id and name
    # lines; a change the game makes is selected once in menu_settings_apply)
    monitor = setting("fullscreen_monitor")
    assert monitor and monitor.get("codec") == "monitor" and monitor.get("choicesFrom") == "monitors", monitor
    assert monitor.get("options") == ["Auto"] and "renderer" in monitor.get("abi", []), monitor
    store = (ROOT / "game/crates/longshot-game/src/options_store.rs").read_text(encoding="utf-8")
    assert 'Codec::Monitor => Some(("fullscreen_monitor_id", Some("fullscreen_monitor_name"))),' in store
    apply = block(display, "MENU_SETTINGS(display,")
    assert "monitor_choice::id_key(now.fullscreen_monitor_id)" in apply and "host->monitor_select(monitor_want.c_str());" in apply
    with tempfile.TemporaryDirectory(prefix="fullscreen-monitor-menu-") as tmp:
        src = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / ("fixture.exe" if sys.platform == "win32" else "fixture")
        src.write_text(source, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-Wall", "-Wextra", "-I", str(ROOT / "gpu/vk"),
                        str(src), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
