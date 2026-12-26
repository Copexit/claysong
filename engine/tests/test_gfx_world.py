"""The mods' world layer in the renderer (claysong/gfx's gfx.world; the Modding API spec's 10.1 and 10.2;
docs/modding/world.md, and ui.md's World drawn in the scene), game-free:

  - the game side's list as the renderer's primitives (gpu/vk/world_list.h, tests/world_list_test.cpp, against
    game/game.h's GameWorldDraw as the game side's Rust lays it out): a box its 12 edges, a circle its 48 segments on
    the ground, a billboard's text, square or image (copied once, kept by its id while lists name it), the distances and
    colours, bad numbers left out, the caps;
  - the game side's models as the renderer's (gpu/vk/world_models.h, tests/world_models_test.cpp, against game/game.h's
    GameWorldModel and GameModelMesh as the game side's Rust lays them out): each mesh copied once by its id and checked
    (an index, a part, a texture or a vertex out of range refused), kept while lists name it, the caps;
  - the renderer's math (gpu/vk/world_layer.h, tests/world_layer_test.cpp): projection with the jitter taken out, near
    clipping, lines as wide on the screen near as far, billboards facing the camera and scaled by distance (or in pixels),
    the distance fade, the depth test and its modes, text layout, the list made into quads grouped by texture, World
    roots' labels in the scene and their atlas;
  - the wiring, in the source: the world layer drawn when the gameplay upscale's picture is written, before the screen
    effects after it, on every path that writes the picture; the scene camera kept for it; nothing of it with no list
    (one relaxed load: world_layer_any; the poll one call of version 55's game_world_draws and a generation compared);
    the game side's list copied at once; no wait on the GPU in it; World roots with occlude "depth" drawn in the scene
    from the overlays' atlas, as UI publishes them; the shaders' headers made from their sources;
    its switch's row; has("gfx.world") true on the game side and a World root's permission gfx.world; the models drawn
    first in the same place, with their own pipeline and depth (shaders/model.vert, model.frag), from version 56's
    game_world_models, and has("gfx.model") true.

python -I -B tests/test_gfx_world.py [--cxx g++] [--glslang glslangValidator]
"""
import argparse
import hashlib
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from vk_host_members import api_version, host_members, host_sets, host_table, in_order  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


class Checks:
    def __init__(self):
        self.failures = []

    def true(self, what, ok, detail=""):
        if not ok:
            self.failures.append(what + ("\n    " + str(detail)[:1500] if detail else ""))

    def eq(self, what, got, want):
        self.true(what, got == want, "got %r, want %r" % (got, want))


def check_fixture(cxx, tmp, c, name, what):
    exe = tmp / name
    r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests" / (name + ".cpp")), "-o",
                        str(exe)], capture_output=True, text=True, timeout=180)
    if r.returncode:
        c.true("%s: tests/%s.cpp compiles" % (what, name), False, r.stdout + r.stderr)
        return
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
    c.true("%s: tests/%s.cpp passes" % (what, name), r.returncode == 0, r.stdout + r.stderr)


def check_headers(glslang, tmp, c):
    """Each world layer shader header made from its source as it is; with glslang, its source compiled now"""
    vk = ROOT / "gpu/vk/shaders"
    for src, header, vn in (("world.vert", "world_vert_spv.h", "WORLD_VERT_SPV"), ("world.frag", "world_frag_spv.h", "WORLD_FRAG_SPV"),
                            ("model.vert", "model_vert_spv.h", "MODEL_VERT_SPV"), ("model.frag", "model_frag_spv.h", "MODEL_FRAG_SPV")):
        digest = hashlib.sha256((vk / src).read_bytes()).hexdigest()
        first = (vk / header).read_text(encoding="utf-8").splitlines()[0]
        c.true("shaders: %s is made from %s as it is" % (header, src), digest in first, first)
        if not glslang:
            continue
        out = tmp / header
        subprocess.run([glslang, "-V", "--target-env", "vulkan1.2", "--vn", vn, "-o", str(out), str(vk / src)], check=True,
                       capture_output=True)
        want = "".join((vk / header).read_text(encoding="utf-8").splitlines(True)[1:])
        c.true("shaders: %s is %s compiled now" % (header, src), out.read_text(encoding="utf-8") == want)


def check_wiring(c):
    vk = ROOT / "gpu/vk"
    ui = (vk / "vk_ui.cpp").read_text(encoding="utf-8")
    c.true("renderer: UI's World roots of occlude \"depth\" go to the world layer as labels (vk_ui.cpp)",
           "world_labels_publish(scene_out.data()" in ui and "world_labels_publish(nullptr, 0, 0)" in ui)
    draw = (vk / "vk_draw.cpp").read_text(encoding="utf-8")
    written = block(draw, "static void finish_upscale_picture(VkCommandBuffer cmd, Texture* picture, uint32_t level, bool mods = true) {")
    c.true("renderer: the world layer is drawn on the upscale's picture before the effects after it, then frame "
           "generation's copy", written.index("world_layer_run(cmd, picture)") < written.index("fx_run(cmd, MKWVK_FX_AFTER_UPSCALE")
           < written.index("framegen_hud_before"), written)
    c.true("renderer: world_layer_any() asked first there (one relaxed load)", "world_layer_any() && world_layer_run(" in written,
           written)
    picture = block(draw, "static Texture* upscale_picture(")
    c.true("renderer: the upscale's picture is looked for with a world layer to draw",
           "!framegen_hud_wanted() && !fx_any() && !world_layer_any()" in picture, picture[:400])
    c.true("renderer: the stub's path too (the mods' parts where its format takes them)",
           "finish_upscale_picture(cmd, stub_picture, 0, temporal_colour_pair(stub_picture->format, stub_picture->format))" in draw)
    layer = (vk / "vk_world_layer.cpp").read_text(encoding="utf-8")
    run = block(layer, "bool world_layer_run(VkCommandBuffer cmd, Texture* picture) {")
    c.true("renderer: world_layer_run returns on one relaxed load with nothing to draw",
           run[run.index("{") + 1:].lstrip().startswith("if (!any_on.load(std::memory_order_relaxed)) return false;"), run[:200])
    for wait in ("vkWaitForFences", "vkWaitSemaphores", "vkQueueWaitIdle", "vkDeviceWaitIdle", "vk_timeline_wait"):
        c.true("renderer: the world layer never waits on the GPU (%s)" % wait, wait not in layer)
    poll = block(layer, "void world_layer_poll() {")
    c.true("renderer: the poll asks for game_world_draws", "if (!host || !host->game_world_draws) return;" in poll, poll)
    c.true("renderer: while no list with a shape was ever taken (nor a labels' atlas made), the poll compares a generation "
           "before its lock", poll.index("if (gen == seen_gen.load(std::memory_order_relaxed)) return;") <
           poll.index("std::lock_guard"), poll)
    c.true("renderer: the game side's list is copied at once, and only when its generation moved",
           "if (!g || (s.held && gen == s.have)) return;" in poll and "world_list::make(g, ++s.serial, s.store, s.list);" in poll,
           poll)
    c.true("renderer: stream_copy for the quads and the uploads (the recording's stream, flushed with it)",
           "stream_copy(s.quads.data()" in run and "stream_copy(pixels, bytes)" in layer)
    c.true("renderer: the scene's camera from the temporal chain", "temporal_world_scene(sc)" in run)
    replay = (vk / "vk_replay.cpp").read_text(encoding="utf-8")
    present = block(replay, "void do_present(const nvn_tex* t, const int crop[4]")
    c.true("renderer: polled once a present, beside the effects", present.index("fx_poll();") < present.index("world_layer_poll();"),
           present[:600])
    temporal = (vk / "vk_temporal.cpp").read_text(encoding="utf-8")
    note = block(temporal, "void temporal_note_scene_draw(")
    c.true("renderer: the scene's camera is kept for the world layer with no engine", "!world_layer_any()" in note)
    scene = block(temporal, "bool temporal_world_scene(TemporalScene& out) {")
    c.true("renderer: temporal_world_scene is one load without a layer, and refuses a destroyed depth",
           scene[scene.index("{") + 1:].lstrip().startswith("if (!world_layer_any()) return false;") and
           "c.depth_gen != texture_destroy_generation()" in scene, scene)
    # (the world layer draws on the picture after an upscaler took the frame's camera: it reads one no upscaler takes)
    read = re.search(r"const Camera& c = s\.(\w+);", scene)
    taken = set(re.findall(r"\bs\.(\w+)\.valid = false", temporal))
    c.true("renderer: temporal_world_scene reads a camera no upscaler takes before the world layer draws (%s; taken: %s)"
           % (read.group(1) if read else "?", ", ".join(sorted(taken))), read is not None and read.group(1) not in taken, scene)
    c.true("renderer: that camera is the frame's scene camera, kept as temporal_note_scene_draw takes it",
           read is not None and re.search(r"\bs\.%s = k;" % read.group(1), note) is not None, note)
    vert = (vk / "shaders/world.vert").read_text(encoding="utf-8")
    frag = (vk / "shaders/world.frag").read_text(encoding="utf-8")
    c.true("shaders: the near plane, the bias and the fade's third as world_layer.h's",
           "const float kNear = 0.05;" in vert and "return 0.05 + 0.004 * dist;" in frag and "1.0 / 3.0" in frag)
    rows = (vk / "switches.def").read_text(encoding="utf-8")
    c.true("switches: RX_VK_WORLD has a row", "SW(RX_VK_WORLD, " in rows)
    api = (vk / "vk_api.h").read_text(encoding="utf-8")
    # (later versions' members after them: tests/vk_host_members.py)
    world = ["game_post_report", "game_world_draws", "game_world_models"]
    c.true("vk_api.h: version 55's two functions, then 56's, together in MkwVkHost, after version 54's",
           in_order(host_members(api), ["game_texture_replacement_free"] + world))
    c.true("vk_api.h: MKWVK_API_VERSION 56 or later", api_version(api) >= 56)
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    c.true("host/rx_backend.c: vk_host sets them to the game side's functions",
           not host_sets(host_table(backend), [(m, m) for m in world]), host_sets(host_table(backend), [(m, m) for m in world]))
    # the models
    c.true("renderer: the models are taken with the shapes' list, from game_world_models",
           "world_models::make(host->game_world_models ? host->game_world_models() : nullptr, s.mstore, s.mlist);"
           in poll and poll.index("world_list::make(g, ++s.serial") < poll.index("world_models::make("), poll)
    c.true("renderer: the models are drawn first, their own pass, then the shapes and labels over them",
           run.index("draw_models(s, cmd, picture, target, depth_view, pc)") < run.index("vkCmdBeginRendering(cmd, &ri);"), run)
    models = block(layer, "bool draw_models(")
    c.true("renderer: the opaque and masked parts first, then the blended ones, one depth image cleared each frame",
           "items[p.alpha == GAME_MODEL_BLEND ? 1 : 0]" in models and "da.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR" in models, models[:400])
    up = block(layer, "bool upload_meshes(")
    c.true("renderer: a mesh uploaded once through the recording's stream, its copies let go once up",
           "stream_copy(m.vertices.data(), vbytes)" in up and "std::vector<float>().swap(m.vertices)" in up, up[:400])
    mvert = (vk / "shaders/model.vert").read_text(encoding="utf-8")
    mfrag = (vk / "shaders/model.frag").read_text(encoding="utf-8")
    c.true("shaders: the models' near plane, bias and fade's third as the shapes'",
           "const float kNear = 0.05;" in mvert and "return 0.05 + 0.004 * dist;" in mfrag and "1.0 / 3.0" in mfrag)
    c.true("game side: the renderer is said to draw the models (has(\"gfx.model\") true)", "models: true" in
           (ROOT / "game/crates/longshot-game/src/hosts.rs").read_text(encoding="utf-8"))
    # World roots drawn in the scene (occlude "depth")
    publish = block(layer, "void world_labels_publish(")
    c.true("renderer: publishing no label with none published is one relaxed load",
           publish[publish.index("{") + 1:].lstrip().startswith(
               "if (!n && !(any_on.load(std::memory_order_relaxed) & kAnyLabels)) return;"), publish[:300])
    c.true("renderer: the labels are drawn after the shapes, from the atlas, in the same pass",
           run.index("draw(quads, *t, g.first, g.count);") < run.index("draw(label_quads, s.atlas, 0,") <
           run.index("vkCmdEndRendering(cmd);"))
    paint = (vk / "vk_paint.cpp").read_text(encoding="utf-8")
    rec = block(paint, "void record_to(VkCommandBuffer cmd, VkImage image, VkImageView view, uint32_t w, uint32_t h, int mode) {")
    c.true("overlays: the labels' list is drawn after the frame's textures are up and before the window's pass",
           rec.index("textures_ok &= upload(cmd, *t);") < rec.index("draw_offscreen(cmd, off, plain);") <
           rec.index("draw(cmd, frame, w, h, pipeline_format, colours);"), rec[-1500:])
    c.true("overlays: twice the painter's vertex buffers (a frame may draw twice)", "constexpr int kRing = 2 * (kPresentSlotsMax + 1);" in paint)
    frag_ok = "min(s.rgb / s.a, vec3(1.0))" in frag and "(v_flags & 128u) == 0u" in frag
    c.true("shaders: a label's texel unmultiplied, made linear unless the atlas is sRGB (world_layer.h label_texel)", frag_ok)
    # the game side
    hosts = (ROOT / "game/crates/longshot-game/src/hosts.rs").read_text(encoding="utf-8")
    c.true("game side: the renderer is said to draw the world layer (has(\"gfx.world\") true)",
           re.search(r"Drawn \{[^}]*\bworld: true\b[^}]*\}", hosts) is not None)
    ui = (ROOT / "game/crates/api/src/services/ui.rs").read_text(encoding="utf-8")
    runtime = (ROOT / "game/modapi/ui/runtime.js").read_text(encoding="utf-8")
    # (UI's service holds the schema's permissions by their bindings' enum: gfx.world is Permission::GfxWorld)
    c.true("game side: a World root's permission is gfx.world, in UI's service and in claysong/ui's mount()",
           'world: self.holds_p(id, Permission::GfxWorld),' in ui and 'world: "gfx.world" }' in runtime)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    p.add_argument("--glslang", default=None, help="glslangValidator (default: on the PATH, else the headers' compile is skipped)")
    a = p.parse_args()
    cxx = shutil.which(a.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + a.cxx)
    glslang = a.glslang or shutil.which("glslangValidator") or shutil.which("glslang")
    c = Checks()
    with tempfile.TemporaryDirectory(prefix="gfx-world-") as tmp:
        tmp = Path(tmp)
        check_fixture(cxx, tmp, c, "world_list_test", "list")
        check_fixture(cxx, tmp, c, "world_models_test", "models")
        check_fixture(cxx, tmp, c, "world_layer_test", "math")
        check_headers(glslang, tmp, c)
    check_wiring(c)
    if c.failures:
        print("FAIL: " + "\n".join(c.failures))
        sys.exit(1)
    print("PASS: the world layer (the game side's list as primitives, the math, the renderer's wiring)")


if __name__ == "__main__":
    main()
