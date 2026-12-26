"""For the checks that read the Insert menu's renderer side by its text (#1633, #2434 f): gpu/vk/vk_menu.cpp and its modules
(gpu/vk/menu/*.cpp, menu_module.h). The menu's rows are not there any more: every setting is declared by its area mod
(game/mods/<area>/mod.toml, read with tests/area_settings.py) and drawn by the menu system mod; the renderer's modules
are its appliers, presses and locks. Standard library only.

    sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
    from menu_model_fixture import menu_sources, output_engine

menu_sources(root): vk_menu.cpp's text, menu_module.h's and every module's (gpu/vk/menu/*.cpp), for a check that
looks for an applier, a tx_ text or a lock by its text.
output_engine(root, end): gpu/vk/menu/output.cpp's output engine, for a check that compiles part of it.
unbroken(text): text without vk_menu.cpp's breaks out of its anonymous namespace.
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _vk(root):
    return Path(root or ROOT) / "gpu" / "vk"


def menu_sources(root=None):
    vk = _vk(root)
    return "\n".join(p.read_text(encoding="utf-8") for p in [vk / "vk_menu.cpp", vk / "menu_module.h"] +
                     sorted((vk / "menu").glob("*.cpp")))


def output_engine(root=None, end=None):
    """The output engine, for a check that compiles part of it (#1633): struct Out and kGameOutput (gpu/vk/menu/output.h), the display_modes alias, then gpu/vk/menu/output.cpp's
    engine from the Output resolution's choices up to end (a marker of output.cpp; by default the engine's end, before
    game_size)"""
    vk = _vk(root)
    header = (vk / "menu" / "output.h").read_text(encoding="utf-8")
    at = header.index("struct Out {")
    types = header[at:header.index("\n", header.index("inline constexpr Out kGameOutput", at)) + 1]
    src = (vk / "menu" / "output.cpp").read_text(encoding="utf-8")
    start = src.index("// The Output resolution's choices:")
    stop = src.index(end or "void game_size(", start)
    # (picture_for's default, which output.h's declaration carries, on its definition as vk_menu.cpp had it)
    engine = src[start:stop].replace("Out picture_for(int v, bool* native) {", "Out picture_for(int v, bool* native = nullptr) {")
    return types.replace("inline constexpr", "constexpr") + "namespace dm = display_modes;\n" + engine


def unbroken(text):
    """text without vk_menu.cpp's breaks out of its anonymous namespace (#1633: what modules ask the renderer, outside it):
    for a span a check compiles that crosses one"""
    return text.replace('} // namespace   // (#1633: asked by the modules too, menu_module.h\'s "what modules ask the renderer")\n', "").replace('namespace {   // (#1633: the anonymous namespace again, after what the modules ask)\n', "")
