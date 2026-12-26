"""scripts/perf.py on Android profiles: the main thread in wait_rec_seq and
any thread in a libc syscall stub are blocked, not running; --maps takes archived libraries by module (mod=path); the
sweep spacing is measured.

python -I -B tests/test_perf_waits_maps.py
"""
import os
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from profiling import samples, symbols  # noqa: E402


def main():
    # (a) the recordings' timeline wait, under the driver's vkWaitSemaphores, is a wait
    assert symbols.waiting("libvulkan.so", ["libvulkan.so", "libclaysong_vk:mkwvk::wait_rec_seq(unsigned long, unsigned long, int*)"])
    assert not symbols.waiting("libvulkan.so", ["libvulkan.so", "libclaysong_vk:mkwvk::draw(int)"])
    # (b) a libc syscall stub leaf is blocked whatever called it; libc's memcpy stays running
    draw = ["libc.so", "libclaysong_vk:mkwvk::draw(int)"]
    assert symbols.waiting("libc.so", draw, "libc.so+df120")
    assert symbols.waiting("libc.so", draw, "libc.so+a57e4")
    assert not symbols.waiting("libc.so", draw, "libc.so+4f000")
    assert not symbols.waiting("libc.so", draw)
    n = symbols.Names(maps={"libclaysong_vk.so": ([0], ["mkwvk::draw(int)"])})
    assert not n.stack("libc.so+df120;libclaysong_vk.so+10")[0] and n.stack("libc.so+4f000;libclaysong_vk.so+10")[0]
    # (c) an archived library named by the module of the samples
    nm = shutil.which("nm")
    if nm:
        with tempfile.TemporaryDirectory() as t:
            arch = os.path.join(t, "libclaysong_vk_beta2.so")
            shutil.copy(sys.executable if os.path.isfile(sys.executable) else nm, arch)
            m = symbols.load_symbols("libclaysong_vk.so=" + arch)
            assert list(m) == ["libclaysong_vk.so"], list(m)
            assert list(symbols.load_symbols(arch)) == ["libclaysong_vk_beta2.so"]
    # (d) the sweeps' spacing: median and p90 in ms
    ns = [0]
    for g in [3, 3, 3, 4, 3, 3, 3, 3, 3, 10]:
        ns.append(ns[-1] + g * 1000000)
    med, p90 = samples.spacing(ns)
    assert med == 3.0 and 4.0 <= p90 <= 10.0, (med, p90)
    assert samples.spacing([0, 1]) is None
    print("ok")


if __name__ == "__main__":
    main()
