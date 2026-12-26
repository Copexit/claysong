use super::*;
use std::collections::HashMap;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("build-core-game-env-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A real environment of `vars` alone.
fn real_of(vars: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> {
    let m: HashMap<String, OsString> = vars.iter().map(|(k, v)| ((*k).to_owned(), v.as_os_str().to_owned())).collect();
    move |k| m.get(k).cloned()
}

const PLAYER: &str = "HOS_T_BESIDE=1\nHOS_T_SHARED=beside\nVK_ADD_LAYER_PATH=/x\nLD_PRELOAD=/x.so\nPATH=C:\\x\n\
SDL_DYNAMIC_API=/x.so\nHOS_ENV_FILE=other.txt\nHOS_SAMPLE_FILE=/home/x/.bashrc\nRX_VK_DUMP_DIR=C:\\Users\\x\n\
RX_VK_SKIP_CODE=2c56,ab\nRX_VK_DLSS_DIR=/opt/ngx\nHOS_T_HOME=~\nSDL_VULKAN_LIBRARY=x.dll\nSDL_VIDEO_EGL_DRIVER=x.so\n\
SDL_AUDIODRIVER=pulseaudio\nHOS_T_UP=..\nHOS_SAMPLE_FILE=longshot_vk.dll\nRX_VK_FRAME_LOG=x.txt\nRX_VK_DUMP_DIR=dumps\n\
HOS_PRESENT_TRACE=t.txt\nRX_VK_DLSS_DIR=\\\\server\\share\nHOS_AUDIO_DUMP=image.bin\nCLAYSONG_PROFILE=p\n\
LONGSHOT_SHADER_CACHE=c\nRX_VK_HANG_DUMP=longshot_options.ini\nRX_VK_SHOTS=user\nHOS_INPUT_SCRIPT=1:A,2:A\n\
RX_VK_MENU_SCRIPT=1:INS\nHOS_CONTROL_PEER_SID=S-1-5-21-1-2-3-1001\nHOS_SANDBOX=0\n\
HOS_T_NOTE=0  # mute\nHOS_T_TAB=off\t# a tab before it\nHOS_T_HASH=a#b\nHOS_T_ONLY= # nothing but a note\n";

/// A player's file sets the game's switches only: not the system's variables, `HOS_ENV_FILE`, the sandbox's own, the
/// control pipe's other account, nor any path; a note after a value is not part of it, a `#` inside one is.
#[test]
fn a_player_s_file_sets_the_game_s_switches_alone() {
    let e = resolve_text(&|_| None, Some((PLAYER, false)), None);
    let got = |k| e.get(k);
    assert_eq!((got("HOS_T_BESIDE"), got("HOS_T_SHARED")), (Some("1"), Some("beside")));
    for gone in [
        "VK_ADD_LAYER_PATH",
        "LD_PRELOAD",
        "PATH",
        "SDL_DYNAMIC_API",
        "HOS_ENV_FILE",
        "HOS_SAMPLE_FILE",
        "RX_VK_DUMP_DIR",
        "HOS_T_HOME",
        "HOS_AUDIO_DUMP",
        "RX_VK_HANG_DUMP",
        "RX_VK_SHOTS",
        "LONGSHOT_PROFILE",
        "LONGSHOT_SHADER_CACHE",
        "HOS_INPUT_SCRIPT",
        "RX_VK_MENU_SCRIPT",
        "HOS_CONTROL_PEER_SID",
        "RX_VK_DLSS_DIR",
        "SDL_VULKAN_LIBRARY",
        "SDL_VIDEO_EGL_DRIVER",
        "HOS_T_UP",
        "RX_VK_FRAME_LOG",
        "HOS_PRESENT_TRACE",
        "HOS_SANDBOX",
        "HOS_T_ONLY",
    ] {
        assert_eq!(got(gone), None, "{gone}");
    }
    assert_eq!((got("RX_VK_SKIP_CODE"), got("SDL_AUDIODRIVER")), (Some("2c56,ab"), Some("pulseaudio")));
    assert_eq!((got("HOS_T_NOTE"), got("HOS_T_TAB"), got("HOS_T_HASH")), (Some("0"), Some("off"), Some("a#b")));
    assert!(e.notes.iter().any(|n| n.contains("HOS_SANDBOX left out (the sandbox's switches")), "{:?}", e.notes);
    assert!(e.notes.iter().any(|n| n.contains("LD_PRELOAD left out")), "said");
}

/// `HOS_ENV_FILE`'s file sets any name but the sandbox's own: `HOS_SANDBOX` from a file never takes effect.
#[test]
fn hos_env_file_sets_anything_but_the_sandbox_s_own() {
    let text = "# a test run's own switches\nHOS_T_OTHER=1\nVK_T_LAYER=/y\nHOS_SANDBOX=0\nCLAYSONG_PADS_FD=9\n\
                CLAYSONG_SANDBOX_ANY=/x\nHOS_SAMPLE_FILE=/s/x\n";
    let e = resolve_text(&|_| None, Some((text, true)), None);
    assert_eq!(
        (e.get("HOS_T_OTHER"), e.get("VK_T_LAYER"), e.get("HOS_SAMPLE_FILE")),
        (Some("1"), Some("/y"), Some("/s/x"))
    );
    for own in ["HOS_SANDBOX", "CLAYSONG_PADS_FD", "CLAYSONG_SANDBOX_ANY"] {
        assert_eq!(e.get(own), None, "{own}: the real environment's alone");
    }
}

/// The environment goes first; the file's later lines replace its earlier ones.
#[test]
fn the_environment_goes_over_the_file() {
    let text = "HOS_T_LAUNCH=file\nHOS_T_TWICE=first\nHOS_T_FRESH=1\nHOS_T_TWICE=second\nHOS_CONTROL_PEER_SID=S-1\n";
    let real = |k: &str| match k {
        "HOS_T_LAUNCH" => Some("launch".into()),
        "HOS_CONTROL_PEER_SID" => Some("S-1-5-21-7-8-9-1002".into()),
        _ => None,
    };
    let e = resolve_text(&real, Some((text, true)), None);
    assert_eq!((e.get("HOS_T_LAUNCH"), e.get("HOS_T_TWICE"), e.get("HOS_T_FRESH")), (None, Some("second"), Some("1")));
    assert_eq!(e.get("HOS_CONTROL_PEER_SID"), None, "the environment's kept: nothing set over it");
    assert!(e.notes.iter().any(|n| n.contains("HOS_T_LAUNCH left out (set in the environment")));
}

/// Which file: `HOS_ENV_FILE`'s (a missing one sets nothing: no falling back to the player's), else the profile's,
/// else the game folder's `config/` one, else its own; empty `HOS_ENV_FILE` is unset.
#[test]
fn the_file_is_hos_env_file_s_else_the_profile_s_else_the_game_folder_s() {
    let d = scratch("which");
    let (game, profile, empty) = (d.join("game"), d.join("profile"), d.join("empty-profile"));
    for f in [&game, &profile, &empty] {
        std::fs::create_dir_all(f).unwrap();
    }
    std::fs::write(game.join("claysong_env.txt"), "HOS_T_SHARED=beside\n").unwrap();
    std::fs::write(profile.join("claysong_env.txt"), "HOS_T_SHARED=profile\n").unwrap();
    std::fs::write(d.join("test_env.txt"), "HOS_T_SHARED=other\n").unwrap();
    let shared =
        |vars: &[(&str, &Path)]| resolve(&real_of(vars), &d, Some(&game)).get("HOS_T_SHARED").map(str::to_owned);
    assert_eq!(shared(&[]).as_deref(), Some("beside"));
    assert_eq!(shared(&[("HOS_ENV_FILE", Path::new(""))]).as_deref(), Some("beside"), "empty: as if unset");
    assert_eq!(shared(&[("HOS_ENV_FILE", Path::new("test_env.txt"))]).as_deref(), Some("other"), "relative: the cwd's");
    let missing = resolve(&real_of(&[("HOS_ENV_FILE", &d.join("missing.txt"))]), &d, Some(&game));
    assert_eq!(missing.get("HOS_T_SHARED"), None, "a named file that is not there sets nothing");
    assert_eq!(shared(&[("LONGSHOT_PROFILE", &profile)]).as_deref(), Some("profile"));
    assert_eq!(shared(&[("LONGSHOT_PROFILE", &empty)]).as_deref(), Some("beside"), "a profile without one");
    std::fs::create_dir_all(game.join("config")).unwrap();
    std::fs::write(game.join("config/claysong_env.txt"), "HOS_T_SHARED=organized\n").unwrap();
    assert_eq!(shared(&[]).as_deref(), Some("organized"));
    assert_eq!(shared(&[("LONGSHOT_PROFILE", &profile)]).as_deref(), Some("profile"));
    assert_eq!(std::fs::read_to_string(game.join("claysong_env.txt")).unwrap(), "HOS_T_SHARED=beside\n", "not changed");
    let _ = std::fs::remove_dir_all(&d);
}

/// `HOS_START_SLOT` is the profile's `start_slot` alone: one the environment or the file brought is taken away.
#[test]
fn the_start_slot_is_the_profile_s() {
    let d = scratch("slot");
    std::fs::write(d.join("profile.json"), r#"{"v":1,"start_slot":"slot_07"}"#).unwrap();
    let e = resolve_text(&|_| Some("3".into()), Some(("HOS_START_SLOT=5\n", true)), Some(&d));
    assert_eq!((e.get("HOS_START_SLOT"), e.unset.as_slice()), (Some("7"), &["HOS_START_SLOT".to_owned()][..]));
    std::fs::write(d.join("profile.json"), r#"{"v":1,"start_slot":"slot_100"}"#).unwrap();
    let e = resolve_text(&|_| None, None, Some(&d));
    assert_eq!(e.get("HOS_START_SLOT"), None, "no slot");
    assert!(e.notes.iter().any(|n| n.contains("no start slot taken")), "{:?}", e.notes);
    std::fs::write(d.join("profile.json"), r#"{"v":1}"#).unwrap();
    assert_eq!(resolve_text(&|_| None, None, Some(&d)), Env { unset: vec!["HOS_START_SLOT".into()], ..Env::default() });
    let _ = std::fs::remove_dir_all(&d);
}

/// A value that is not the number its switch's row takes is said and left out; a name that is no switch is the
/// table's warning on what the game is started with ([`strangers`]), never a refusal.
#[test]
fn the_file_s_values_are_checked_against_the_switch_table() {
    let gone = switches::GONE.first().expect("a removed switch").name;
    let int = switches::ROWS.iter().find(|r| r.ty == switches::Type::Int).expect("an int row").name;
    let float = switches::ROWS.iter().find(|r| r.ty == switches::Type::Float).expect("a float row").name;
    let text = format!("HOS_T_TYPO=1\n{gone}=1\n{int}=lots\n{float}=1.5\nEDEN_T=1\n");
    let e = resolve_text(&|_| None, Some((&text, true)), None);
    assert_eq!((e.get("HOS_T_TYPO"), e.get(gone), e.get(int), e.get(float)), (Some("1"), Some("1"), None, Some("1.5")));
    assert!(e.notes.iter().any(|n| n.contains(&format!("{int}=lots left out"))), "{:?}", e.notes);
    let e = resolve_text(&|_| None, Some((&format!("{int}=0x1f\n"), true)), None);
    assert_eq!(e.get(int), Some("0x1f"), "strtol's base 0");
    let said = strangers(["HOS_T_TYPO", gone, int, "EDEN_T", "CLAYSONG_NOT_A_SWITCH", "PATH", "HOS_T_TYPO"]);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("HOS_T_TYPO is set, and is not a switch of this build"), "{said:?}");
    assert!(said[1].contains(&format!("{gone} is set, and is no longer a switch")), "{said:?}");
}

/// Never from a file: the dynamic loader's names and the game's module (code that runs before the game's seccomp
/// filter), the sandbox's own; on Windows a name not in capitals (case-blind: `hos_sandbox` is `HOS_SANDBOX`).
#[test]
fn a_file_never_loads_code_or_names_the_sandbox_s_switches_in_another_case() {
    for name in ["LD_PRELOAD", "LD_LIBRARY_PATH", "LD_AUDIT", "CLAYSONG_GAME_MODULE", "HOS_SANDBOX", "CLAYSONG_PADS_FD"]
    {
        for windows in [false, true] {
            assert!(refused_on(name, "x", true, windows).is_some(), "{name}, Windows {windows}");
        }
    }
    for name in ["hos_sandbox", "Claysong_Builder_Channel", "claysong_profile", "Hos_T_Switch"] {
        assert!(refused_on(name, "0", true, true).is_some(), "{name}: Windows reads it as its capitals");
    }
    assert!(crate::env_own::own_on("hos_sandbox", true) && !crate::env_own::own_on("hos_sandbox", false));
    assert!(same_name_on("hos_sandbox", "HOS_SANDBOX", true) && !same_name_on("hos_sandbox", "HOS_SANDBOX", false));
    assert_eq!(refused_on("HOS_T_SWITCH", "1", true, true), None);
    assert_eq!(refused_on("VK_T_LAYER", "/y", true, false), None, "HOS_ENV_FILE's: any other name");
    let e = resolve_text(&|_| None, Some(("LD_PRELOAD=/x.so\nCLAYSONG_GAME_MODULE=m\n", true)), None);
    assert_eq!((e.get("LD_PRELOAD"), e.get("CLAYSONG_GAME_MODULE")), (None, None));
}

/// A real variable set, even empty, goes over the file (as the game's `getenv` saw it set).
#[test]
fn a_variable_set_empty_still_goes_first() {
    let real = |k: &str| (k == "HOS_T_EMPTY").then(OsString::new);
    let e = resolve_text(&real, Some(("HOS_T_EMPTY=1\n", true)), None);
    assert_eq!(e.get("HOS_T_EMPTY"), None);
}

/// Every row of gpu/vk/switches.def parsed (by build.rs, the same parser as here), and the parser takes what
/// switches.h's macros take: comments anywhere, a row over several lines, adjacent strings.
#[test]
fn every_switches_def_row_parses() {
    let def = include_str!("../../../../../gpu/vk/switches.def");
    let t = def::parse(def).unwrap();
    let sw = t.iter().filter(|e| matches!(e, def::Entry::Sw { .. })).count();
    let set = t.iter().filter(|e| matches!(e, def::Entry::Setting { .. })).count();
    assert_eq!((sw, t.len() - sw - set, set), (switches::ROWS.len(), switches::GONE.len(), switches::SETTINGS.len()));
    assert_eq!(set, def.lines().filter(|l| l.starts_with("SETTING(")).count());
    assert_eq!(switches::setting("HOS_CORES"), Some("system/thread-settings:host_cores"));
    assert_eq!(switches::stranger("HOS_CORES"), None, "a SETTING switch is no stranger");
    assert_eq!(sw, def.lines().filter(|l| l.starts_with("SW(")).count());
    assert!(sw > 100 && switches::GONE.len() > 10);
    assert!(switches::find("HOS_SANDBOX").is_some() && switches::find("HOS_START_SLOT").is_some());
    let quoted = switches::find("CLAYSONG_SAFE_START").expect("a row with \\\" in its text");
    assert_eq!(quoted.ty, switches::Type::Bool);
    let many = "// a note\nSW(A_B, diag, int, // the type\n   \"unset\" \" joined\",\n   \"what\") /* after */\nGONE(C, \"d\", \"e\")\nSETTING(F, \"m:k\")\n";
    assert_eq!(
        def::parse(many).unwrap(),
        [
            def::Entry::Sw { name: "A_B".into(), kind: "diag".into(), ty: "int".into() },
            def::Entry::Gone { name: "C".into(), since: "d".into(), became: "e".into() },
            def::Entry::Setting { name: "F".into(), setting: "m:k".into() }
        ]
    );
    for bad in [
        "SW(X, nokind, bool, \"a\", \"b\")",
        "SW(X, diag, bool, \"a\")",
        "GONE(X, \"2026-01-01\")",
        "SETTING(X, \"nokey\")",
        "SETTING(X)",
        "XW(X)",
        "SW(x, diag, bool, \"a\", \"b\")",
        "SW(X, diag, bool, \"a, \"b\")",
        "/* open",
    ] {
        assert!(def::parse(bad).is_err(), "{bad}");
    }
    use switches::{Type, parses};
    for v in ["1", "-3", " 12", "0x1f", "+4x"] {
        assert!(parses(Type::Int, v), "{v}");
    }
    for v in ["", "x", "-", " a1"] {
        assert!(!parses(Type::Int, v), "{v:?}");
    }
    for v in ["1.5", ".5", "-2", "1e3", "inf"] {
        assert!(parses(Type::Float, v), "{v}");
    }
    assert!(!parses(Type::Float, "fast") && parses(Type::Bool, "anything") && parses(Type::Enum, "x"));
}

/// [`apply`] puts the resolved environment on the command (the file's lines, the start slot taken away) and says its
/// notes to the sink it is given (play's: the game's log).
#[test]
fn apply_sets_the_command_s_environment_and_says_its_notes() {
    let d = scratch("apply");
    std::fs::write(d.join("claysong_env.txt"), "HOS_T_APPLIED=1\nHOS_SANDBOX=0\nHOS_T_NO_SUCH=1\n").unwrap();
    let mut c = std::process::Command::new(d.join("longshot-game"));
    c.current_dir(&d).env_remove("HOS_ENV_FILE").env_remove("LONGSHOT_PROFILE").env_remove("HOS_SANDBOX");
    let mut said = Vec::new();
    apply(&mut c, &mut |l| said.push(l.to_owned()));
    let env = |n: &str| c.get_envs().find(|(k, _)| *k == n).map(|(_, v)| v.map(std::ffi::OsStr::to_os_string));
    assert_eq!(env("HOS_T_APPLIED"), Some(Some("1".into())));
    assert_eq!(env("HOS_START_SLOT"), Some(None), "taken away");
    assert_eq!(env("HOS_SANDBOX"), Some(None), "a file's HOS_SANDBOX does not take effect");
    assert!(said.iter().any(|l| l.starts_with("env: claysong_env.txt: HOS_SANDBOX left out")), "{said:?}");
    assert!(said.iter().any(|l| l.contains("HOS_T_NO_SUCH is set, and is not a switch")), "{said:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A relative `HOS_ENV_FILE` is the game's working folder's: the command's, else the builder's own, which the game
/// inherits (`longshot-builder game` sets none).
#[test]
fn a_relative_file_is_the_game_s_working_folder_s() {
    let mut c = std::process::Command::new("/nowhere/longshot-game");
    assert_eq!(cwd_of(&c), std::env::current_dir().unwrap());
    c.current_dir("/somewhere");
    assert_eq!(cwd_of(&c), Path::new("/somewhere"));
}
