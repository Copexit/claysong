//! The user folder and the save folder of a start of the game: the builder's choice, made on every start, confined or
//! not, and said in `hello` (crate::channel::Start's `user` and `saves`). The game works neither out itself
//! (host/hos_main.c `user_dir_early`, host/nn_fs.c `hos_save_dir_choose` take what the builder said).
//!
//! The user folder: `--user` (relative to the game folder for a game started with nothing beside its image.bin, as
//! the game's start goes there; else to the working folder); a game started with an image named, the working folder's
//! `user/`; a game started with nothing, `$XDG_DATA_HOME/claysong` (`~/.local/share/claysong`) or `%APPDATA%\Claysong`,
//! the folder the Claysong Launcher gives every build, so a rebuilt or updated game folder still finds its saves.
//!
//! A `user/` folder beside the game's program from before is moved there the first time, entry by entry ([`settle`]):
//! each copied whole into the new place under `.moving-<name>`, then the names of the move written (`.moving-names`),
//! then each copy renamed to its name, then the list renamed `.moved-names` (the move's commit), and only then the old
//! entries deleted. A start cut at any point (the PC lost power, the builder killed) leaves every save in the place the
//! next start uses: one that finds `.moved-names` finishes the deletion and uses the new place; one that finds
//! `.moving-names` takes the copies it names out of the new place (the old place still has every entry); every
//! `.moving-*` a cut copy left goes. Anything that cannot be moved keeps the old place, and so does any entry of the
//! same name the new place has already (a launcher's saves there: the two are never mixed). A `user/` that is a symlink
//! is the player's choice of place and is used as it is; one with a save's journal not finished stays until the save
//! has been mounted again. (Linux) A symlink in it, to saves the player keeps elsewhere, is made again in the new place,
//! to the same folder (an entry that moves too: where it will be), and never entered. (Windows) An entry with a symlink
//! or a junction in it is not made again: the old place keeps every entry.
//!
//! The save folder: the profile's `saves/` (`LONGSHOT_PROFILE`), made with its `save/`, `save-work/` and `modstore/`
//! and written to once, or refused (the game then does not start: it never falls back to the user folder's saves,
//! which may be another profile's). As host/save_dir.h `hos_save_dir_check_from` (which a mod's save profile still
//! uses).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The move's copies' names in the new place: `.moving-<name>`.
const MOVING: &str = ".moving-";
/// The names of a move while it renames them in.
const MOVING_LIST: &str = ".moving-names";
/// The names of a move that committed.
const MOVED_LIST: &str = ".moved-names";

/// What a start's arguments say of the folders (host/hos_main.c's reading of them).
#[derive(Debug, Default)]
struct Args {
    user: Option<OsString>,
    image: bool,
    prepare: bool,
}

fn args_of(args: &[OsString]) -> Args {
    let mut a = Args::default();
    let mut it = args.iter().enumerate();
    while let Some((i, x)) = it.next() {
        let s = x.to_string_lossy();
        if i == 0 && s == "--prepare-shaders" {
            a.prepare = true;
            continue;
        }
        let takes = matches!(
            s.as_ref(),
            "--romfs"
                | "--compile-shaders"
                | "--prepare-journal"
                | "--prepare-from"
                | "--prepare-skip"
                | "--prepare-entry-limit"
                | "--set"
                | "--settings"
        );
        if s == "--user" {
            a.user = it.next().map(|(_, v)| v.clone());
        } else if takes {
            it.next();
        } else if s == "--trace" || s.starts_with("--set=") || s.starts_with("--settings=") {
        } else if !a.image {
            a.image = true;
        }
    }
    a
}

fn whole(p: &OsStr, base: &Path) -> PathBuf {
    let p = base.join(p);
    std::path::absolute(&p).unwrap_or(p)
}

/// The place the saves of a game started with nothing are kept: `<data>/claysong` (Linux: `$XDG_DATA_HOME` when a whole
/// path, else `~/.local/share`) or `%APPDATA%\Claysong` (a drive's or a share's path); `None` when there is none.
fn new_place(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        let a = set("APPDATA")?;
        let b = a.as_os_str().as_encoded_bytes();
        let whole = (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
            || b.starts_with(br"\\");
        return whole.then(|| a.join("Claysong"));
    }
    let data = set("XDG_DATA_HOME")
        .filter(|d| d.is_absolute())
        .or_else(|| set("HOME").filter(|h| h.is_absolute()).map(|h| h.join(".local/share")))?;
    Some(data.join("claysong"))
}

/// The user folder of the start of `program` with `args` in `cwd` (its environment `get`): `None` for the build's
/// shader preparation, which keeps no saves. With `settle`, an older build's `user/` beside the program is moved into
/// the new place first ([`settle`]); without, the place is the one a start that settled uses (the sandbox's plans,
/// after the channel's start has settled it).
pub fn user_of(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    get: &dyn Fn(&str) -> Option<OsString>,
    do_settle: bool,
    notes: &mut Vec<String>,
) -> Option<PathBuf> {
    let a = args_of(args);
    if a.prepare {
        return None;
    }
    let exe = whole(program.as_os_str(), cwd);
    let exe = if cfg!(windows) { exe } else { exe.canonicalize().unwrap_or(exe) };
    let game = exe.parent()?.to_path_buf();
    let beside = !a.image && (game.join("image.bin").exists() || game.join("data/image.bin").exists());
    if let Some(u) = &a.user {
        return Some(whole(u, if a.image { cwd } else { &game }));
    }
    if !beside {
        return Some(whole(OsStr::new("user"), if a.image { cwd } else { &game }));
    }
    let old = game.join("user");
    let Some(new) = new_place(get) else { return Some(old) };
    Some(if do_settle { settle(&old, &new, notes, &mut |_| false) } else { decided(&old, &new) })
}

/// Whether a save's journal is not finished in `user` (its `save-work/` has a `.journal`, or cannot be read).
fn journal_pending(user: &Path) -> bool {
    match std::fs::read_dir(user.join("save-work")) {
        Ok(rd) => rd.flatten().any(|e| e.file_name().as_encoded_bytes().ends_with(b".journal")),
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::NotFound),
    }
}

/// A symlink (Windows: a symlink or a junction, any reparse point).
fn is_symlink_or_junction(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            m.file_attributes() & 0x400 != 0
        }
        #[cfg(not(windows))]
        {
            m.file_type().is_symlink()
        }
    })
}

fn there(p: &Path) -> bool {
    p.exists() || is_symlink_or_junction(p)
}

/// The place a start that settled `old` into `new` uses, nothing changed: what [`settle`] chose.
fn decided(old: &Path, new: &Path) -> PathBuf {
    if is_symlink_or_junction(old) || journal_pending(old) {
        return old.to_path_buf();
    }
    if new.join(MOVED_LIST).exists() || entries(old).is_empty() {
        return new.to_path_buf();
    }
    old.to_path_buf()
}

/// The entries a move takes from `old`: every one but `save-work/` (the saves' work copies, made again where they go).
fn entries(old: &Path) -> Vec<OsString> {
    let mut v: Vec<OsString> = std::fs::read_dir(old)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n != "save-work")
        .collect();
    v.sort();
    v
}

/// The names a move's list holds, one a line; none that leads out (`.`, `..`, a separator).
fn listed(list: &Path) -> Vec<OsString> {
    let Ok(text) = std::fs::read(list) else { return Vec::new() };
    text.split(|c| *c == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty() && *l != b"." && *l != b".." && !l.iter().any(|c| matches!(c, b'/' | b'\\')))
        .map(os_of)
        .collect()
}

/// A name from bytes this module wrote (Linux: any bytes; Windows: UTF-8, a name that is not taken as near as can be).
fn os_of(b: &[u8]) -> OsString {
    #[cfg(unix)]
    return <OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b).to_owned();
    #[cfg(not(unix))]
    return String::from_utf8_lossy(b).into_owned().into();
}

/// `p` gone: a folder with all in it, a symlink alone (what it names stays).
fn gone(p: &Path) {
    if p.is_dir() && !is_symlink_or_junction(p) {
        let _ = std::fs::remove_dir_all(p);
    } else {
        let _ = std::fs::remove_file(p);
        #[cfg(windows)]
        let _ = std::fs::remove_dir(p); // (a junction, or a symlink to a folder)
    }
}

fn clear_moving(new: &Path) {
    for e in std::fs::read_dir(new).into_iter().flatten().flatten() {
        if e.file_name().as_encoded_bytes().starts_with(MOVING.as_bytes()) {
            gone(&e.path());
        }
    }
}

/// (Windows) Whether `p` is or holds a symlink: such an entry is not made again, and the old place keeps every entry.
#[cfg(windows)]
fn has_symlink(p: &Path) -> bool {
    is_symlink_or_junction(p) || (p.is_dir() && std::fs::read_dir(p).into_iter().flatten().flatten().any(|e| has_symlink(&e.path())))
}

/// (Linux) A symlink copied: to what it names, in full (one that names nothing: as written), an entry of the old place's
/// named where it will be.
#[cfg(not(windows))]
fn copy_symlink(from: &Path, to: &Path, old: &[&Path], new: &Path) -> bool {
    let target = std::fs::canonicalize(from).or_else(|_| std::fs::read_link(from));
    let Ok(mut target) = target else { return false };
    if let Some(rest) = old.iter().find_map(|o| target.strip_prefix(o).ok().map(Path::to_path_buf)) {
        target = new.join(rest);
    }
    std::os::unix::fs::symlink(&target, to).is_ok()
}

/// `from` copied whole to `to`: a folder with all in it, each file flushed to the disk.
fn copy_tree(from: &Path, to: &Path, old: &[&Path], new: &Path) -> bool {
    if is_symlink_or_junction(from) {
        #[cfg(not(windows))]
        return copy_symlink(from, to, old, new);
        #[cfg(windows)]
        return {
            let _ = (old, new);
            false
        };
    }
    if !from.is_dir() {
        return std::fs::copy(from, to).is_ok() && flush(to).is_ok();
    }
    if std::fs::create_dir(to).is_err() && !to.is_dir() {
        return false;
    }
    std::fs::read_dir(from)
        .into_iter()
        .flatten()
        .flatten()
        .all(|e| copy_tree(&e.path(), &to.join(e.file_name()), old, new))
}

/// `to`, a file just copied, made lasting on the disk. Windows flushes a file only through a handle that may write it
/// (FlushFileBuffers), and its copy keeps a read-only file's attribute: such a copy is made writable for the flush, then
/// read-only again.
fn flush(to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let was = std::fs::metadata(to)?.permissions();
        if was.readonly() {
            let mut writable = was.clone();
            #[allow(clippy::permissions_set_readonly_false)] // (Windows' read-only attribute alone, for the flush)
            writable.set_readonly(false);
            std::fs::set_permissions(to, writable)?;
        }
        let flushed = std::fs::OpenOptions::new().write(true).open(to).and_then(|f| f.sync_all());
        if was.readonly() {
            std::fs::set_permissions(to, was)?;
        }
        flushed
    }
    #[cfg(not(windows))]
    std::fs::File::open(to)?.sync_all()
}

/// `dir`'s entries made lasting on the disk (a rename into it).
fn sync_folder(dir: &Path) {
    #[cfg(not(windows))]
    if let Ok(f) = std::fs::File::open(dir) {
        let _ = f.sync_all();
    }
    #[cfg(windows)]
    let _ = dir;
}

/// An older build's user folder `old` moved into `new` ([the module](self)), the place the saves are then kept in
/// returned: `new`, or `old` when it is a symlink, has a save's journal not finished, holds what cannot be moved or what
/// `new` has already. `cut(step)` (the tests') ends the move there, as a start killed at that step.
pub fn settle(old: &Path, new: &Path, notes: &mut Vec<String>, cut: &mut dyn FnMut(&str) -> bool) -> PathBuf {
    let keep = || old.to_path_buf();
    if is_symlink_or_junction(old) || journal_pending(old) {
        return keep();
    }
    let _ = std::fs::create_dir_all(new);
    if !new.is_dir() {
        return keep();
    }
    // (a move that committed, cut before the old place's entries were all deleted: the new place is the saves' place)
    let moved = new.join(MOVED_LIST);
    if moved.exists() {
        let mut left = 0;
        for name in listed(&moved) {
            let o = old.join(&name);
            gone(&o);
            left += usize::from(there(&o));
        }
        if left == 0 {
            let _ = std::fs::remove_file(&moved);
            let _ = std::fs::remove_dir(old.join("save-work"));
            let _ = std::fs::remove_dir(old);
        } else {
            notes.push(format!(
                "saves: {left} of {}'s moved entries could not be deleted yet: tried again at the next start",
                old.display()
            ));
        }
        clear_moving(new);
        return new.to_path_buf();
    }
    // (a move cut before its commit: its copies out of the new place, the old place has every entry)
    let moving = new.join(MOVING_LIST);
    if moving.exists() {
        for name in listed(&moving) {
            if there(&old.join(&name)) {
                gone(&new.join(&name));
            }
        }
        let _ = std::fs::remove_file(&moving);
    }
    clear_moving(new);
    let names = entries(old);
    if names.is_empty() {
        let _ = std::fs::remove_dir(old.join("save-work"));
        let _ = std::fs::remove_dir(old);
        return new.to_path_buf();
    }
    // (looked at first: an entry the new place has already, or one that cannot be named in the list, keeps the old
    // place, and it keeps them all)
    // (an empty folder of the same name the new place has (the sandbox's plan makes the user folder's folders) is no
    // clash: it goes first)
    let clash = names.iter().any(|n| {
        let b = n.as_encoded_bytes();
        let at = new.join(n);
        (there(&at) && (is_symlink_or_junction(&at) || std::fs::remove_dir(&at).is_err())) || b.contains(&b'\n') || b.contains(&b'\r')
    });
    #[cfg(windows)]
    let clash = clash || names.iter().any(|n| has_symlink(&old.join(n)));
    let real = old.canonicalize().ok();
    let olds: Vec<&Path> = [Some(old), real.as_deref()].into_iter().flatten().collect();
    let mut kept = clash;
    let mut copied = 0;
    for n in &names {
        if kept {
            break;
        }
        let to = new.join([OsStr::new(MOVING), n.as_os_str()].concat_os());
        if copy_tree(&old.join(n), &to, &olds, new) {
            copied += 1;
        } else {
            gone(&to);
            kept = true;
        }
        if cut("an entry copied") {
            return keep();
        }
    }
    // (the names of this move, then each copy renamed to its name, then the commit)
    let mut renamed = 0;
    if !kept {
        let mut text = Vec::new();
        for n in &names {
            text.extend_from_slice(n.as_encoded_bytes());
            text.push(b'\n');
        }
        kept = crate::fsx::write_atomic(&moving, &text).is_err();
        if cut("the move's names written") {
            return keep();
        }
    }
    for n in &names {
        if kept {
            break;
        }
        let from = new.join([OsStr::new(MOVING), n.as_os_str()].concat_os());
        if std::fs::rename(&from, new.join(n)).is_ok() {
            sync_folder(new);
            renamed += 1;
        } else {
            kept = true;
        }
        if cut("an entry renamed") {
            return keep();
        }
    }
    if !kept {
        kept = std::fs::rename(&moving, &moved).is_err();
        sync_folder(new);
        if cut("the move committed") {
            return new.to_path_buf();
        }
    }
    if kept {
        for (i, n) in names.iter().enumerate().take(copied) {
            let name = if i < renamed { n.clone() } else { [OsStr::new(MOVING), n.as_os_str()].concat_os() };
            gone(&new.join(name));
        }
        let _ = std::fs::remove_file(&moving);
        notes.push(format!(
            "saves: {} entries of {} could not go to {}: the saves stay in {}",
            names.len(),
            old.display(),
            new.display(),
            old.display()
        ));
        return keep();
    }
    // (committed: the old place's entries go; one that cannot is deleted at the next start)
    let mut left = 0;
    for n in listed(&moved) {
        let o = old.join(&n);
        gone(&o);
        left += usize::from(there(&o));
        if cut("an old entry deleted") {
            return new.to_path_buf();
        }
    }
    if left == 0 {
        let _ = std::fs::remove_file(&moved);
    }
    let _ = std::fs::remove_dir(old.join("save-work"));
    let _ = std::fs::remove_dir(old);
    if let Some(game) = old.parent() {
        let text = format!(
            "Claysong's saves are now in\n{}\n\nThey moved there from the user folder that was here.\n",
            new.display()
        );
        let _ = crate::fsx::write_atomic(&game.join("saves-moved.txt"), text.as_bytes());
    }
    notes.push(format!("saves: moved from {} to {}", old.display(), new.display()));
    new.to_path_buf()
}

/// `[a, b].concat_os()`: the names joined.
trait ConcatOs {
    fn concat_os(&self) -> OsString;
}
impl ConcatOs for [&OsStr; 2] {
    fn concat_os(&self) -> OsString {
        let mut s = self[0].to_owned();
        s.push(self[1]);
        s
    }
}

/// The save folder of a start whose environment is `get`: the profile's `saves/` (`LONGSHOT_PROFILE`), made with its
/// `save/`, `save-work/` and `modstore/` and written to once; `Ok(None)` without a profile (the user folder's), `Err`
/// a sentence for the player when it cannot be used.
pub fn saves_of(get: &dyn Fn(&str) -> Option<OsString>) -> Result<Option<PathBuf>, String> {
    let Some(profile) = get("LONGSHOT_PROFILE").filter(|p| !p.is_empty()) else { return Ok(None) };
    let label = "the profile's saves folder";
    let mut b = profile.as_encoded_bytes().to_vec();
    while b.len() > 1 && (b.last() == Some(&b'/') || (cfg!(windows) && b.last() == Some(&b'\\'))) {
        b.pop();
    }
    let saves = PathBuf::from(os_of(&b)).join("saves");
    let b = saves.as_os_str().as_encoded_bytes();
    let absolute = if cfg!(windows) {
        (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
            || (b.starts_with(br"\\") && !b.starts_with(br"\\?\") && !b.starts_with(br"\\.\"))
    } else {
        saves.is_absolute()
    };
    if !absolute {
        return Err(format!(
            "{label} {} is not a whole path (a folder from the root, as a launcher gives it)",
            saves.display()
        ));
    }
    for sub in ["", "save", "save-work", "modstore"] {
        let d = if sub.is_empty() { saves.clone() } else { saves.join(sub) };
        if std::fs::create_dir_all(&d).is_err() || !d.is_dir() {
            return Err(if sub.is_empty() {
                format!("{label} {}: the folder could not be made", saves.display())
            } else {
                format!("{label} {}: its {sub} folder could not be made", saves.display())
            });
        }
    }
    // (written to once: a folder the game may read but not write would lose every save)
    let probe = saves.join("save").join(".claysong-write-test");
    let wrote = std::fs::write(&probe, "ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    if !wrote {
        return Err(format!("{label} {}: the game cannot write there", saves.display()));
    }
    Ok(Some(saves))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree {
        root: PathBuf,
        old: PathBuf,
        new: PathBuf,
    }

    /// An older build's user folder (saves in `save/`, a recording, a work copy) and an empty new place.
    fn tree(name: &str) -> Tree {
        let root = std::env::temp_dir().join(format!("l-user-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join("game/user"), root.join("data/claysong"));
        std::fs::create_dir_all(old.join("save/0000")).unwrap();
        std::fs::create_dir_all(old.join("save-work")).unwrap();
        std::fs::create_dir_all(old.join("recordings")).unwrap();
        std::fs::write(old.join("save/0000/slot0"), "slot0").unwrap();
        std::fs::write(old.join("recordings/a.rec"), "rec").unwrap();
        std::fs::write(old.join("mouse_sens.txt"), "1.5").unwrap();
        Tree { root, old, new }
    }

    /// The saves in exactly one place, whole: the one returned, and none in the other.
    fn whole_in(t: &Tree, place: &Path) {
        let other = if place == t.old { &t.new } else { &t.old };
        assert_eq!(std::fs::read_to_string(place.join("save/0000/slot0")).unwrap(), "slot0", "{}", place.display());
        assert_eq!(std::fs::read_to_string(place.join("recordings/a.rec")).unwrap(), "rec");
        assert_eq!(std::fs::read_to_string(place.join("mouse_sens.txt")).unwrap(), "1.5");
        assert!(!other.join("save").exists() && !other.join("recordings").exists(), "also in {}", other.display());
        let stray = std::fs::read_dir(&t.new)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(MOVING));
        assert!(!stray || place == t.old, "a .moving- copy left in the new place");
    }

    #[test]
    fn an_older_build_s_user_folder_is_moved_whole() {
        let t = tree("whole");
        let mut notes = Vec::new();
        let at = settle(&t.old, &t.new, &mut notes, &mut |_| false);
        assert_eq!(at, t.new);
        whole_in(&t, &t.new);
        assert!(!t.old.exists() && !t.new.join(MOVED_LIST).exists() && !t.new.join(MOVING_LIST).exists());
        assert!(t.root.join("game/saves-moved.txt").is_file());
        assert_eq!(decided(&t.old, &t.new), t.new, "the next start's place, nothing moved");
        let _ = std::fs::remove_dir_all(&t.root);
    }

    /// A read-only file of the older folder moves with the rest, read-only still (Windows' copy keeps the attribute, and
    /// its flush needs a handle that may write the copy).
    #[test]
    fn an_older_folder_s_read_only_file_moves_with_it() {
        let t = tree("read-only");
        let slot = t.old.join("save/0000/slot0");
        let mut ro = std::fs::metadata(&slot).unwrap().permissions();
        ro.set_readonly(true);
        std::fs::set_permissions(&slot, ro).unwrap();
        let mut notes = Vec::new();
        let at = settle(&t.old, &t.new, &mut notes, &mut |_| false);
        assert_eq!(at, t.new, "{notes:?}");
        whole_in(&t, &t.new);
        assert!(std::fs::metadata(t.new.join("save/0000/slot0")).unwrap().permissions().readonly(), "still read-only");
        let _ = std::fs::remove_dir_all(&t.root);
    }

    /// Killed at every step of the move: the next start finishes or undoes it, and the saves are whole in the place it
    /// uses, never in both, never in neither.
    #[test]
    fn a_move_cut_at_any_step_leaves_every_save_in_the_place_the_next_start_uses() {
        for at in 0..32 {
            let t = tree(&format!("cut-{at}"));
            let mut n = 0;
            let mut notes = Vec::new();
            let first = settle(&t.old, &t.new, &mut notes, &mut |_| {
                n += 1;
                n > at
            });
            let next = settle(&t.old, &t.new, &mut notes, &mut |_| false);
            assert_eq!(decided(&t.old, &t.new), next, "cut at step {at}: the plan's place is the start's");
            whole_in(&t, &next);
            if first == t.new {
                assert_eq!(next, t.new, "cut at step {at}: a committed move stays committed");
            }
            let _ = std::fs::remove_dir_all(&t.root);
            if n <= at {
                assert_eq!(next, t.new);
                break; // (every step passed)
            }
        }
    }

    #[test]
    fn what_cannot_go_keeps_the_old_place() {
        // (an entry the new place has: the two never mixed)
        let t = tree("clash");
        std::fs::create_dir_all(t.new.join("save")).unwrap();
        std::fs::write(t.new.join("save/launcher"), "theirs").unwrap();
        let mut notes = Vec::new();
        assert_eq!(settle(&t.old, &t.new, &mut notes, &mut |_| false), t.old);
        assert_eq!(std::fs::read_to_string(t.new.join("save/launcher")).unwrap(), "theirs");
        assert!(t.old.join("save/0000/slot0").is_file() && decided(&t.old, &t.new) == t.old);
        let _ = std::fs::remove_dir_all(&t.root);
        // (a save's journal not finished: nothing touched)
        let t = tree("journal");
        std::fs::write(t.old.join("save-work/a.journal"), "j").unwrap();
        assert_eq!(settle(&t.old, &t.new, &mut notes, &mut |_| false), t.old);
        assert!(!t.new.join("save").exists());
        let _ = std::fs::remove_dir_all(&t.root);
        // (a user/ that is a symlink: the player's place)
        let t = tree("symlink");
        let elsewhere = t.root.join("elsewhere");
        std::fs::rename(&t.old, &elsewhere).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, &t.old).unwrap();
        #[cfg(unix)]
        assert_eq!(settle(&t.old, &t.new, &mut notes, &mut |_| false), t.old);
        let _ = std::fs::remove_dir_all(&t.root);
    }

    /// (Linux) A symlink in the old place, to saves kept elsewhere: made again in the new place, to the same folder, never
    /// entered; one to an entry that moves too names it where it went.
    #[cfg(unix)]
    #[test]
    fn a_symlink_in_the_old_place_is_made_again() {
        let t = tree("inner-symlink");
        let synced = t.root.join("synced");
        std::fs::create_dir_all(&synced).unwrap();
        std::fs::write(synced.join("keep"), "theirs").unwrap();
        std::os::unix::fs::symlink(&synced, t.old.join("cloud")).unwrap();
        std::os::unix::fs::symlink("../recordings", t.old.join("save/recs")).unwrap();
        let mut notes = Vec::new();
        assert_eq!(settle(&t.old, &t.new, &mut notes, &mut |_| false), t.new);
        assert_eq!(std::fs::read_link(t.new.join("cloud")).unwrap(), synced.canonicalize().unwrap());
        assert_eq!(std::fs::read_to_string(synced.join("keep")).unwrap(), "theirs", "what it names left alone");
        assert_eq!(std::fs::read_link(t.new.join("save/recs")).unwrap(), t.new.join("recordings"));
        let _ = std::fs::remove_dir_all(&t.root);
    }

    #[test]
    fn the_user_folder_a_start_s_arguments_give() {
        let root = std::env::temp_dir().join(format!("l-user-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("image.bin"), "x").unwrap();
        let exe = game.join("longshot-game");
        std::fs::write(&exe, "x").unwrap();
        // (as user_of has it: Windows takes the game folder as it is, never canonicalized to `\\?\`)
        let game = if cfg!(windows) { game } else { game.canonicalize().unwrap() };
        let data = root.join("data");
        let get = |k: &str| match k {
            "XDG_DATA_HOME" | "APPDATA" => Some(data.clone().into_os_string()),
            _ => None,
        };
        let new = if cfg!(windows) { data.join("Claysong") } else { data.join("claysong") };
        let os = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let mut notes = Vec::new();
        let of = |a: &[&str], n: &mut Vec<String>| user_of(&exe, &os(a), &root, &get, true, n);
        assert_eq!(of(&[], &mut notes), Some(new.clone()), "nothing beside: the new place");
        assert!(new.is_dir());
        assert_eq!(of(&["--user", "u"], &mut notes), Some(game.join("u")), "--user, from the game folder");
        assert_eq!(of(&["img.bin", "--user", "u"], &mut notes), Some(std::path::absolute(root.join("u")).unwrap()));
        assert_eq!(
            of(&["img.bin"], &mut notes),
            Some(std::path::absolute(root.join("user")).unwrap()),
            "an image named"
        );
        assert_eq!(of(&["--prepare-shaders"], &mut notes), None, "the preparation: none");
        assert_eq!(of(&["--set", "a=b", "--trace"], &mut notes), Some(new), "settings and --trace are no image");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_profile_s_saves_folder_made_and_tried() {
        let root = std::env::temp_dir().join(format!("l-saves-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("profile");
        let get = |k: &str| (k == "LONGSHOT_PROFILE").then(|| p.clone().into_os_string());
        let s = saves_of(&get).unwrap().unwrap();
        assert_eq!(s, p.join("saves"));
        for sub in ["save", "save-work", "modstore"] {
            assert!(s.join(sub).is_dir(), "{sub}");
        }
        assert!(!s.join("save/.claysong-write-test").exists());
        assert_eq!(saves_of(&|_| None).unwrap(), None, "no profile: the user folder's");
        let rel = |k: &str| (k == "LONGSHOT_PROFILE").then(|| OsString::from("relative/p"));
        assert!(saves_of(&rel).unwrap_err().contains("is not a whole path"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
