"""(the cloth kernels' tests' helper) Where the kernels are, and whether this CPU runs x86-64-v2 code.

KDIR: game/crates/cloth/kernels, the kernels' C++ (kernels/cloth_*.cpp, their headers and the shared cloth_common.hpp and
cloth_wlane.hpp), which game/crates/cloth's build.rs compiles into the game's Rust. supports_x86_64_v2(cxx, folder):
probes CPUID in a baseline executable (a compiler that takes -march does not say the CPU runs it).
"""
import os
import subprocess
from pathlib import Path

KDIR = Path(__file__).resolve().parents[1] / "game" / "crates" / "cloth" / "kernels"


def supports_x86_64_v2(cxx, tmp):
    """Probe CPUID in a baseline executable; a compiler accepting -march does not imply CPU support."""
    source = Path(tmp) / "cloth_cpu.cpp"
    exe = Path(tmp) / ("cloth_cpu.exe" if os.name == "nt" else "cloth_cpu")
    source.write_text('''#include <cpuid.h>
int main() {
    unsigned a, b, c, d;
    const unsigned need = (1u<<0)|(1u<<9)|(1u<<13)|(1u<<19)|(1u<<20)|(1u<<23);
    if (!__get_cpuid(1, &a, &b, &c, &d) || (c & need) != need) return 1;
    if (!__get_cpuid(0x80000001u, &a, &b, &c, &d) || !(c & 1)) return 1;
    return 0;
}
''', encoding="utf-8")
    built = subprocess.run(cxx + ["-march=x86-64", str(source), "-o", str(exe)], capture_output=True)
    return built.returncode == 0 and subprocess.run([str(exe)], capture_output=True).returncode == 0
