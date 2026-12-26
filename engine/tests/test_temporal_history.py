"""Compile real reprojection math and both upscalers' history decisions and reset sinks (DLSS, FSR 4, XeSS and FSR 3.1);
no SDK or GPU. A camera cut (vk_temporal.cpp temporal_camera_cut, gpu/vk/dlss_math.h camera_cut) starts them all again
with no motion, and with RX_VK_DLSS_CUT=0 none; fg_inputs, the chain's motion for FSR 3.1's frame interpolation with no
engine drawing, asks the same test."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def decision(text, signature):
    text = text[text.index(signature):]
    return text[re.search(r"\b(?:const )?bool reset =", text).start():
                text.index("    pc.jitter[0]")]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", type=Path, default=ROOT)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    chain = (a.source / "gpu/vk/vk_temporal.cpp").read_text(encoding="utf-8")
    dlss = (a.source / "gpu/vk/vk_dlss.cpp").read_text(encoding="utf-8")
    fsr4 = (a.source / "gpu/vk/vk_fsr4.cpp").read_text(encoding="utf-8")
    xess = (a.source / "gpu/vk/vk_xess.cpp").read_text(encoding="utf-8")
    fsr = (a.source / "gpu/vk/vk_fsr3_inputs.cpp").read_text(encoding="utf-8")
    fixture = (ROOT / "tests/temporal_history_test.cpp").read_text(encoding="utf-8")
    assert "engine.e->evaluate(cmd, f)" in chain, "the shared frame must reach the selected engine"
    # (claysong) the camera-cut test: one function, its switch, and every place that makes the camera's motion asks it
    # (draw_engine and FSR 3.1's prepare through the compiled fragments below; fg_inputs here)
    def body(text, signature):
        start = text.index(signature)
        return text[start:text.index("\n}\n", start)]
    cut = body(chain, "bool temporal_camera_cut(")
    assert 'env_switch("RX_VK_DLSS_CUT") != 0' in cut and "dlss_math::camera_cut(reproject, projection" in cut, \
        "temporal_camera_cut must be dlss_math::camera_cut unless RX_VK_DLSS_CUT=0"
    assert "!temporal_camera_cut(pc.reproject, cam.projection)" in body(chain, "void fg_inputs("), \
        "fg_inputs' motion for FSR 3.1's frame interpolation must stop at a camera cut"
    chain_sink = re.search(r"f\.reset = [^;]+;", chain).group()
    dlss_sink = re.search(r"ep\.InReset = [^;]+;", dlss).group()
    fsr4_sink = re.search(r"d\.reset = [^;]+;", fsr4).group()
    xess_sink = re.search(r"p\.resetHistory = [^;]+;", xess).group()
    fsr_sink = re.search(r"f\.reset = [^;]+;", fsr).group()
    for tag, value in [("/* CHAIN_POLICY */", decision(chain, "bool draw_engine(")),
                       ("/* FSR_POLICY */", decision(fsr, "bool prepare(")),
                       ("/* CHAIN_SINK */", chain_sink), ("/* DLSS_SINK */", dlss_sink),
                       ("/* FSR4_SINK */", fsr4_sink), ("/* XESS_SINK */", xess_sink), ("/* FSR_SINK */", fsr_sink)]:
        fixture = fixture.replace(tag, value)
    with tempfile.TemporaryDirectory(prefix="temporal-history-") as folder:
        cpp, exe = Path(folder) / "fixture.cpp", Path(folder) / "fixture.exe"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", "-pthread",
                        "-I" + str(a.source), str(cpp), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True, timeout=30)


if __name__ == "__main__":
    main()
