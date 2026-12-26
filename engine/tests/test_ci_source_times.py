"""scripts/ci_source_times.py: a restored cargo target folder sees unchanged files as unchanged, the generated shaders
(untracked: gen/shaders/ and the outputs its STAMP names) as well as the tracked files, so a release's warm build does
not compile again the crates whose build scripts watch them (game/crates/api's).

Runs the script in a made-up git tree (no game file): record, then every file written anew as a fresh checkout and
gen-shaders would, then apply; checks which files are dated back and which stay new.

python -I -B tests/test_ci_source_times.py
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci_source_times.py"
OLD = 946684800


def run(tree, *args):
    out = subprocess.run([sys.executable, "-I", str(SCRIPT), *args], cwd=tree, capture_output=True, text=True)
    assert out.returncode == 0, out.stderr
    return out.stdout


def write(tree, rel, text):
    p = Path(tree, rel)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


def main():
    if not shutil.which("git"):
        print("SKIP: no git")
        return 0
    with tempfile.TemporaryDirectory() as tree:
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-C", tree]
        subprocess.run(["git", "init", "-q", tree], check=True)
        write(tree, ".gitignore", "gen/\n*_spv.h\n")
        write(tree, "src/lib.rs", "pub fn a() {}\n")
        write(tree, "src/changed.rs", "pub fn b() {}\n")
        write(tree, "gpu/vk/shaders/blit.comp", "void main() {}\n")
        subprocess.run(git + ["add", "-A"], check=True)
        subprocess.run(git + ["commit", "-q", "-m", "t"], check=True)
        generated = {"gen/shaders/mods/fx.spv": "spv", "gpu/vk/shaders/blit_spv.h": "const int x;\n"}
        stamp = "glslang 1\n" + "".join("out  %s\n" % rel for rel in generated if not rel.startswith("gen/"))

        def gen_shaders(changed=None):
            for rel, text in generated.items():
                write(tree, rel, changed if rel == changed else text)
            write(tree, "gen/shaders/STAMP", stamp)

        gen_shaders()
        target = Path(tree, "target")
        target.mkdir()
        run(tree, "record", str(target))

        # (a fresh checkout and a new gen-shaders run: every file new; one tracked and one generated file changed)
        write(tree, "src/changed.rs", "pub fn c() {}\n")
        gen_shaders(changed="gen/shaders/mods/fx.spv")
        for rel in ["src/lib.rs", "gpu/vk/shaders/blit.comp"]:
            os.utime(Path(tree, rel))
        print(run(tree, "apply", str(target)).strip())

        def dated(rel):
            return Path(tree, rel).stat().st_mtime == OLD

        for rel in ["src/lib.rs", "gpu/vk/shaders/blit.comp", "gpu/vk/shaders/blit_spv.h", "gen/shaders/STAMP"]:
            assert dated(rel), "%s is unchanged but was left new: cargo compiles what watches it again" % rel
        for rel in ["src/changed.rs", "gen/shaders/mods/fx.spv"]:
            assert not dated(rel), "%s changed but was dated back: cargo would not compile it again" % rel

        # (a tree with no generated shaders: tracked files only, as before)
        shutil.rmtree(Path(tree, "gen"))
        Path(tree, "gpu/vk/shaders/blit_spv.h").unlink()
        run(tree, "record", str(target))
        run(tree, "apply", str(target))
    print("ci_source_times: generated shaders recorded and dated like tracked files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
