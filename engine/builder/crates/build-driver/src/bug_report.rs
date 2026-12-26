//! The Insert menu's Bug report, assembled by the builder (the channel's `bug_report` op, [`crate::game_ops`]): the
//! game sends only what it alone knows (its version, the GPU and its driver, the settings not at their defaults) and
//! the picture of its frame as a file of its own; the builder writes `bug-reports/<date>_<time>/` in the game folder
//! (`report.txt` with the issue form's answers under the form's own headings, this run's log and the last run's,
//! `picture.png`), and opens the folder. Nothing is sent anywhere: the player attaches the files to an issue.
//!
//! What the builder adds itself: this PC (`crash::report::system_text`), where the player is (the last `map:` line of
//! this run's log), the switches the game was started with (its resolved environment, build_core::game_env: a value
//! only as [`value_shown`] allows), and the two logs, redacted (crash::redact) and cut to [`LOG_CAP`].

use crash::redact::Who;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

/// A log is copied whole up to 10 MB, well within what the issue tracker takes; a longer one keeps its first MB (the
/// start, the device and the options) and its last 9 MB (where the problem usually is).
pub const LOG_CAP: u64 = 10 << 20;
const LOG_HEAD: u64 = 1 << 20;
/// The largest picture taken.
pub const PICTURE_MAX: u64 = 32 << 20;
const ISSUES: &str = "https://git.upstream.invalid/ClaysongDev/Claysong/issues/new/choose";
const FORM: &str =
    "https://git.upstream.invalid/ClaysongDev/Claysong/issues/new?template=.forgejo/ISSUE_TEMPLATE/1-game-problem.yml";
/// The url's longest: a player who is not signed in is sent to the sign-in page, which keeps the address in a
/// cookie of about 4 KB; 2000 passes it, and every browser and chat program takes it.
const ISSUE_URL_MAX: usize = 2000;

/// What the game sends (`bug_report`'s args).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// The game's version, as its log's first line has it.
    pub version: String,
    /// The device the game runs on and its driver ("NVIDIA GeForce RTX 4090, NVIDIA 580.95.05"), "" for none.
    pub gpu: String,
    /// The settings not at their defaults, a "Name: value (default: value)" line each.
    pub options: String,
}

/// What the builder adds.
#[derive(Clone, Debug, Default)]
pub struct Here {
    /// CPU, RAM and system.
    pub system: String,
    /// The game's switches as it was started: each name and value.
    pub switches: Vec<(String, String)>,
    /// Who is left out of the logs.
    pub who: Who,
    /// Now, seconds since 1970, and the local time's text for the folder's name ("2026-11-29_22-41-05") and the
    /// report's ("2026-11-29 at 22:41").
    pub stamp: String,
    /// See [`Here::stamp`].
    pub when: String,
}

/// Now in local time: the folder's name ("2026-11-29_22-41-05") and the report's ("2026-11-29 at 22:41").
#[must_use]
#[allow(unsafe_code)]
pub fn local_now() -> (String, String) {
    #[cfg(unix)]
    let (y, mo, d, h, mi, s) = {
        // SAFETY: a zeroed tm is a valid one; localtime_r fills it or fails, with the time given.
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
        }
    };
    #[cfg(windows)]
    let (y, mo, d, h, mi, s) = {
        // SAFETY: GetLocalTime fills the structure.
        let t = unsafe {
            let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        (
            i32::from(t.wYear),
            i32::from(t.wMonth),
            i32::from(t.wDay),
            i32::from(t.wHour),
            i32::from(t.wMinute),
            i32::from(t.wSecond),
        )
    };
    (format!("{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}"), format!("{y:04}-{mo:02}-{d:02} at {h:02}:{mi:02}"))
}

/// Whether a switch's value goes into the report. CONTRIBUTING.md lists claysong_env.txt among the files never to
/// share, so only a value that cannot hold anything private is written: a number of at most 12 characters (60, -1,
/// 1.5), a size (1920x1080), or on/off, true/false, yes/no; and never for a name that may hold a secret, a place or a
/// person (TOKEN, KEY, ROOM, SECRET, PASS, SERVER or USER in it).
#[must_use]
pub fn value_shown(name: &str, value: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if ["TOKEN", "KEY", "ROOM", "SECRET", "PASS", "SERVER", "USER"].iter().any(|w| upper.contains(w)) {
        return false;
    }
    if ["", "on", "off", "true", "false", "yes", "no"].contains(&value.to_ascii_lowercase().as_str()) {
        return true;
    }
    if value.len() > 12 {
        return false;
    }
    let b = value.as_bytes();
    let minus = b[0] == b'-';
    let mut at = usize::from(minus);
    let digits = |at: &mut usize| {
        let from = *at;
        while *at < b.len() && b[*at].is_ascii_digit() {
            *at += 1;
        }
        *at > from
    };
    if !digits(&mut at) {
        return false;
    }
    if at == b.len() {
        return true;
    }
    let mid = b[at];
    at += 1;
    (mid == b'.' || (mid == b'x' && !minus)) && digits(&mut at) && at == b.len()
}

/// The switches the report names: the game's own (RX_, HOS_, CLAYSONG_, EDEN_, NVN_, SDL_) and what loads other code
/// into it (the form asks about software hooked in), sorted, a NAME=VALUE line each (the value as [`value_shown`]
/// allows), and the names alone.
#[must_use]
pub fn switches(env: &[(String, String)]) -> (String, String) {
    const PREFIXES: [&str; 6] = ["RX_", "HOS_", "CLAYSONG_", "EDEN_", "NVN_", "SDL_"];
    const HOOKS: [&str; 7] = [
        "VK_INSTANCE_LAYERS",
        "VK_LOADER_LAYERS_ENABLE",
        "VK_DRIVER_FILES",
        "VK_ICD_FILENAMES",
        "ENABLE_VKBASALT",
        "MANGOHUD",
        "LD_PRELOAD",
    ];
    let mut out: Vec<(&str, &str)> = env
        .iter()
        .filter(|(k, _)| PREFIXES.iter().any(|p| k.starts_with(p)) || HOOKS.contains(&k.as_str()))
        .map(|(k, v)| (k.as_str(), if value_shown(k, v) { v.as_str() } else { "(value left out)" }))
        .collect();
    out.sort_unstable();
    out.dedup_by(|a, b| a.0 == b.0);
    let text = out.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    let names = out.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ");
    (text, names)
}

/// A log as it was copied: what the report says of it.
#[derive(Clone, Debug, Default)]
pub struct LogFacts {
    /// Copied.
    pub copied: bool,
    /// Its middle left out ([`LOG_CAP`]).
    pub cut: bool,
    /// Its size.
    pub size: u64,
    /// Its first line's version, the last map it names, its first sign of trouble.
    pub version: String,
    /// See [`LogFacts::version`].
    pub map: String,
    /// See [`LogFacts::version`].
    pub trouble: String,
}

fn take_facts(line: &str, f: &mut LogFacts) {
    if f.version.is_empty()
        && let Some(at) = line.find("] claysong ")
    {
        f.version = line[at + 11..].trim().to_string();
    }
    if let Some(at) = line.find("] map: ") {
        f.map = line[at + 7..].trim().to_string();
    }
    if f.trouble.is_empty() && (line.contains("FATAL:") || line.contains("CRASH:") || line.contains("device lost")) {
        f.trouble = line.trim().chars().take(300).collect();
    }
}

fn megabytes(n: u64) -> String {
    if n < 1 << 20 { format!("{} KB", n.div_ceil(1024)) } else { format!("{:.1} MB", n as f64 / 1_048_576.0) }
}

/// The log at `from` copied to `to`, redacted, as much of it as there was when the copy began (the game goes on
/// writing this run's), its middle left out past [`LOG_CAP`].
pub fn copy_log(from: &Path, to: &Path, who: &Who) -> LogFacts {
    let mut f = LogFacts::default();
    // (the game folder's logs/, which the game writes: never through a url it left there, and only a plain file)
    let Ok(src) = build_core::game_log::open_plain(from) else { return f };
    f.size = src.metadata().map_or(0, |m| m.len());
    let Ok(dst) = fs::File::create(to) else { return f };
    let mut dst = std::io::BufWriter::new(dst);
    f.cut = f.size > LOG_CAP;
    let (gap_from, gap_to) = if f.cut { (LOG_HEAD, f.size - (LOG_CAP - LOG_HEAD)) } else { (f.size, f.size) };
    let mut r = std::io::BufReader::new(src.take(f.size));
    let (mut at, mut said) = (0u64, false);
    let mut line = Vec::new();
    loop {
        line.clear();
        let Ok(n) = r.read_until(b'\n', &mut line) else { break };
        if n == 0 {
            break;
        }
        let clean = who.redact_bytes(&line);
        take_facts(&String::from_utf8_lossy(&clean), &mut f);
        if at < gap_from || at >= gap_to {
            let _ = dst.write_all(&clean);
        } else if !said {
            said = true;
            let _ = writeln!(
                dst,
                "[bug report: {} of this log's middle left out here: the copy keeps its first and its last part]",
                megabytes(gap_to - gap_from)
            );
        }
        at += n as u64;
    }
    f.copied = dst.flush().is_ok();
    f
}

fn url_part(s: &str) -> String {
    s.bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect()
}

/// The report's folder made in `reports` (`<stamp>`, `<stamp>-2`...): its path.
fn new_folder(reports: &Path, stamp: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(reports).map_err(|e| format!("the folder bug-reports could not be made ({e})"))?;
    for k in 1..100 {
        let p = reports.join(if k == 1 { stamp.to_string() } else { format!("{stamp}-{k}") });
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("the report's folder could not be made ({e})")),
        }
    }
    Err("99 reports made in this second already".into())
}

/// The report written in `game`'s `bug-reports/` (an organized folder's `diagnostics/bug-reports/`), the logs from its
/// `logs/`, `picture` beside them: the folder made, or why none was.
pub fn write(game: &Path, asked: &Asked, picture: Option<&mut fs::File>, here: &Here) -> Result<PathBuf, String> {
    let base = build_core::game_layout::diagnostics(game);
    let dir = new_folder(&base.join("bug-reports"), &here.stamp)?;
    let logs = base.join("logs");
    let now = copy_log(&logs.join("claysong_log.txt"), &dir.join("claysong_log.txt"), &here.who);
    let last = copy_log(&logs.join("claysong_log.1.txt"), &dir.join("claysong_log.1.txt"), &here.who);
    for (f, name) in [(&now, "claysong_log.txt"), (&last, "claysong_log.1.txt")] {
        if !f.copied {
            let _ = fs::remove_file(dir.join(name));
        }
    }
    let picture = picture.is_some_and(|p| {
        let mut b = Vec::new();
        p.take(PICTURE_MAX + 1).read_to_end(&mut b).is_ok()
            && b.len() as u64 <= PICTURE_MAX
            && b.starts_with(b"\x89PNG\r\n\x1a\n")
            && fs::write(dir.join("picture.png"), &b).is_ok()
    });

    // (the first line answers the form's one-line field, as the url fills it in; the second says where it comes from)
    let mut where_ = if !now.map.is_empty() {
        format!("{}\n(The map this run's log names last: add what you were doing there.", now.map)
    } else if !now.copied {
        "Not known\n(This run's log could not be read.".to_string()
    } else {
        "Not known\n(This run's log names no map yet: no save loaded since the start.".to_string()
    };
    where_ += &if last.copied && !last.map.is_empty() {
        format!(" The run before was last in {}.)", last.map)
    } else {
        ")".into()
    };
    let options = if asked.options.is_empty() {
        "Every Insert menu option is at its default.\n".to_string()
    } else {
        asked.options.clone()
    };
    let (sw, names) = switches(&here.switches);
    let settings = options.clone()
        + &if sw.is_empty() {
            "Switches set: none.\n".to_string()
        } else {
            format!(
                "Switches set (the environment, claysong_env.txt; a value only when it is a number or on/off, and \
                 never for a name with TOKEN, KEY, ROOM, SECRET, PASS, SERVER or USER in it):\n{sw}"
            )
        };
    let mut logs_text = String::new();
    if now.copied {
        logs_text +=
            &format!("claysong_log.txt: this run's log as it was when the report was made, {}.\n", megabytes(now.size));
        if now.cut {
            logs_text += &format!(
                "  Only its first and its last part are in the copy: it is longer than {}.\n",
                megabytes(LOG_CAP)
            );
        }
    } else {
        logs_text += "This run's log could not be read.\n";
    }
    if last.copied {
        logs_text += "claysong_log.1.txt: the run before's log";
        if !last.version.is_empty() {
            logs_text += &format!(" (claysong {})", last.version);
        }
        logs_text += &format!(", {}.\n", megabytes(last.size));
        if last.cut {
            logs_text += &format!(
                "  Only its first and its last part are in the copy: it is longer than {}.\n",
                megabytes(LOG_CAP)
            );
        }
    } else {
        logs_text += "No log of an earlier run was found in the game folder.\n";
    }
    if !now.trouble.is_empty() {
        logs_text += &format!("This run's first sign of trouble: {}\n", now.trouble);
    }
    if !last.trouble.is_empty() {
        logs_text += &format!("The run before's first sign of trouble: {}\n", last.trouble);
    }
    logs_text += if here.who.windows {
        "In both, the home folder is written %USERPROFILE% and the user's name <user>.\n"
    } else {
        "In both, the home folder is written ~ and the user's name <user>.\n"
    };
    let mut files = "report.txt (this file)".to_string();
    for (there, name) in
        [(now.copied, "claysong_log.txt"), (last.copied, "claysong_log.1.txt"), (picture, "picture.png")]
    {
        if there {
            files += &format!(", {name}");
        }
    }
    let gpu = if asked.gpu.is_empty() { "Not known: the game has no Vulkan device." } else { asked.gpu.as_str() };
    // (the url fills in the form's one-line answers and, while the whole url stays within ISSUE_URL_MAX, the options
    // changed and the switches' names, never a switch's value, which only report.txt has; when they do not fit, the
    // options and how many switches; else only the counts. Forgejo fills a form's field from the query's field:<id>)
    let mut url = format!(
        "{FORM}&field:version={}{}&field:gpu={}&field:system={}",
        url_part(&asked.version),
        if now.map.is_empty() { String::new() } else { format!("&field:where={}", url_part(&now.map)) },
        url_part(gpu),
        url_part(&here.system)
    );
    let count = |s: &str| s.matches('\n').count();
    let named = if sw.is_empty() {
        "Switches set: none.\n".to_string()
    } else {
        format!("Switches set (their values are in the attached report.txt): {names}.\n")
    };
    let listed = if sw.is_empty() {
        String::new()
    } else {
        format!("Switches set: {}, listed in the attached report.txt.\n", count(&sw))
    };
    let mut url_short = false;
    for s in [
        options.clone() + &named,
        options.clone() + &listed,
        format!(
            "{} Insert menu options changed and {} switches set, listed in the attached report.txt.\n",
            count(&asked.options),
            count(&sw)
        ),
    ] {
        let part = format!("&field:settings={}", url_part(&s));
        if url.len() + part.len() <= ISSUE_URL_MAX {
            url += &part;
            break;
        }
        url_short = true;
    }
    let text = format!(
        "Claysong bug report, made by the Insert menu's Bug report on {}.\n\n\
         To send it: open {ISSUES} and choose Game problem (or the url at the end of this file, which fills in the \
         answers below), copy the answers below into the fields of the same names, say what happened, and drag the \
         files of this folder, this one too, into the issue.\n\n\
         ### Claysong version\n\n{}\n\n### Where in the game\n\n{where_}\n\n### Graphics card and driver version\n\n{gpu}\n\n\
         ### CPU, RAM and operating system\n\n{}\n\n### Changes from the defaults\n\n{settings}\n### claysong_log.txt\n\n{logs_text}\n\
         ### Screenshots or video\n\n{}\n\n### What this folder holds\n\n{files}. Nothing else from this PC: no saves, no game \
         files, not the options file itself.\n\nThe url with the answers filled in{}:\n{url}\n",
        here.when,
        asked.version,
        here.system,
        if picture {
            "picture.png: the game's picture when the report was made, without the menu."
        } else {
            "No picture: the game showed no new frame while the report was made, or its picture could not be written."
        },
        if url_short {
            " (the changes from the defaults in short: the switches' names did not fit in a url)"
        } else {
            ""
        },
    );
    fs::write(dir.join("report.txt"), text).map_err(|e| format!("report.txt could not be written ({e})"))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_value_that_holds_nothing_private_is_shown() {
        for (n, v) in
            [("RX_VK_FPS", "60"), ("HOS_X", "-1"), ("HOS_X", "1.5"), ("RX_SIZE", "1920x1080"), ("HOS_X", "On")]
        {
            assert!(value_shown(n, v), "{n}={v}");
        }
        for (n, v) in [
            ("HOS_X", "/home/ann"),
            ("HOS_X", "-1920x1080"),
            ("HOS_TOKEN", "1"),
            ("HOS_X", "1234567890123"),
            ("HOS_X", "1."),
        ] {
            assert!(!value_shown(n, v), "{n}={v}");
        }
        let env = vec![
            ("HOS_B".to_string(), "1".to_string()),
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("LD_PRELOAD".to_string(), "/home/ann/x.so".to_string()),
            ("HOS_A".to_string(), "secret text".to_string()),
        ];
        let (text, names) = switches(&env);
        assert_eq!(text, "HOS_A=(value left out)\nHOS_B=1\nLD_PRELOAD=(value left out)\n");
        assert_eq!(names, "HOS_A, HOS_B, LD_PRELOAD");
    }

    /// The report's assembly from a canned request: the folder, the form's answers, the logs redacted, the picture.
    #[test]
    fn a_report_from_a_canned_request() {
        let game = std::env::temp_dir().join(format!("build-driver-bug-report-{}", std::process::id()));
        let _ = fs::remove_dir_all(&game);
        fs::create_dir_all(game.join("logs")).unwrap();
        fs::write(
            game.join("logs/claysong_log.txt"),
            "[hos host] claysong v3.1.0\n[hos Main] map: Forest Village\n[hos Main] reading /home/ann/mods/x\n",
        )
        .unwrap();
        fs::write(game.join("logs/claysong_log.1.txt"), "[hos host] claysong v3.0.9\n[hos Main] FATAL: lost\n")
            .unwrap();
        let png = game.join("p.png");
        fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let here = Here {
            system: "TestCPU (8 threads), 16 GB, TestOS".into(),
            switches: vec![("HOS_SANDBOX".into(), "1".into())],
            who: Who { home: "/home/ann".into(), user: "ann".into(), ..Who::default() },
            stamp: "2026-11-29_22-41-05".into(),
            when: "2026-11-29 at 22:41".into(),
        };
        let asked = Asked {
            version: "v3.1.0".into(),
            gpu: "TestGPU, driver 1".into(),
            options: "FPS: 120 (default: 60)\n".into(),
        };
        let dir = write(&game, &asked, Some(&mut fs::File::open(&png).unwrap()), &here).unwrap();
        assert_eq!(dir, game.join("bug-reports/2026-11-29_22-41-05"));
        let again = write(&game, &asked, None, &here).unwrap();
        assert_eq!(again, game.join("bug-reports/2026-11-29_22-41-05-2"), "never over another");
        let text = fs::read_to_string(dir.join("report.txt")).unwrap();
        for want in [
            "### Claysong version\n\nv3.1.0\n",
            "### Where in the game\n\nForest Village\n",
            "TestGPU, driver 1",
            "TestCPU (8 threads), 16 GB, TestOS",
            "FPS: 120 (default: 60)\nSwitches set (the environment",
            "HOS_SANDBOX=1",
            "claysong_log.1.txt: the run before's log (claysong v3.0.9)",
            "The run before's first sign of trouble: [hos Main] FATAL: lost",
            "picture.png: the game's picture",
            "field:where=ForestFolk%20Forest",
        ] {
            assert!(text.contains(want), "{want:?} not in\n{text}");
        }
        assert_eq!(
            fs::read_to_string(dir.join("claysong_log.txt")).unwrap(),
            "[hos host] claysong v3.1.0\n[hos Main] map: Forest Village\n[hos Main] reading ~/mods/x\n"
        );
        assert!(dir.join("picture.png").is_file() && !again.join("picture.png").exists());
        let _ = fs::remove_dir_all(&game);
    }
}
