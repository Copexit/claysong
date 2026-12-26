//! The rules' Windows front: a request's paths in the service's form (a drive's or a share's whole path, ASCII letters
//! alone folded), CreateFileW's access, share, disposition and flags checked and read as [`Wants`], and the check after
//! an open (what was opened is under its root's real path). The opening is `crate::files_windows`'.

use super::{Access, Ask, Form, Op, Refused, Req, Roots, Wants};
use crate::sandbox_windows::path_norm;

/// A path in the plan's form at most (`SBXW_PATH_MAX`).
const PATH_MAX: usize = 1024;

/// The Windows form: [`norm`]'s paths, [`under`]'s match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Windows;

impl Form for Windows {
    type Path = String;
    const SEP: u8 = b'\\';
    fn under(a: &[u8], b: &[u8]) -> bool {
        under_bytes(a, b)
    }
    fn top(p: &[u8]) -> bool {
        p.len() <= 3
    }
}

fn fold(c: u8) -> u8 {
    c.to_ascii_uppercase()
}

/// Whether a path's part is a DOS device's name (CON, NUL, COM1, LPT1, CONIN$, ... with any extension; the superscript
/// digits Windows takes too).
#[must_use]
pub fn device_name(part: &[u8]) -> bool {
    let mut stem = part.iter().position(|&c| c == b'.').unwrap_or(part.len());
    while stem > 0 && part[stem - 1] == b' ' {
        stem -= 1;
    }
    let s = &part[..stem];
    for n in ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"] {
        if s.len() == n.len() && s.iter().zip(n.bytes()).all(|(&a, b)| fold(a) == b) {
            return true;
        }
    }
    if !(4..=5).contains(&s.len()) {
        return false;
    }
    let (a, b, c) = (fold(s[0]), fold(s[1]), fold(s[2]));
    if !((a == b'C' && b == b'O' && c == b'M') || (a == b'L' && b == b'P' && c == b'T')) {
        return false;
    }
    if s.len() == 4 {
        return s[3].is_ascii_digit();
    }
    s[3] == 0xc2 && matches!(s[4], 0xb9 | 0xb2 | 0xb3)
}

/// `p` in the service's form: the plan's (a drive's whole path), or a share's `\\server\share\...`;
/// never a device's name, a `\\.\` path or a `\\?\` one but a drive's or a UNC's.
#[must_use]
pub fn norm(p: &str) -> Option<String> {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\").or_else(|| p.strip_prefix("//?/UNC/")) {
        if rest.len() + 2 >= PATH_MAX + 2 {
            return None;
        }
        return norm(&format!(r"\\{rest}"));
    }
    if p.starts_with(r"\\.\") || p.starts_with("//./") {
        return None;
    }
    let b = p.as_bytes();
    let unc = b.len() > 2 && matches!(b[0], b'\\' | b'/') && matches!(b[1], b'\\' | b'/') && b[2] != b'?';
    let out = if unc {
        if b.len() >= PATH_MAX {
            return None;
        }
        // (the server's and share's names checked a byte at a time; `seen` ends with the last separator kept)
        let mut seen = String::from(r"\\");
        let mut parts = 0;
        let mut i = 2;
        while i < b.len() {
            let c = if b[i] == b'/' { b'\\' } else { b[i] };
            if c < 0x20 || matches!(c, b'"' | b'<' | b'>' | b'|' | b'*' | b'?' | b':') {
                return None;
            }
            if c == b'\\' {
                if seen.ends_with('\\') {
                    i += 1;
                    continue;
                }
                parts += 1;
                if parts == 2 {
                    break;
                }
            }
            seen.push(if c == b'\\' { '\\' } else { 'x' });
            i += 1;
        }
        // (the names as they came, UTF-8 kept whole, their doubled separators made one)
        let head: String =
            String::from_utf8(p.as_bytes()[..i].iter().map(|&c| if c == b'/' { b'\\' } else { c }).collect()).ok()?;
        let mut out = collapse(&head);
        if out.len() < 5 || parts < 1 {
            return None;
        }
        while out.len() > 2 && out.ends_with('\\') {
            out.pop();
        }
        if !out[2..].contains('\\') {
            return None;
        }
        let rest = if i < b.len() { &p[i + 1..] } else { "" };
        let nrest = path_norm(&format!(r"X:\{rest}"))?;
        if out.len() + nrest.len() - 2 + 1 > PATH_MAX {
            return None;
        }
        if nrest.len() > 3 {
            out.push_str(&nrest[2..]);
        }
        out
    } else {
        path_norm(p)?
    };
    let start = if unc { 2 } else { 3 };
    if out.len() > start && out[start..].split('\\').any(|s| !s.is_empty() && device_name(s.as_bytes())) {
        return None;
    }
    Some(out)
}

/// A share's head with its doubled separators made one (the two leading ones kept).
fn collapse(s: &str) -> String {
    let mut out = String::from(r"\\");
    for c in s[2..].chars() {
        if c == '\\' && out.ends_with('\\') {
            continue;
        }
        out.push(c);
    }
    out
}

/// A path GetFinalPathNameByHandleW gave (`\\?\C:\...`, `\\?\UNC\...`) in the service's form.
#[must_use]
pub fn final_form(p: &str) -> Option<String> {
    if !p.starts_with(r"\\?\") {
        return None;
    }
    norm(p)
}

/// Whether `a` (in the service's form) is `b` or under it; a share's root holds what is below it. Only ASCII letters are
/// folded: NTFS folds others too (`É`, `é`), so a name that differs from a root's in a non-ASCII letter's case is not
/// under it. That fails closed (a refusal, never a wider grant); docs/dev/reference/sandbox.md, "Windows".
#[must_use]
pub fn under(a: &str, b: &str) -> bool {
    under_bytes(a.as_bytes(), b.as_bytes())
}

fn under_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() < b.len() || !a.iter().zip(b).all(|(&x, &y)| fold(x) == fold(y)) {
        return false;
    }
    a.len() == b.len() || a[b.len()] == b'\\' || (b.len() == 3 && b[1] == b':' && b[2] == b'\\')
}

/// A path's parent's length: 0 for a root with no parent.
#[must_use]
pub fn parent_len(norm: &str) -> usize {
    match norm.rfind('\\') {
        None => 0,
        Some(2) if norm.as_bytes()[1] == b':' => 3,
        Some(k) => k,
    }
}

/// What an open of a read root may ask.
pub const READ_SET: u32 = 0x0012_0089;
/// What an open of a write root may ask.
pub const WRITE_SET: u32 = 0x0013_019f;
/// A folder's handle given.
pub const DIR_SET: u32 = 0x0010_0081;
/// DELETE.
pub const ACCESS_DELETE: u32 = 0x0001_0000;
/// The plain attributes passed on.
pub const ATTRS_OK: u32 = 0x0000_01a7;
/// The flags passed on.
pub const FLAGS_OK: u32 = 0xfe20_0000;
/// FILE_FLAG_DELETE_ON_CLOSE.
pub const DELETE_ON_CLOSE: u32 = 0x0400_0000;
/// The data's, the attributes' and the extended attributes' reads.
const READ_BITS: u32 = 0x0000_0089;

/// GENERIC_* made the file's own bits; `None` when the request asks for what is never given.
#[must_use]
pub fn access_map(a: u32) -> Option<u32> {
    if a & (0x1000_0000 | 0x0200_0000 | 0x0100_0000 | 0x0004_0000 | 0x0008_0000) != 0 {
        return None;
    }
    let mut m = a & 0x0000_ffff & !0x20;
    m |= a & 0x001f_0000 & !0x000c_0000;
    if a & 0x8000_0000 != 0 {
        m |= 0x0012_0089;
    }
    if a & 0x4000_0000 != 0 {
        m |= 0x0012_0116;
    }
    if a & 0x2000_0000 != 0 {
        m |= 0x0012_0080;
    }
    if m & !WRITE_SET != 0 {
        return None;
    }
    Some(m | 0x0010_0000)
}

/// An open's wants: `m` an access [`access_map`] gave, CreateFileW's disposition (1..5) and flags.
#[must_use]
pub fn wants(m: u32, disp: u32, flags: u32) -> Wants {
    let mut w = Wants::default();
    for (on, want) in [
        (m & READ_BITS != 0, Wants::READ),
        (m & !READ_SET & !ACCESS_DELETE != 0, Wants::WRITE),
        (m & ACCESS_DELETE != 0 || flags & DELETE_ON_CLOSE != 0, Wants::DELETE),
        (matches!(disp, 1 | 2 | 4), Wants::CREATE), // (CREATE_NEW, CREATE_ALWAYS, OPEN_ALWAYS)
        (disp == 1, Wants::NEW),
        (matches!(disp, 2 | 5), Wants::TRUNCATE), // (CREATE_ALWAYS, TRUNCATE_EXISTING)
    ] {
        if on {
            w |= want;
        }
    }
    w
}

/// A payload as a request whose paths are UTF-8 (`None`: it breaks the form, [`Req::parse`]).
#[must_use]
pub fn parse(p: &[u8]) -> Option<Req> {
    Req::parse(p).filter(|q| std::str::from_utf8(&q.path).is_ok() && std::str::from_utf8(&q.path2).is_ok())
}

/// The decision on a Windows request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The path in the service's form.
    pub norm: String,
    /// Its root.
    pub root: usize,
    /// RENAME's target in the service's form, and its root.
    pub to: Option<(String, usize)>,
    /// What an OPEN's handle carries.
    pub access: u32,
}

/// The decision on a request ([`parse`]'s): its paths in the service's form, an OPEN's args checked and read as its
/// wants (`Frame`: none CreateFileW takes), RENAME's flag 0 or 1, then the rules' ([`super::decide`]).
pub fn decide(rs: &Roots<Windows>, q: &Req) -> Result<Decision, Refused> {
    let text = |p: &[u8]| std::str::from_utf8(p).ok().and_then(norm).ok_or(Refused::Policy);
    let n = text(&q.path)?;
    // (outside every root: refused as not allowed, whatever the args, as before)
    rs.of(n.as_bytes()).ok_or(Refused::Policy)?;
    let [access, share, disp, flags] = q.args;
    let (want, access) = match q.op {
        Op::Open => {
            let m = access_map(access).ok_or(Refused::Frame)?;
            if !(1..=5).contains(&disp) || share & !7 != 0 {
                return Err(Refused::Frame);
            }
            if flags & 0xffff & !ATTRS_OK != 0 || flags & 0xffff_0000 & !FLAGS_OK != 0 {
                return Err(Refused::Frame);
            }
            (wants(m, disp, flags), m)
        }
        Op::Rename if access > 1 => return Err(Refused::Policy),
        _ => (Wants::default(), 0),
    };
    let to = if q.op == Op::Rename { Some(text(&q.path2)?) } else { None };
    let d =
        super::decide(rs, &Ask { op: q.op, wants: want, path: n.as_bytes(), to: to.as_deref().map(str::as_bytes) })?;
    Ok(Decision { norm: n, root: d.root, to: to.zip(d.to), access })
}

/// The check after the open: what was opened (its final path, in the service's form) is under its root's real path
/// (`real`, GetFinalPathNameByHandleW's when the root was added), and a file root's is that file.
#[must_use]
pub fn final_ok(access: Access, real: &str, final_norm: &str) -> bool {
    if final_norm.is_empty() {
        return false;
    }
    let file = |p: &str| under(p, real) && under(real, p);
    let stand_in = access == Access::FileWrite
        && final_norm.len() == real.len() + super::STAND_IN.len()
        && final_norm.is_char_boundary(real.len())
        && final_norm.as_bytes()[real.len()..].eq_ignore_ascii_case(super::STAND_IN)
        && file(&final_norm[..real.len()]);
    stand_in || under(final_norm, real) && (!access.is_file() || under(real, final_norm))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(op: u8, access: u32, disp: u32, flags: u32, a: &str, b: &str) -> Req {
        Req { op: Op::of(op).unwrap(), args: [access, 7, disp, flags], path: a.into(), path2: b.into() }
    }
    fn roots(list: &[(&str, Access)]) -> Roots<Windows> {
        let mut rs = Roots::default();
        for &(p, a) in list {
            assert!(rs.add(norm(p).unwrap(), a), "{p}");
        }
        rs
    }

    #[test]
    fn paths_take_the_services_form() {
        assert_eq!(norm("c:/Games//Claysong/").as_deref(), Some(r"C:\Games\Claysong"));
        assert_eq!(norm(r"\\?\D:\x\y").as_deref(), Some(r"D:\x\y"));
        assert_eq!(norm(r"\\nas\games\Claysong\save").as_deref(), Some(r"\\nas\games\Claysong\save"));
        assert_eq!(norm("//nas/games/").as_deref(), Some(r"\\nas\games"));
        assert_eq!(norm(r"\\?\UNC\nas\games\a").as_deref(), Some(r"\\nas\games\a"));
        for bad in [
            r"\\nas",
            r"\\nas\",
            r"games\x",
            r"\games\x",
            "C:games",
            r"C:\G\cache\..\image.bin",
            r"C:\G\..",
            r"\\nas\games\..\other",
            r"C:\G\.\x",
            r"C:\G\cache\a.bin:evil",
            r"C:\G\cache.",
            r"C:\G\cache \x",
            r"C:\G\CON",
            r"C:\G\cache\nul.txt",
            r"C:\G\com1",
            r"\\.\C:\x",
            r"\\.\pipe\claysong",
            r"C:\G\*",
            r"C:\G\a?b",
            r"C:\G\cache\a.bin::$DATA",
            r"\\nas\games\a:b",
            r"C:\G\Lpt9.log",
            r"C:\G\AUX .log",
            r"C:\G\conin$",
            "C:\\G\\COM\u{b9}",
            "//./PhysicalDrive0",
            r#"C:\G\a"b"#,
            r"C:\G\a|b",
        ] {
            assert_eq!(norm(bad), None, "{bad}");
        }
        assert_eq!(norm(r"C:\G\console").as_deref(), Some(r"C:\G\console"));
        assert_eq!(norm(r"C:\G\com10").as_deref(), Some(r"C:\G\com10"));
        assert_eq!(norm(r"C:\G\nully.txt").as_deref(), Some(r"C:\G\nully.txt"));
        assert_eq!(norm(r"C:\G\COM").as_deref(), Some(r"C:\G\COM"));
        assert_eq!(final_form(r"\\?\C:\Games\Claysong\cache\a").as_deref(), Some(r"C:\Games\Claysong\cache\a"));
        assert_eq!(final_form(r"\\?\UNC\nas\games\a").as_deref(), Some(r"\\nas\games\a"));
        assert!(final_form(r"C:\x").is_none() && final_form(r"\\?\Volume{1234}\x").is_none());
        assert!(
            under(r"C:\Games\a", r"C:\games") && under(r"C:\Games", r"C:\Games") && !under(r"C:\Gamesx", r"C:\Games")
        );
        assert!(!under(r"C:\Game", r"C:\Games") && under(r"\\nas\games\a", r"\\NAS\Games"));
        assert!(!under(r"\\nas\games2", r"\\nas\games"));
        assert_eq!((parent_len(r"C:\a\b"), parent_len(r"C:\a"), parent_len(r"\\n\s\x")), (4, 3, 5));
    }

    /// The confined game's file layer hands on a path with Windows' extended-length prefix (Rust's form past MAX_PATH,
    /// host/hos_file_windows.c's whole_utf8). Under the prefix Windows takes a name as it is (`..`, a trailing dot or
    /// space, `:` are names), so each of those stays refused in that form too, never read as the plain path's meaning;
    /// and a `\\?\` path that is not a drive's or a share's (a volume's, the object namespace's) is none of the service's.
    #[test]
    fn the_extended_length_form_keeps_every_refusal() {
        for bad in [
            r"\\?\C:\G\cache\..\image.bin",
            r"\\?\C:\G\..",
            r"\\?\C:\G\.\x",
            r"\\?\C:\G\cache\a.bin:evil",
            r"\\?\C:\G\cache.",
            r"\\?\C:\G\cache \x",
            r"\\?\C:\G\CON",
            r"\\?\C:\G\cache\nul.txt",
            r"\\?\C:\G\*",
            r"\\?\UNC\nas\games\..\other",
            r"\\?\UNC\nas\games\x.bin:evil",
            r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\x",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
            r"\\?\pipe\claysong",
        ] {
            assert_eq!(norm(bad), None, "{bad}");
        }
        assert_eq!(norm(r"\\?\C:\G\cache\x.bin").as_deref(), Some(r"C:\G\cache\x.bin"));
    }

    #[test]
    fn a_request_s_paths_are_utf8_or_it_breaks_the_form() {
        let ok = q(1, 0x8000_0000, 3, 0, r"C:\G\x", "").put().unwrap();
        assert!(parse(&ok).is_some());
        let mut bad = ok.clone();
        bad[super::super::HEAD + 3] = 0xff;
        assert!(parse(&bad).is_none() && Req::parse(&bad).is_some());
    }

    /// A folder served as listed (`FileRead`, as NVIDIA's models folder is for Streamline): what it is and its names, by
    /// each form Streamline asks in; nothing in it, beside it or above it, nothing written, made, removed or renamed.
    #[test]
    fn a_listed_folder_gives_nothing_in_it() {
        let models = r"C:\ProgramData\NVIDIA\NGX\models";
        let rs = roots(&[(models, Access::FileRead), (r"C:\G\cache", Access::Write)]);
        let d = |op, a, disp, flags, p: &str, p2: &str| decide(&rs, &q(op, a, disp, flags, p, p2));
        let (gr, gw, dir) = (0x8000_0000u32, 0x4000_0000u32, 0x0200_0000u32);
        for form in [models, r"C:\ProgramData\NVIDIA/NGX/models/", r"c:\programdata\nvidia\ngx\MODELS"] {
            assert!(d(1, 0x80, 3, dir, form, "").is_ok(), "{form}: its attributes");
        }
        assert!(d(7, 0, 0, 0, models, "").is_ok() && d(2, 0, 0, 0, models, "").is_ok(), "listed, and what it is");
        for p in [
            r"C:\ProgramData\NVIDIA\NGX\models\dlss\x.bin",
            r"C:\ProgramData\NVIDIA\NGX\models\nvngx_dlss.dll",
            r"C:\ProgramData\NVIDIA\NGX\models2",
            r"C:\ProgramData\NVIDIA\NGX",
            r"C:\ProgramData\NVIDIA",
            r"C:\ProgramData",
            r"C:\ProgramData\NVIDIA\NGX\models\..\..\x",
            r"C:\ProgramData\NVIDIA\NGX\models:s",
        ] {
            for op in [1, 2, 7] {
                assert!(d(op, gr, 3, dir, p, "").is_err(), "{op} {p}");
            }
        }
        assert!(d(1, gw, 3, dir, models, "").is_err() && d(1, gr | gw, 3, dir, models, "").is_err(), "not written");
        assert!(d(1, ACCESS_DELETE, 3, dir, models, "").is_err(), "not removed");
        assert!(d(3, 0, 0, 0, r"C:\ProgramData\NVIDIA\NGX\models\new", "").is_err(), "nothing made in it");
        assert!(d(4, 0, 0, 0, models, "").is_err() && d(5, 0, 0, 0, models, "").is_err());
        assert!(d(6, 1, 0, 0, r"C:\G\cache\a.dll", r"C:\ProgramData\NVIDIA\NGX\models\a.dll").is_err(), "no rename in");
        assert!(d(6, 1, 0, 0, models, r"C:\G\cache\m").is_err(), "nor out");
    }

    #[test]
    fn createfile_s_args_are_read_as_wants() {
        let (gr, gw) = (0x8000_0000u32, 0x4000_0000u32);
        let w = |a, disp, flags| wants(access_map(a).unwrap(), disp, flags);
        assert_eq!(w(gr, 3, 0), Wants::READ);
        assert_eq!(w(0x80, 3, 0), Wants::READ, "attributes alone");
        assert_eq!(w(0x0010_0000, 3, 0), Wants::default(), "SYNCHRONIZE alone");
        assert_eq!(w(gr | gw, 3, 0), Wants::READ | Wants::WRITE);
        assert_eq!(w(0x100, 3, 0), Wants::WRITE, "FILE_WRITE_ATTRIBUTES");
        assert_eq!(w(ACCESS_DELETE, 3, 0), Wants::DELETE);
        assert_eq!(w(gr, 3, DELETE_ON_CLOSE), Wants::READ | Wants::DELETE);
        assert_eq!(w(gw, 1, 0), Wants::WRITE | Wants::CREATE | Wants::NEW, "CREATE_NEW");
        assert_eq!(w(gw, 2, 0), Wants::WRITE | Wants::CREATE | Wants::TRUNCATE, "CREATE_ALWAYS");
        assert_eq!(w(gr, 4, 0), Wants::READ | Wants::CREATE, "OPEN_ALWAYS");
        assert_eq!(w(gw, 5, 0), Wants::WRITE | Wants::TRUNCATE, "TRUNCATE_EXISTING");
        for a in [0x4_0000u32, 0x8_0000, 0x0100_0000, 0x0200_0000, 0x1000_0000] {
            assert_eq!(access_map(a), None, "{a:#x} never given");
        }
    }

    /// The vectors of the C rules' test (tests/test_broker_files.py, gone with host/broker_files.h), and the Windows
    /// form's own: CreateFileW's args, a junctioned root's real path, a share's root.
    #[test]
    fn windows_requests_decided() {
        let rs = roots(&[
            (r"D:\Games\Claysong", Access::Read),
            (r"D:\Games\Claysong\cache", Access::Write),
            (r"C:\Users\p\AppData\Roaming\Claysong", Access::FileRead),
            (r"C:\Users\p\AppData\Roaming\Claysong\save", Access::Write),
            (r"D:\Games\Claysong\language.txt", Access::FileWrite),
            (r"\\nas\saves\p", Access::Write),
        ]);
        assert!(!Roots::<Windows>::default().add(r"C:\".into(), Access::Read), "a drive's root never a root");
        assert_eq!(rs.of(br"C:\Users\p\AppData\Roaming\Claysong"), Some(2), "a folder listed");
        assert_eq!(rs.of(br"\\nas\saves\p\a.sav"), Some(5), "a share's root");
        assert_eq!(rs.of(br"d:\games\claysong\CACHE\a"), Some(1), "ASCII letters folded");
        assert!(final_ok(Access::Write, r"E:\Real\Claysong\cache", r"E:\Real\Claysong\cache\a.bin"));
        assert!(!final_ok(Access::Write, r"E:\Real\Claysong\cache", r"E:\Elsewhere\a.bin"));
        assert!(!final_ok(Access::Write, r"E:\Real\Claysong\cache", r"D:\Games\Claysong\cache\a.bin"));
        assert!(final_ok(Access::FileWrite, r"E:\Real\Claysong\language.txt", r"E:\Real\Claysong\language.txt"));
        assert!(!final_ok(Access::FileWrite, r"E:\Real\Claysong\language.txt", r"E:\Real\Claysong\language.txt2"));
        assert!(!final_ok(Access::FileWrite, r"E:\Real\Claysong\language.txt", ""));
        assert!(final_ok(Access::FileWrite, r"E:\Real\Claysong\language.txt", r"E:\Real\Claysong\language.txt.hosnew"));
        assert!(!final_ok(Access::FileRead, r"E:\Real\Claysong\list.txt", r"E:\Real\Claysong\list.txt.hosnew"));
        assert!(!final_ok(
            Access::FileWrite,
            r"E:\Real\Claysong\language.txt",
            r"E:\Real\Claysong\language.txt.hosnex"
        ));

        let (gr, gw) = (0x8000_0000u32, 0x4000_0000u32);
        let d = |op, access, disp, flags, a: &str, b: &str| decide(&rs, &q(op, access, disp, flags, a, b));
        let (img, cache, lang) =
            (r"D:\Games\Claysong\image.bin", r"D:\Games\Claysong\cache\p.bin", r"D:\Games\Claysong\language.txt");
        assert_eq!(d(1, gr, 3, 0, img, "").map(|d| d.access), Ok(0x0012_0089));
        assert_eq!(d(1, gr | gw, 2, 0x80, cache, "").map(|d| (d.root, d.access)), Ok((1, 0x0012_019f)));
        let new = r"D:\Games\Claysong\new.txt";
        assert_eq!(d(1, gr, 2, 0, new, "").err(), Some(Refused::Policy), "create in the game folder");
        assert_eq!(d(1, gr, 4, 0, new, "").err(), Some(Refused::Policy));
        assert_eq!(d(1, ACCESS_DELETE, 3, 0, img, "").err(), Some(Refused::Policy), "DELETE in the game folder");
        assert_eq!(d(1, gr, 3, DELETE_ON_CLOSE, img, "").err(), Some(Refused::Policy));
        assert!(
            d(1, gw | ACCESS_DELETE, 1, DELETE_ON_CLOSE | 0x100, cache, "").is_ok(),
            "delete-on-close in the cache"
        );
        assert_eq!(d(1, ACCESS_DELETE, 3, 0x0200_0000, r"D:\Games\Claysong\cache", "").err(), Some(Refused::Policy));
        assert!(d(1, gr | gw, 4, 0, lang, "").is_ok() && d(1, gw, 5, 0, lang, "").is_ok(), "language.txt in place");
        assert_eq!(d(1, gw | ACCESS_DELETE, 3, 0, lang, "").err(), Some(Refused::Policy));
        assert_eq!(d(4, 0, 0, 0, lang, "").err(), Some(Refused::Policy));
        for a in [0x4_0000u32, 0x8_0000, 0x0100_0000, 0x0200_0000, 0x1000_0000] {
            assert_eq!(d(1, a, 3, 0, cache, "").err(), Some(Refused::Frame), "{a:#x}");
        }
        assert!(d(1, 0x21, 3, 0, img, "").is_ok_and(|x| x.access & 0x20 == 0), "FILE_EXECUTE dropped");
        assert!(d(1, 0x2000_0000, 3, 0, img, "").is_ok_and(|x| x.access & 0x20 == 0));
        assert_eq!(d(1, gr, 0, 0, img, "").err(), Some(Refused::Frame), "a disposition out of range");
        assert_eq!(d(1, gr, 6, 0, img, "").err(), Some(Refused::Frame));
        for f in [0x0010_0000u32, 0x0100_0000, 0x8] {
            assert_eq!(d(1, gr, 3, f, img, "").err(), Some(Refused::Frame), "an unknown flag {f:#x}");
        }
        assert!(d(1, gr, 3, 0x0200_0000 | 0x0020_0000 | 0x0800_0000 | 0x80, img, "").is_ok(), "CRT's and Rust's flags");
        let mut share = q(1, gr, 3, 0, img, "");
        share.args[1] = 8;
        assert_eq!(decide(&rs, &share).err(), Some(Refused::Frame), "an unknown share bit");
        assert_eq!(d(1, gr, 3, 0, r"C:\Windows\win.ini", "").err(), Some(Refused::Policy), "outside every root");
        assert_eq!(
            d(1, 0x0100_0000, 6, 0x8, r"C:\Windows\win.ini", "").err(),
            Some(Refused::Policy),
            "and args no call takes"
        );
        assert_eq!(d(2, 0, 0, 0, r"C:\Users\p\Documents\x", "").err(), Some(Refused::Policy));
        assert_eq!(d(1, gr, 3, 0, r"D:\Games\Claysong\cache\..\..\..\Windows", "").err(), Some(Refused::Policy));
        assert_eq!(d(1, gr | gw, 2, 0, r"D:\Games\Claysong\cache\a:s", "").err(), Some(Refused::Policy));
        assert!(d(2, 0, 0, 0, img, "").is_ok() && d(7, 0, 0, 0, r"D:\Games\Claysong", "").is_ok());
        assert!(d(7, 0, 0, 0, r"C:\Users\p\AppData\Roaming\Claysong", "").is_ok(), "a folder listed");
        assert!(d(3, 0, 0, 0, r"D:\Games\Claysong\cache\sub", "").is_ok(), "mkdir in a write root");
        assert_eq!(d(3, 0, 0, 0, r"D:\Games\Claysong\sub", "").err(), Some(Refused::Policy));
        assert_eq!(d(3, 0, 0, 0, r"C:\Users\p\AppData\Roaming\Claysong\launcher", "").err(), Some(Refused::Policy));
        assert!(d(4, 0, 0, 0, cache, "").is_ok());
        assert_eq!(d(5, 0, 0, 0, r"D:\Games\Claysong\cache", "").err(), Some(Refused::Policy));
        assert_eq!(d(4, 0, 0, 0, img, "").err(), Some(Refused::Policy));
        let ren = d(6, 1, 0, 0, r"D:\Games\Claysong\cache\a.tmp", cache).unwrap();
        assert_eq!((ren.root, ren.to), (1, Some((cache.to_owned(), 1))), "rename within write roots");
        assert!(d(6, 0, 0, 0, cache, r"C:\Users\p\AppData\Roaming\Claysong\save\x").is_ok());
        assert!(d(6, 0, 0, 0, r"\\nas\saves\p\a", cache).is_ok(), "from a share's root");
        for to in [img, r"C:\Windows\x", lang, r"D:\Games\Claysong\cache"] {
            assert_eq!(d(6, 1, 0, 0, cache, to).err(), Some(Refused::Policy), "rename onto {to}");
        }
        assert_eq!(d(6, 1, 0, 0, img, cache).err(), Some(Refused::Policy), "rename out of a read root");
        assert_eq!(
            d(6, 2, 0, 0, r"D:\Games\Claysong\cache\a.tmp", cache).err(),
            Some(Refused::Policy),
            "a flag past 1"
        );
    }
}
