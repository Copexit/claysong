//! The home folder and the user's name out of a line: the one rule (the game's C copies of it are gone; its answers
//! below were the C's). The home folder, as a whole, is written `~`
//! (`%USERPROFILE%` on Windows), and the user's name as a folder of any path `<user>` (/run/media/<user>,
//! D:\Users\<user>). The rest of the line stays as it is. A line redacted again comes out the same.

/// A path separator.
pub fn sep(c: u8) -> bool {
    c == b'/' || c == b'\\'
}

/// A character a file or folder name has: a name ends at any other.
fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-' || c >= 0x80
}

/// `what` at `s[at..]` (Windows: either separator for either, ASCII in any case).
fn matches_at(s: &[u8], at: usize, what: &[u8], windows: bool) -> bool {
    if what.is_empty() || at + what.len() > s.len() {
        return false;
    }
    s[at..at + what.len()].iter().zip(what).all(|(&a, &b)| {
        if sep(a) && sep(b) {
            return windows || a == b;
        }
        if windows { a.eq_ignore_ascii_case(&b) } else { a == b }
    })
}

/// `line` with `home` and `user` taken out (either may be empty: nothing of theirs is then taken out).
pub fn line_bytes(line: &[u8], home: &str, user: &str, windows: bool) -> Vec<u8> {
    let mut home = home.as_bytes();
    while home.len() > 1 && sep(home[home.len() - 1]) {
        home = &home[..home.len() - 1];
    }
    let with_home = home.len() > 1;
    let user = user.as_bytes();
    let mut out = Vec::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        // (the home folder as a whole: not inside a longer name, not the end of another path)
        if with_home
            && (i == 0 || (!name_char(line[i - 1]) && !sep(line[i - 1])))
            && matches_at(line, i, home, windows)
            && (i + home.len() >= line.len() || !name_char(line[i + home.len()]))
        {
            out.extend_from_slice(if windows { b"%USERPROFILE%" } else { b"~" });
            i += home.len();
            continue;
        }
        // (the user's name as a folder of any path)
        if !user.is_empty()
            && i > 0
            && sep(line[i - 1])
            && matches_at(line, i, user, windows)
            && (i + user.len() >= line.len() || !name_char(line[i + user.len()]))
        {
            out.extend_from_slice(b"<user>");
            i += user.len();
            continue;
        }
        out.push(line[i]);
        i += 1;
    }
    out
}

/// [`line_bytes`] of a text.
pub fn line(line: &str, home: &str, user: &str, windows: bool) -> String {
    String::from_utf8(line_bytes(line.as_bytes(), home, user, windows))
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Who is left out: this PC's home folder and user name, the one rule of every log and report the builder writes (the
/// game's log as it is copied, build_core::game_log; the builder's own log; the crash and bug reports).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Who {
    /// The home folder.
    pub home: String,
    /// The user's name.
    pub user: String,
    /// The home folder's own name, when it is not the user's (an account renamed, a profile folder named `john.PC`).
    pub folder: String,
    /// Windows: the home folder's short name (`C:\Users\JOHNSM~1`, which `TEMP` often holds), when it differs.
    pub short: String,
    /// Windows' rules (`%USERPROFILE%`, either separator, any case).
    pub windows: bool,
}

impl Who {
    /// From `env`'s `USERPROFILE` and `USERNAME` (`windows`), else `HOME` and `USER` (the home's last folder when `USER`
    /// is not set).
    pub fn from_env(env: impl Fn(&str) -> Option<String>, windows: bool) -> Who {
        let (h, u) = if windows { ("USERPROFILE", "USERNAME") } else { ("HOME", "USER") };
        let home = env(h).unwrap_or_default();
        let leaf = home.trim_end_matches(['/', '\\']);
        let leaf = leaf[leaf.rfind(['/', '\\']).map_or(0, |i| i + 1)..].to_string();
        let user =
            env(u).filter(|u| !u.is_empty()).unwrap_or_else(|| if windows { String::new() } else { leaf.clone() });
        let folder = if leaf.len() >= 2 && leaf != user { leaf } else { String::new() };
        Who { home, user, folder, short: String::new(), windows }
    }

    /// This PC's.
    pub fn here() -> Who {
        let mut w = Who::from_env(|k| std::env::var(k).ok().filter(|v| !v.is_empty()), cfg!(windows));
        w.short = short_name(&w.home).filter(|s| !s.eq_ignore_ascii_case(&w.home)).unwrap_or_default();
        w
    }

    /// `s` with this one's home's short name, its home, the name and the home's own name out.
    pub fn redact(&self, s: &str) -> String {
        // (the short name first: the whole home, matched before it, would leave its `~1` behind)
        let mut out = if self.short.is_empty() { s.to_string() } else { line(s, &self.short, "", self.windows) };
        out = line(&out, &self.home, &self.user, self.windows);
        if !self.folder.is_empty() {
            out = line(&out, "", &self.folder, self.windows);
        }
        out
    }

    /// [`Who::redact`] of bytes (a line need not be UTF-8: a byte that is no letter's stays as it is).
    pub fn redact_bytes(&self, s: &[u8]) -> Vec<u8> {
        let mut out = if self.short.is_empty() { s.to_vec() } else { line_bytes(s, &self.short, "", self.windows) };
        out = line_bytes(&out, &self.home, &self.user, self.windows);
        if !self.folder.is_empty() {
            out = line_bytes(&out, "", &self.folder, self.windows);
        }
        out
    }
}

/// Windows: `path`'s short name (GetShortPathNameW); None elsewhere, or when it has none.
#[cfg(windows)]
#[allow(unsafe_code)]
fn short_name(path: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    if path.is_empty() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut out = [0u16; 1024];
    // SAFETY: a NUL-ended path and a buffer of the size given.
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), out.as_mut_ptr(), out.len() as u32) } as usize;
    (n > 0 && n < out.len()).then(|| String::from_utf16_lossy(&out[..n]))
}

#[cfg(not(windows))]
fn short_name(_: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (input, home, user, windows, what the game's old C rule, claysong_redact_line, wrote for it: each row's answer was
    /// taken from the C, compiled and run on the same input)
    const C_SAID: &[(&str, &str, &str, bool, &str)] = &include!("redact_cases.in");

    #[test]
    fn it_matches_the_c_rule_on_the_same_inputs() {
        for (input, home, user, windows, want) in C_SAID {
            assert_eq!(line(input, home, user, *windows), *want, "{input:?} {home:?} {user:?} {windows}");
        }
    }

    #[test]
    fn who_names_the_home_folder_when_it_is_not_the_user() {
        let env = |k: &str| match k {
            "USERPROFILE" => Some("C:\\Users\\anab".to_string()),
            "USERNAME" => Some("Ana".to_string()),
            _ => None,
        };
        let w = Who::from_env(env, true);
        assert_eq!(w.folder, "anab");
        assert_eq!(w.redact("E:\\Users\\anab\\x and C:\\Users\\anab\\y"), "E:\\Users\\<user>\\x and %USERPROFILE%\\y");
        let w = Who { short: "C:\\Users\\ANAB~1".into(), ..w };
        assert_eq!(w.redact("TEMP=C:\\Users\\ANAB~1\\AppData"), "TEMP=%USERPROFILE%\\AppData");
        let l = Who::from_env(|k| (k == "HOME").then(|| "/home/ana".to_string()), false);
        assert_eq!((l.user.as_str(), l.folder.as_str()), ("ana", ""), "no USER: the home's own name");
        assert_eq!(l.redact_bytes(b"/home/ana/\xff"), b"~/\xff");
    }

    #[test]
    fn a_line_redacted_again_comes_out_the_same() {
        for (input, home, user, windows, _) in C_SAID {
            let once = line(input, home, user, *windows);
            assert_eq!(line(&once, home, user, *windows), once);
        }
    }

    /// What the builder's tee spends on its lines (build_core::game_log: each line of the game's log through this
    /// rule): 100,000 lines of a mod logging every frame, a path under the home in one of ten. Printed for the record;
    /// held under a generous bound.
    #[test]
    fn a_hundred_thousand_lines_a_second_are_cheap() {
        let w = Who { home: "/home/ann".into(), user: "ann".into(), folder: "ann.pc".into(), ..Who::default() };
        let line = b"[mod example] frame 123456: actor 42 at (12.5, 7.25, -3.0), state walking, speed 1.23 - tick ok\n";
        let home = b"[mod example] loaded /home/ann/.local/share/claysong/mods/example/data.json at 12:00:00\n";
        let t = std::time::Instant::now();
        let mut n = 0;
        for k in 0..100_000 {
            n += w.redact_bytes(if k % 10 == 0 { home } else { line }).len();
        }
        let took = t.elapsed();
        eprintln!("redact: 100k lines ({n} bytes) in {took:?}");
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }
}
