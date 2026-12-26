"""Game-free checks of recomplauncher.json, RecompLauncher's profile of Claysong: it parses, every settings key is a row of
the in-game menu, and its steps are longshot-builder's: the release's one program, Longshot.exe or Claysong, builds the
version folder's game folder builds/default for the profile {config}/Claysong (build --game ... --profile ...
--output recomplauncher, RecompLauncher's progress and error lines: the profile's profile.json, then the build) and is what
players start (play.rs, with the same --profile: the fast check, the folder updated when needed, then the game), the game
reads the player's .nup where it is, and the saves are the save folders.
That longshot-builder takes the step's command line, every tick at once, and plays by the names start runs, is
builder/crates/longshot-builder's recomplauncher_s_build_step_is_a_command_line_it_takes.

Run with: python -I tests/test_recomplauncher_json.py
"""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class RecompLauncherJsonTests(unittest.TestCase):
    def test_settings_are_menu_rows(self):
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["format"], 1)
        # (#2434 f: every row of the menu is a mod's declaration, its key the setting's id)
        import sys
        sys.path.insert(0, str(ROOT / "scripts"))
        from devtools import mod_manifest
        decls = {}
        for folder in mod_manifest.folders(ROOT / "game" / "mods"):
            for s in mod_manifest.read(folder).get("settings", []):
                decls[s["id"]] = s
        keys = {key for setting in manifest["settings"] for choice in setting["choices"] for key in choice["set"]}
        self.assertTrue(keys)
        self.assertEqual(keys - set(decls), set())
        # (each value one its setting takes, as the old files' lines have it: a choice's index, a toggle's 0 or 1, a
        # slider's number in its range, a size as WxH; and each default the setting's own)
        def check(key, text):
            d = decls[key]
            if d.get("codec") == "size":
                self.assertRegex(text, r"^\d+x\d+$", key)
                return
            n = int(text)
            kind = d["type"]
            if kind == "toggle":
                self.assertIn(n, (0, 1), key)
            elif kind == "choice" and "choicesFrom" not in d:
                self.assertIn(n, range(len(d["options"])), key)
            elif kind == "slider":
                self.assertTrue(d["min"] <= n <= d["max"], key)
        for setting in manifest["settings"]:
            for choice in setting["choices"]:
                for key, text in choice["set"].items():
                    check(key, text)
            for key, text in setting.get("defaults", {}).items():
                self.assertIn(key, decls, setting["id"])
                if decls[key].get("codec") != "size":
                    self.assertEqual(int(text), int(decls[key].get("default", 0)), key)
        # (Compile shaders is the build's, never a setting: prepare's --compile-shaders, its option ticked or not)
        self.assertNotIn("compile_shaders", keys)
        prepare = manifest["prepare"]
        self.assertEqual(prepare["args"][-2:], ["--compile-shaders", "most"])
        shaders = [o for o in prepare["options"] if o["args"][0] == "--compile-shaders"]
        self.assertEqual([(o["args"], o["default"]) for o in shaders], [(["--compile-shaders", "all"], False)])

    def test_settings_are_written_where_the_game_reads_them(self):
        # (#2822 review B17: RecompLauncher edits ini and TOML line by line, a key's table the text before its first `/`,
        # never quoted; settings.toml's tables are mod ids, `["system/graphics"]`, which it cannot address. So it writes
        # its own file of the old lines in the profile's settings folder, launcher.ini, which the game reads over
        # settings.toml at each start, the lines it changed since: settings_now.rs read_launcher)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["config"], [{"id": "main", "format": "ini",
                                               "file": [{"path": "{config}/Claysong/settings/launcher.ini"}]}])
        self.assertTrue(all(s.get("in", "main") == "main" for s in manifest["settings"]))
        crate = (ROOT / "builder" / "crates" / "launcher-profile" / "src" / "lib.rs").read_text(encoding="utf-8")
        self.assertIn('SETTINGS_LAUNCHER: &str = "launcher.ini"', crate)
        game = ROOT / "game" / "crates" / "longshot-game" / "src"
        self.assertIn('LAUNCHER_FILE: &str = "launcher.ini"', (game / "settings_file.rs").read_text(encoding="utf-8"))
        self.assertIn("doc.read_launcher();", (game / "settings_now.rs").read_text(encoding="utf-8"))
        # (the folder is there before the first start: build --profile makes it)
        play = (ROOT / "builder" / "crates" / "longshot-builder" / "src" / "play.rs").read_text(encoding="utf-8")
        self.assertIn('create_dir_all(dir.join("settings"))', play)

    def test_builds_into_the_launchers_game_folder(self):
        # (RecompLauncher issue 215: without --out the build went to ~/Games/Claysong, not the drive the player
        # installed to. The install folder is the version folder (build_driver::play): the program and the game folder
        # builds/default it plays, beside it. The profile is {config}/Claysong (on Windows %APPDATA%\Claysong, where the
        # game kept its saves before): the game keeps its saves in its saves/ and its settings in its
        # settings/settings.toml (LONGSHOT_PROFILE, host/claysong_profile.h).)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        prepare = manifest["prepare"]["args"]
        self.assertEqual(prepare[prepare.index("--profile") + 1], "{config}/Claysong")
        self.assertNotIn("--out", prepare)
        out, profile = "{install}/builds/default", "{config}/Claysong"
        play = (ROOT / "builder" / "crates" / "build-driver" / "src" / "play.rs").read_text(encoding="utf-8")
        crate = (ROOT / "builder" / "crates" / "launcher-profile" / "src" / "lib.rs").read_text(encoding="utf-8")
        # (the folders' names are game_files::code_mods', the one rule the play and the tools take; play.rs uses them)
        code_mods = (ROOT / "builder" / "crates" / "game-files" / "src" / "code_mods.rs").read_text(encoding="utf-8")
        for const in ('BUILDS: &str = "builds"', 'DEFAULT_BUILD: &str = "default"'):
            self.assertIn(const, code_mods)
        self.assertIn("pub use game_files::code_mods::{BUILDS, DEFAULT_BUILD", play)
        for const in ('SAVES: &str = "saves"', 'SETTINGS_DIR: &str = "settings"', 'SETTINGS: &str = "settings.toml"'):
            self.assertIn(const, crate)
        # (Play starts the release's program for the same profile, which updates that folder and starts the game it
        # holds: play.rs)
        self.assertEqual(manifest["start"]["program"], ["Longshot.exe", "Claysong"])
        self.assertEqual(manifest["start"]["args"], ["--profile", "{config}/Claysong"])
        self.assertEqual(manifest["folders"]["game"][0]["path"], out)
        self.assertIn(profile + "/saves/save", manifest["saves"])
        self.assertNotIn("{home}/Games", json.dumps(manifest))

    def test_saves_are_the_save_folders_on_both_systems(self):
        # (RecompLauncher's backups and cloud saves copy what "saves" names. Started by the launcher's Play, the game keeps
        # its saves in the profile's saves/save (LONGSHOT_PROFILE), and its mouse's sensitivity in its user folder, the
        # per-user place below, as a game started by itself has it. Started by itself, before the
        # instance, it kept them in <user>/save: on Windows %APPDATA%\Claysong ({config}/Claysong, RecompLauncher's AppData\Roaming), where
        # the builder (build_core::user_folder) moves <game folder>/user once, or <game folder>/user when that could not move;
        # $XDG_DATA_HOME/claysong ({local}/claysong) on Linux. That
        # Linux folder, and %LOCALAPPDATA%\Claysong on Windows, also hold the builder, the launcher, NVIDIA's DLSS files, the
        # NFC tags and the save backups, none of which a save copy may carry: so the save folder, never the whole data folder)
        # (save-work beside it holds a save while it is being written: the game moves it into save at Commit, host/nn_fs.c)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        profile, linux, roaming = "{config}/Claysong/saves", "{local}/claysong", "{config}/Claysong"
        self.assertEqual(manifest["saves"], [profile + "/save",
                                             linux + "/save", linux + "/mouse_sens.txt",
                                             roaming + "/save", roaming + "/mouse_sens.txt"])
        self.assertIn('"%s\\\\save\\\\%016llx%016llx"', (ROOT / "host" / "nn_fs.c").read_text(encoding="utf-8"))
        chooser = (ROOT / "builder" / "crates" / "build-core" / "src" / "user_folder.rs").read_text(encoding="utf-8")
        self.assertIn('let old = game.join("user");', chooser)
        self.assertIn('Some(data.join("claysong"))', chooser)
        self.assertIn('a.join("Claysong")', chooser)
        self.assertIn('"%s/mouse_sens.txt", hos_user_dir', (ROOT / "host" / "nn_hid.c").read_text(encoding="utf-8"))

    def test_old_save_copies_go_back_where_they_came_from(self):
        # (RecompLauncher restores a copy made before a move into the new folder at the same place in the list, only when
        # the list keeps its length. The copies made before this list name <user> itself, so a copy of <user>/save/<id>
        # would land in <user>/save/save/<id>. A list of another length restores each copy into the folders it names)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        before = ["{local}/claysong", "{install}/Claysong/user"]   # (the list before the instance had 6, of another order)
        self.assertNotEqual(len(manifest["saves"]), len(before))

    def test_the_saves_button_opens_the_save_folder_there_is(self):
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        places = manifest["folders"]["saves"]
        self.assertEqual([p.get("if") for p in places[:3]], [p["path"] for p in places[:3]])
        self.assertEqual([p["path"] for p in places],
                         ["{config}/Claysong/saves/save", "{local}/claysong/save", "{config}/Claysong/save",
                          "{config}/Claysong/saves"])

    def test_claysong_builder_builds_it(self):
        # (the release's program, longshot-builder, as recomplauncher.json's zip holds it: its build, with RecompLauncher's
        # progress and error lines on stdout (--output recomplauncher). A build of a folder it built before keeps what did not change, as an update)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        prepare = manifest["prepare"]
        self.assertEqual(prepare["program"], ["Longshot.exe", "Claysong"])
        self.assertEqual(prepare["args"][0], "build")
        self.assertEqual(prepare["args"][prepare["args"].index("--profile") + 1], "{config}/Claysong")
        self.assertEqual(prepare["args"][prepare["args"].index("--output") + 1], "recomplauncher")
        self.assertEqual(prepare["args"][prepare["args"].index("--game") + 1], "{input:game}")
        main = (ROOT / "builder" / "crates" / "longshot-builder" / "src" / "main.rs").read_text(encoding="utf-8")
        output = (ROOT / "builder" / "crates" / "build-driver" / "src" / "modhook.rs").read_text(encoding="utf-8")
        self.assertIn('"recomplauncher" => Ok(Output::RecompLauncher)', output)
        self.assertIn("Output::RecompLauncher => Format::Lines", output)
        self.assertIn('"--output" => a.output = Some(output::Output::parse', main)
        report = (ROOT / "builder" / "crates" / "build-core" / "src" / "report.rs").read_text(encoding="utf-8")
        self.assertIn('format!("progress {:.3} {text}"', report)
        self.assertIn('format!("error {}"', report)
        # (nothing of the old builder: its --cli and --prepare, make_game.py's options, the AppImage, its tools)
        text = json.dumps(manifest)
        for old in ("--cli", "--prepare", "--fetch-", "--accept-nvidia", "AppImage", "ClaysongBuilder", "make_game"):
            self.assertNotIn(old, text)
        # (each tick but Compile all shaders adds an upscaler and the license it is fetched under, longshot-builder's
        # --upscaler and --accept-licenses)
        for option in prepare["options"]:
            if option["id"] == "all_shaders":
                continue
            args = option["args"]
            self.assertEqual(args[0::2], ["--upscaler", "--accept-licenses"], option["id"])
            self.assertIn(args[1], ("dlss", "fsr4", "xess"))
            self.assertIn(args[3], ("nvidia", "amd", "intel"))

    def test_one_program_players_start(self):
        # (RecompLauncher's "Recomp Standards": ship one program and keep it the one players start; it builds the game
        # when it must, then runs it; it is never named builder. Easy Setup off, a shortcut or a Steam entry runs the
        # release's program with start's arguments: by these names and no command, longshot-builder plays (play.rs). On Linux
        # not "Claysong", the game folder's name beside it)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        start, prepare = manifest["start"]["program"], manifest["prepare"]["program"]
        self.assertEqual(start, prepare)
        for name in start:
            self.assertNotIn("/", name)
            self.assertNotIn("builder", name.lower())
            self.assertNotEqual(name, manifest["folders"]["game"][0]["path"].rsplit("/", 1)[1])
        names = (ROOT / "builder" / "crates" / "build-driver" / "src" / "play.rs").read_text(encoding="utf-8")
        self.assertIn('pub const NAMES: [&str; 2] = ["%s", "%s"];' % tuple(start), names)
        play = (ROOT / "builder" / "crates" / "longshot-builder" / "src" / "play.rs").read_text(encoding="utf-8")
        self.assertIn("pub use build_driver::play::NAMES;", play)
        # (the old Linux name lives with the release's folder layout now)
        self.assertIn("pub use release::OLD_LINUX_NAME;", play)
        release = (ROOT / "builder" / "crates" / "release" / "src" / "lib.rs").read_text(encoding="utf-8")
        self.assertIn('pub const OLD_LINUX_NAME: &str = "Claysong.x86_64";', release)
        # (its exit statuses, explained: never built, a build, update or start that failed, with its log, and the
        # profile in use by another start, single.rs)
        codes = manifest["exit_codes"]
        self.assertIn("pub const NOT_BUILT: i32 = 120;", play)
        self.assertIn("pub const FAILED: i32 = 121;", play)
        single = (ROOT / "builder" / "crates" / "longshot-builder" / "src" / "single.rs").read_text(encoding="utf-8")
        self.assertIn("pub const IN_USE: i32 = 123;", single)
        self.assertEqual(set(codes), {"120", "121", "123"})
        self.assertIn("already running", codes["123"])
        self.assertIn('pub const LOG: &str = "logs/claysong_update.log";', play)
        self.assertIn("builds/default/logs/claysong_update.log", codes["121"])
        self.assertEqual(manifest["folders"]["logs"], [{"path": "{install}/builds/default/logs"}])

    def test_the_game_reads_the_copy_where_it_is(self):
        # (longshot-builder keeps no copy of the game files in the folder: the game reads the .nup in place, so the step
        # needs the player's copy each time, and the copy must stay where it is. No keeps_copy)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertFalse(manifest["prepare"].get("keeps_copy", False))
        self.assertIn("keep it there", manifest["inputs"][0]["label"])

    def test_the_work_folder_is_the_builder_s_own(self):
        # (no --work: longshot-builder's per-user cache, ~/.cache/longshot-builder or %LOCALAPPDATA%\Claysong\Builder
        # (CLAYSONG_CACHE), with the stores every game folder on the PC shares, so a second build compiles only what changed)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertNotIn("--work", manifest["prepare"]["args"])
        self.assertNotIn("--store", manifest["prepare"]["args"])

    def test_a_finished_build_is_told_by_its_record(self):
        # (prepare.done: claysong_build.json, the record a build writes when it finishes, what update builds from)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        out = manifest["folders"]["game"][0]["path"]
        self.assertEqual(manifest["prepare"]["done"], [out + "/claysong_build.json"])
        folder = (ROOT / "builder" / "crates" / "build-driver" / "src" / "folder.rs").read_text(encoding="utf-8")
        self.assertIn('pub const RECORD_FILE: &str = "claysong_build.json";', folder)

    def test_the_copy_is_the_input_game(self):
        # (RecompLauncher's named input game: the .nup or the extracted folder, refused when its build ID isn't the one
        # Claysong is made from)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertNotIn("game", manifest)
        copy = manifest["inputs"][0]
        self.assertEqual((copy["id"], copy["role"]), ("game", "game"))
        self.assertEqual([f["type"] for f in copy["formats"]], ["file", "folder"])
        self.assertEqual(copy["check"], {"nup_build_id": "e0f3ccfa"})

    def test_a_release_asks_for_a_new_build_by_itself(self):
        # (RecompLauncher builds the game again whenever the release it installed changes: no prepare.version to stamp, and
        # no timeout, which it no longer reads)
        prepare = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))["prepare"]
        self.assertNotIn("version", prepare)
        self.assertNotIn("timeout", prepare)

    def test_no_repository_it_cannot_read(self):
        # (RecompLauncher's "repo" is a GitHub owner/name, and Claysong's releases are on git.upstream.invalid: none is named)
        manifest = json.loads((ROOT / "recomplauncher.json").read_text(encoding="utf-8"))
        self.assertNotIn("repo", manifest)


if __name__ == "__main__":
    unittest.main()
