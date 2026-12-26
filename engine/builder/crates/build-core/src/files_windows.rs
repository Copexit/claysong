//! The builder's file service for the confined game on Windows (`FILE`, docs/dev/reference/sandbox.md,
//! "Windows"): the game's open, stat, list, make, remove or rename of a path under one of the sandbox's roots, done
//! here as the player and handed back as a handle duplicated into the game's process, with no ACL changed on the
//! player's folders. Its rules are [`crate::files_rules`]'s (plain, tested on every system;
//! its Windows front [`windows`]); this is the opening.
//!
//! How a path is reached, so that nothing the confined game does between the check and the open can move it out of its
//! root:
//! - the path is checked as text first ([`windows::decide`]: its root, the op and the access that root allows);
//! - the root's own folder is opened by its path (links followed: a root may itself be a junction, as a game folder
//!   moved to another drive) and its final path (`GetFinalPathNameByHandleW`) must be the root's real one; each folder
//!   below it is opened relative to the one before (`NtCreateFile` with `RootDirectory`, `FILE_OPEN_REPARSE_POINT`),
//!   and a symlink or a junction among them is refused; the parent's final path is checked again;
//! - the leaf is opened relative to that parent the same way: a junction or a symlink swapped in after the check
//!   is opened as itself, never followed, and refused (only a delete or a rename takes the symlink itself, which is in the
//!   root); a rename's target is reached the same way, the rename done by handle (`NtSetInformationFile`,
//!   `FileRenameInformation`, its `RootDirectory` the target's parent);
//! - what was opened is checked again (its final path under its root's real one) before its handle is given;
//! - the handle given carries no more than the decided access (a folder's only what listing it takes); never
//!   `WRITE_DAC`, `WRITE_OWNER` or `FILE_EXECUTE` ([`windows::access_map`] refuses them).
//!
//! A request this service cannot parse is answered `FRAME` and its connection is dropped by the caller.

#![allow(unsafe_code)]

use crate::files_rules::windows::{self, ACCESS_DELETE, ATTRS_OK, DIR_SET, Windows};
use crate::files_rules::{Access, Op, Rate, Refused, Roots, result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use windows_sys::Win32::Foundation::{
    DUPLICATE_CLOSE_SOURCE, DuplicateHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_OVERLAPPED, FILE_FLAG_RANDOM_ACCESS, FILE_FLAG_SEQUENTIAL_SCAN, FILE_FLAG_WRITE_THROUGH,
    FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TRAVERSE, FileAttributeTagInfo, FileBasicInfo,
    FileDispositionInfo, FileStandardInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OPEN_EXISTING,
    SYNCHRONIZE, SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_BUSY: u32 = 170;
const ERROR_ALREADY_EXISTS: u32 = 183;
/// `DELETE`.
const DELETE: u32 = 0x0001_0000;
/// CreateFileW's dispositions the service passes on.
const OPEN_ALWAYS: u32 = 4;
const CREATE_ALWAYS: u32 = 2;

// NtCreateFile's options and dispositions (wdm.h).
const FILE_DIRECTORY_FILE: u32 = 0x1;
const FILE_WRITE_THROUGH: u32 = 0x2;
const FILE_SEQUENTIAL_ONLY: u32 = 0x4;
const FILE_NO_INTERMEDIATE_BUFFERING: u32 = 0x8;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_RANDOM_ACCESS: u32 = 0x800;
const FILE_DELETE_ON_CLOSE: u32 = 0x1000;
const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x4000;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_OPEN_IF: u32 = 3;
const FILE_CREATED: usize = 2;
/// NtSetInformationFile's class for a rename (wdm.h's FileRenameInformation).
const FILE_RENAME_INFORMATION: u32 = 10;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
/// A folder of the walk: listed, crossed, its attributes read.
const WALK: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// The longest path, in UTF-16 units, read back from a handle.
const FINAL_MAX: usize = 1024 + 16;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}
#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *const UnicodeString,
    attributes: u32,
    security_descriptor: *const core::ffi::c_void,
    security_quality_of_service: *const core::ffi::c_void,
}
#[repr(C)]
struct IoStatusBlock {
    status: usize,
    information: usize,
}
type NtCreateFile = unsafe extern "system" fn(
    *mut HANDLE,
    u32,
    *const ObjectAttributes,
    *mut IoStatusBlock,
    *const i64,
    u32,
    u32,
    u32,
    u32,
    *const core::ffi::c_void,
    u32,
) -> i32;
type NtSetInformationFile =
    unsafe extern "system" fn(HANDLE, *mut IoStatusBlock, *const core::ffi::c_void, u32, u32) -> i32;
type StatusToError = unsafe extern "system" fn(i32) -> u32;

/// ntdll's three calls, looked up once.
fn nt() -> Option<(NtCreateFile, NtSetInformationFile, StatusToError)> {
    static NT: std::sync::OnceLock<Option<(usize, usize, usize)>> = std::sync::OnceLock::new();
    let (a, b, c) = (*NT.get_or_init(|| {
        let name: Vec<u16> = "ntdll.dll".encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-ended name; ntdll is in every process and never unloaded.
        let m = unsafe { GetModuleHandleW(name.as_ptr()) };
        if m.is_null() {
            return None;
        }
        // SAFETY: NUL-ended names of ntdll's exports.
        let (c, s, e) = unsafe {
            (
                GetProcAddress(m, c"NtCreateFile".as_ptr().cast()),
                GetProcAddress(m, c"NtSetInformationFile".as_ptr().cast()),
                GetProcAddress(m, c"RtlNtStatusToDosError".as_ptr().cast()),
            )
        };
        Some((c? as usize, s? as usize, e? as usize))
    }))?;
    // SAFETY: the exports' addresses, of these documented signatures.
    Some(unsafe {
        (
            std::mem::transmute::<usize, NtCreateFile>(a),
            std::mem::transmute::<usize, NtSetInformationFile>(b),
            std::mem::transmute::<usize, StatusToError>(c),
        )
    })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A path in the service's form as Windows' long form: `\\?\C:\...` or `\\?\UNC\server\share\...` (no MAX_PATH, no
/// name rewritten).
fn long_form(norm: &str) -> Vec<u16> {
    match norm.strip_prefix(r"\\") {
        Some(rest) => wide(&format!(r"\\?\UNC\{rest}")),
        None => wide(&format!(r"\\?\{norm}")),
    }
}

fn owned(h: HANDLE) -> Option<OwnedHandle> {
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        return None;
    }
    // SAFETY: a new handle, owned by nothing else.
    Some(unsafe { OwnedHandle::from_raw_handle(h as RawHandle) })
}

fn raw(h: &OwnedHandle) -> HANDLE {
    h.as_raw_handle() as HANDLE
}

fn last_error() -> u32 {
    // SAFETY: plain query.
    unsafe { GetLastError() }
}

/// `path` (wide, NUL-ended) opened with CreateFileW, every share mode: the handle, or the error.
fn create(path: &[u16], access: u32, flags: u32) -> Result<OwnedHandle, u32> {
    create_shared(path, access, SHARE_ALL, flags)
}

/// As [`create`], with the share mode `share`.
fn create_shared(path: &[u16], access: u32, share: u32, flags: u32) -> Result<OwnedHandle, u32> {
    // SAFETY: a NUL-ended path; the handle is owned below.
    let h = unsafe {
        CreateFileW(path.as_ptr(), access, share, std::ptr::null(), OPEN_EXISTING, flags, std::ptr::null_mut())
    };
    owned(h).ok_or_else(last_error)
}

/// What `h` is (`GetFinalPathNameByHandleW`, `VOLUME_NAME_DOS`) in the service's form.
fn final_of(h: &OwnedHandle) -> Option<String> {
    let mut w = vec![0u16; FINAL_MAX];
    // SAFETY: a buffer of the size given.
    let n = unsafe {
        GetFinalPathNameByHandleW(raw(h), w.as_mut_ptr(), FINAL_MAX as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)
    } as usize;
    if n == 0 || n >= FINAL_MAX {
        return None;
    }
    windows::final_form(&String::from_utf16(&w[..n]).ok()?)
}

fn tag_of(h: &OwnedHandle) -> Option<u32> {
    // SAFETY: a zeroed FILE_ATTRIBUTE_TAG_INFO is a valid one.
    let mut t: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: a buffer of the class's structure and size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            raw(h),
            FileAttributeTagInfo,
            (&raw mut t).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } != 0;
    ok.then_some(t.FileAttributes)
}

/// Whether `h` is a symlink or a junction (or could not be told: taken as one).
fn is_reparse(h: &OwnedHandle) -> bool {
    tag_of(h).is_none_or(|a| a & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

fn is_dir(h: &OwnedHandle) -> bool {
    tag_of(h).is_some_and(|a| a & FILE_ATTRIBUTE_DIRECTORY != 0)
}

/// A name opened relative to `parent`, never following a symlink: the handle and NtCreateFile's information
/// (`FILE_CREATED`...), or its status made a Win32 error.
#[allow(clippy::too_many_arguments)]
fn nt_open_rel(
    parent: &OwnedHandle,
    name: &str,
    access: u32,
    share: u32,
    disp: u32,
    options: u32,
    attrs: u32,
) -> Result<(OwnedHandle, usize), u32> {
    let w: Vec<u16> = name.encode_utf16().collect();
    let Some((create, _, to_error)) = nt() else { return Err(ERROR_INVALID_NAME) };
    if w.is_empty() || w.len() * 2 > usize::from(u16::MAX) {
        return Err(ERROR_INVALID_NAME);
    }
    let us = UnicodeString { length: (w.len() * 2) as u16, maximum_length: (w.len() * 2) as u16, buffer: w.as_ptr() };
    let oa = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: raw(parent),
        object_name: &raw const us,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: std::ptr::null(),
        security_quality_of_service: std::ptr::null(),
    };
    let mut io = IoStatusBlock { status: 0, information: 0 };
    let mut h: HANDLE = std::ptr::null_mut();
    // SAFETY: every pointer is to a structure living across the call; the name is the folder's child, relative.
    let st = unsafe {
        create(
            &raw mut h,
            access,
            &raw const oa,
            &raw mut io,
            std::ptr::null(),
            attrs,
            share,
            disp,
            options | FILE_OPEN_REPARSE_POINT,
            std::ptr::null(),
            0,
        )
    };
    if st < 0 {
        // SAFETY: plain conversion.
        return Err(unsafe { to_error(st) });
    }
    Ok((owned(h).ok_or(ERROR_INVALID_NAME)?, io.information))
}

/// A root's real path: the root's own, links followed; a file root not there yet, its folder's and its name
/// (`bfw_root`).
fn real_of(norm: &str, access: Access) -> Option<String> {
    if let Ok(h) = create(&long_form(norm), FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS) {
        return final_of(&h);
    }
    if !access.is_file() {
        return None;
    }
    let k = windows::parent_len(norm);
    if k == 0 {
        return None;
    }
    let h = create(&long_form(&norm[..k]), FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS).ok()?;
    let preal = final_of(&h)?;
    let sep = if preal.ends_with('\\') { "" } else { "\\" };
    Some(format!("{preal}{sep}{}", &norm[k + 1..]))
}

/// A root as the opening takes it: its path, its real path and what it allows ([`Service::at`]).
struct At<'a> {
    path: &'a str,
    real: &'a str,
    access: Access,
}

/// The folder that holds `norm` (in root `r`), reached from the root a folder at a time (`open_parent`).
fn open_parent(r: &At<'_>, norm: &str) -> Result<OwnedHandle, u32> {
    let file = r.access.is_file();
    let k = windows::parent_len(norm);
    let sk = if file { windows::parent_len(r.path) } else { r.path.len() };
    if k == 0 || sk == 0 || k < sk {
        return Err(ERROR_ACCESS_DENIED);
    }
    let start = &r.path[..sk];
    let start_real = if file { &r.real[..windows::parent_len(r.real)] } else { r.real };
    let mut h = create(&long_form(start), WALK, FILE_FLAG_BACKUP_SEMANTICS)?;
    let same = |f: &str, b: &str| windows::under(f, b) && windows::under(b, f);
    if !final_of(&h).is_some_and(|f| same(&f, start_real)) {
        return Err(ERROR_ACCESS_DENIED);
    }
    // (the folders between: norm's text from past the root's to its parent's end)
    for part in norm[sk..k].split('\\').filter(|p| !p.is_empty()) {
        let (next, _) = nt_open_rel(
            &h,
            part,
            WALK,
            SHARE_ALL,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_FOR_BACKUP_INTENT,
            0,
        )?;
        if is_reparse(&next) {
            return Err(ERROR_ACCESS_DENIED);
        }
        h = next;
    }
    let fin = final_of(&h).ok_or(ERROR_ACCESS_DENIED)?;
    let ok = if file { same(&fin, start_real) } else { windows::under(&fin, r.real) };
    if !ok {
        return Err(ERROR_ACCESS_DENIED);
    }
    Ok(h)
}

/// The leaf of `norm`.
fn leaf_of(norm: &str) -> &str {
    let rest = &norm[windows::parent_len(norm)..];
    rest.strip_prefix('\\').unwrap_or(rest)
}

/// What was opened in root `r` checked again: its final path, and no symlink (but where the op takes the symlink itself).
fn opened_ok(r: &At<'_>, h: &OwnedHandle, symlink_ok: bool) -> bool {
    (symlink_ok || !is_reparse(h)) && final_of(h).is_some_and(|f| windows::final_ok(r.access, r.real, &f))
}

/// `norm` (in root `r`) opened: the root itself by its path (it holds no symlink to swap: it is the root), anything below
/// it by its parent and its leaf (`open_in`).
#[allow(clippy::too_many_arguments)]
fn open_in(
    r: &At<'_>,
    norm: &str,
    access: u32,
    share: u32,
    disp: u32,
    options: u32,
    attrs: u32,
    symlink_ok: bool,
) -> Result<(OwnedHandle, usize), u32> {
    // (the check after the open reads the handle's attributes, which Windows refuses a handle without the right: a
    // write-only open or a folder made would fail closed as a symlink; the game is given what it asked, `give`, with the
    // attributes' read CreateFileW's own handle carries)
    let access = access | FILE_READ_ATTRIBUTES;
    let (h, info) = if windows::under(r.path, norm) && !r.access.is_file() {
        if disp != FILE_OPEN && disp != FILE_OPEN_IF {
            return Err(ERROR_ACCESS_DENIED);
        }
        let overlapped = if options & FILE_SYNCHRONOUS_IO_NONALERT != 0 { 0 } else { FILE_FLAG_OVERLAPPED };
        (create_shared(&long_form(norm), access, share, FILE_FLAG_BACKUP_SEMANTICS | overlapped)?, 1)
    } else {
        let parent = open_parent(r, norm)?;
        nt_open_rel(&parent, leaf_of(norm), access, share, disp, options, attrs)?
    };
    if !opened_ok(r, &h, symlink_ok) {
        return Err(ERROR_ACCESS_DENIED);
    }
    Ok((h, info))
}

/// CreateFileW's disposition as NtCreateFile's.
fn nt_disp(d: u32) -> u32 {
    match d {
        1 => FILE_CREATE,
        2 => 5, // FILE_OVERWRITE_IF
        3 => FILE_OPEN,
        4 => FILE_OPEN_IF,
        5 => 4, // FILE_OVERWRITE
        _ => FILE_OPEN,
    }
}

/// CreateFileW's flags as NtCreateFile's options.
fn nt_options(flags: u32) -> u32 {
    let mut o = 0;
    if flags & FILE_FLAG_OVERLAPPED == 0 {
        o |= FILE_SYNCHRONOUS_IO_NONALERT;
    }
    if flags & FILE_FLAG_BACKUP_SEMANTICS != 0 {
        o |= FILE_OPEN_FOR_BACKUP_INTENT; // (a folder may be opened)
    } else {
        o |= FILE_NON_DIRECTORY_FILE;
    }
    for (f, n) in [
        (FILE_FLAG_WRITE_THROUGH, FILE_WRITE_THROUGH),
        (FILE_FLAG_SEQUENTIAL_SCAN, FILE_SEQUENTIAL_ONLY),
        (FILE_FLAG_NO_BUFFERING, FILE_NO_INTERMEDIATE_BUFFERING),
        (FILE_FLAG_RANDOM_ACCESS, FILE_RANDOM_ACCESS),
        (FILE_FLAG_DELETE_ON_CLOSE, FILE_DELETE_ON_CLOSE),
    ] {
        if flags & f != 0 {
            o |= n;
        }
    }
    o
}

/// `h` given to the game's process with `access` alone (closed here either way): its value there.
fn give(game: HANDLE, h: OwnedHandle, access: u32) -> Result<u64, u32> {
    let mut there: HANDLE = std::ptr::null_mut();
    let src = h.as_raw_handle() as HANDLE;
    std::mem::forget(h); // (DUPLICATE_CLOSE_SOURCE closes it, whatever the outcome)
    // SAFETY: our handle, closed by the call; the game's process handle has PROCESS_DUP_HANDLE.
    let ok =
        unsafe { DuplicateHandle(GetCurrentProcess(), src, game, &raw mut there, access, 0, DUPLICATE_CLOSE_SOURCE) };
    if ok == 0 {
        return Err(last_error());
    }
    Ok(there as usize as u64)
}

/// A rename by handle (`FileRenameInformation`) to `name` in the folder `dir`, the checked folder's own handle: never by
/// its path, which the game could make lead elsewhere after the check. (NtSetInformationFile: SetFileInformationByHandle
/// makes `name` a whole path whatever `RootDirectory` says, and Windows refuses the two together)
fn rename(h: &OwnedHandle, dir: &OwnedHandle, name: &str, replace: bool) -> Result<(), u32> {
    let Some((_, set_information, to_error)) = nt() else { return Err(ERROR_INVALID_NAME) };
    let w: Vec<u16> = name.encode_utf16().collect();
    let off_root = std::mem::offset_of!(FILE_RENAME_INFO, RootDirectory);
    let off_len = std::mem::offset_of!(FILE_RENAME_INFO, FileNameLength);
    let off_name = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    // (as the C did: the structure's whole size and the name's; u64s, the structure's alignment)
    let bytes = (size_of::<FILE_RENAME_INFO>() + w.len() * 2).max(off_name + (w.len() + 1) * 2);
    let mut buf = vec![0u64; bytes.div_ceil(8)];
    let p = buf.as_mut_ptr().cast::<u8>();
    // SAFETY: every write is inside the buffer (bytes long), at the structure's own offsets.
    unsafe {
        *p = u8::from(replace); // (ReplaceIfExists; as Flags, FILE_RENAME_FLAG_REPLACE_IF_EXISTS is 1 too)
        p.add(off_root).cast::<HANDLE>().write_unaligned(raw(dir));
        p.add(off_len).cast::<u32>().write_unaligned((w.len() * 2) as u32);
        std::ptr::copy_nonoverlapping(w.as_ptr().cast::<u8>(), p.add(off_name), w.len() * 2);
    }
    let mut io = IoStatusBlock { status: 0, information: 0 };
    // SAFETY: the buffer is a FILE_RENAME_INFORMATION (FILE_RENAME_INFO's layout) with its name, of the size given.
    let st = unsafe { set_information(raw(h), &raw mut io, p.cast(), bytes as u32, FILE_RENAME_INFORMATION) };
    // SAFETY: plain conversion.
    if st < 0 { Err(unsafe { to_error(st) }) } else { Ok(()) }
}

/// The service: its roots, set before it serves and never changed while it does, and the whole game's rate.
#[derive(Debug, Default)]
pub struct Service {
    roots: Roots<Windows>,
    /// Each root's real path (GetFinalPathNameByHandleW's when it was added), for the check after an open.
    real: Vec<String>,
    rate: std::sync::Mutex<Rate>,
    began: Option<std::time::Instant>,
}

impl Service {
    /// A service with no roots.
    #[must_use]
    pub fn new() -> Self {
        Self { began: Some(std::time::Instant::now()), ..Self::default() }
    }

    /// A root added (`bfw_root`): `path` in the plan's form, its real path found (it, or a file root's folder, is
    /// there). `false` when it could not be.
    pub fn root(&mut self, path: &str, access: Access) -> bool {
        let Some(n) = windows::norm(path) else { return false };
        let Some(real) = real_of(&n, access).and_then(|r| windows::norm(&r)) else { return false };
        if !self.roots.add(n, access) {
            return false;
        }
        self.real.push(real);
        true
    }

    /// Root `i` as the opening takes it.
    fn at(&self, i: usize) -> At<'_> {
        let r = &self.roots.0[i];
        At { path: &r.path, real: &self.real[i], access: r.access }
    }

    /// How many roots it has.
    #[must_use]
    pub fn roots(&self) -> usize {
        self.roots.0.len()
    }

    fn take(&self) -> bool {
        let ms = self.began.map_or(0, |b| b.elapsed().as_millis() as u64);
        self.rate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take(ms)
    }

    /// One `FILE` request of the game whose process is `game` (a handle with `PROCESS_DUP_HANDLE`): its result
    /// ([`result`]: `FRAME` for a request that breaks the form, whose connection is then dropped) and the reply's data,
    /// the Win32 error first (`bfw_serve`).
    pub fn serve(&self, game: HANDLE, payload: &[u8]) -> (i32, Vec<u8>) {
        let mut out = vec![0u8; 4];
        let (r, err) = self.serve_into(game, payload, &mut out);
        out[..4].copy_from_slice(&err.to_le_bytes());
        (r, out)
    }

    fn serve_into(&self, game: HANDLE, payload: &[u8], out: &mut Vec<u8>) -> (i32, u32) {
        let Some(q) = windows::parse(payload) else { return (result::FRAME, ERROR_INVALID_PARAMETER) };
        if !self.take() {
            return (result::BUSY, ERROR_BUSY);
        }
        let d = match windows::decide(&self.roots, &q) {
            Ok(d) => d,
            // (a request a Windows call could make: not the connection's end)
            Err(Refused::Frame) => return (result::POLICY, ERROR_INVALID_PARAMETER),
            Err(Refused::Policy) => return (result::POLICY, ERROR_ACCESS_DENIED),
        };
        let root = &self.at(d.root);
        let [access, share, disp, flags] = q.args;
        let failed = |e: u32| (result::FAILED, e);
        let sync_backup = FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_FOR_BACKUP_INTENT;
        match q.op {
            Op::Open => {
                let (h, info) = match open_in(
                    root,
                    &d.norm,
                    d.access,
                    share,
                    nt_disp(disp),
                    nt_options(flags),
                    flags & ATTRS_OK,
                    false,
                ) {
                    Ok(o) => o,
                    Err(e) => return failed(e),
                };
                // (CreateFileW gives its handle FILE_READ_ATTRIBUTES and SYNCHRONIZE beside what was asked: Rust's
                // std::fs::metadata opens with access 0 and reads the attributes by the handle. A STAT tells them of
                // any path the rules let the game open, so the handle reads nothing more)
                let mut give_access = d.access | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
                if is_dir(&h) {
                    give_access &= DIR_SET | if root.access == Access::Write { ACCESS_DELETE } else { 0 };
                }
                let there = match give(game, h, give_access) {
                    Ok(t) => t,
                    Err(e) => return failed(e),
                };
                // (CreateFileW's own last error: ERROR_ALREADY_EXISTS when OPEN_ALWAYS or CREATE_ALWAYS found the file)
                let err = if (disp == OPEN_ALWAYS || disp == CREATE_ALWAYS) && info != FILE_CREATED {
                    ERROR_ALREADY_EXISTS
                } else {
                    0
                };
                out.extend_from_slice(&there.to_le_bytes());
                (result::OK, err)
            }
            Op::List => {
                let list = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
                let opened = open_in(
                    root,
                    &d.norm,
                    list,
                    SHARE_ALL,
                    FILE_OPEN,
                    FILE_SYNCHRONOUS_IO_NONALERT | FILE_DIRECTORY_FILE,
                    0,
                    false,
                );
                match opened.and_then(|(h, _)| give(game, h, list)) {
                    Ok(t) => {
                        out.extend_from_slice(&t.to_le_bytes());
                        (result::OK, 0)
                    }
                    Err(e) => failed(e),
                }
            }
            Op::Stat => {
                let h = match open_in(
                    root,
                    &d.norm,
                    FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                    SHARE_ALL,
                    FILE_OPEN,
                    sync_backup,
                    0,
                    false,
                ) {
                    Ok((h, _)) => h,
                    Err(e) => return failed(e),
                };
                // SAFETY: zeroed structures are valid ones; each buffer is its class's, of its size.
                let mut b: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
                let mut s: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
                let ok = unsafe {
                    GetFileInformationByHandleEx(
                        raw(&h),
                        FileBasicInfo,
                        (&raw mut b).cast(),
                        size_of::<FILE_BASIC_INFO>() as u32,
                    ) != 0
                        && GetFileInformationByHandleEx(
                            raw(&h),
                            FileStandardInfo,
                            (&raw mut s).cast(),
                            size_of::<FILE_STANDARD_INFO>() as u32,
                        ) != 0
                };
                if !ok {
                    return failed(last_error());
                }
                out.extend_from_slice(&b.FileAttributes.to_le_bytes());
                for t in [b.CreationTime, b.LastAccessTime, b.LastWriteTime] {
                    out.extend_from_slice(&(t as u64).to_le_bytes());
                }
                let size = if s.Directory != 0 { 0 } else { s.EndOfFile as u64 };
                out.extend_from_slice(&size.to_le_bytes());
                (result::OK, 0)
            }
            Op::Mkdir => match open_in(
                root,
                &d.norm,
                FILE_LIST_DIRECTORY | SYNCHRONIZE,
                SHARE_ALL,
                FILE_CREATE,
                FILE_SYNCHRONOUS_IO_NONALERT | FILE_DIRECTORY_FILE,
                FILE_ATTRIBUTE_NORMAL,
                false,
            ) {
                Ok(_) => (result::OK, 0),
                Err(e) => failed(e),
            },
            Op::Delete | Op::Rmdir => {
                let kind = if q.op == Op::Delete { FILE_NON_DIRECTORY_FILE } else { FILE_DIRECTORY_FILE };
                let h = match open_in(
                    root,
                    &d.norm,
                    DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                    SHARE_ALL,
                    FILE_OPEN,
                    sync_backup | kind,
                    0,
                    true,
                ) {
                    Ok((h, _)) => h,
                    Err(e) => return failed(e),
                };
                let di = FILE_DISPOSITION_INFO { DeleteFile: 1 };
                // SAFETY: the class's structure, of its size.
                let ok = unsafe {
                    SetFileInformationByHandle(
                        raw(&h),
                        FileDispositionInfo,
                        (&raw const di).cast(),
                        size_of::<FILE_DISPOSITION_INFO>() as u32,
                    )
                } != 0;
                if ok { (result::OK, 0) } else { failed(last_error()) }
            }
            Op::Rename => {
                let Some((n2, r2)) = &d.to else { return (result::POLICY, ERROR_ACCESS_DENIED) };
                let to = &self.at(*r2);
                let h = match open_in(
                    root,
                    &d.norm,
                    DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                    SHARE_ALL,
                    FILE_OPEN,
                    sync_backup,
                    0,
                    true,
                ) {
                    Ok((h, _)) => h,
                    Err(e) => return failed(e),
                };
                let dir = match open_parent(to, n2) {
                    Ok(d) => d,
                    Err(e) => return failed(e),
                };
                let leaf = leaf_of(n2);
                let replace = access == 1;
                match rename(&h, &dir, leaf, replace) {
                    Ok(()) => (result::OK, 0),
                    Err(e) => failed(e),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! (Windows only: run under Wine with `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUNNER=wine`; the old Wine test's
    //! checks of the file service, the game being this process. Wine has no junctions: the walk's
    //! refusal of one is the Test Farm's sandbox check)
    use super::*;
    use crate::files_rules::Req;
    use std::os::windows::io::FromRawHandle;

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("claysong-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("game").join("cache")).unwrap();
        std::fs::create_dir_all(d.join("outside")).unwrap();
        std::fs::write(d.join("game").join("image.bin"), "image bytes").unwrap();
        std::fs::write(d.join("game").join("language.txt"), "en").unwrap();
        std::fs::write(d.join("outside").join("secret.txt"), "secret").unwrap();
        Dir(d)
    }
    fn p(d: &Dir, rel: &str) -> String {
        windows::norm(&d.0.join(rel).to_string_lossy()).unwrap()
    }
    fn service(d: &Dir) -> Service {
        let mut s = Service::new();
        assert!(s.root(&p(d, "game"), Access::Read));
        assert!(s.root(&p(d, r"game\cache"), Access::Write));
        assert!(s.root(&p(d, r"game\language.txt"), Access::FileWrite));
        s
    }
    fn req(op: u8, access: u32, disp: u32, flags: u32, path: &str, path2: &str) -> Vec<u8> {
        let op = Op::of(op).unwrap();
        Req { op, args: [access, 7, disp, flags], path: path.into(), path2: path2.into() }.put().unwrap()
    }
    fn me() -> HANDLE {
        // SAFETY: the pseudo handle of this process.
        unsafe { GetCurrentProcess() }
    }
    fn handle_of(data: &[u8]) -> std::fs::File {
        let v = u64::from_le_bytes(data[4..12].try_into().unwrap());
        // SAFETY: a handle the service duplicated into this process.
        unsafe { std::fs::File::from_raw_handle(v as usize as RawHandle) }
    }
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    #[test]
    fn a_read_root_s_file_is_read_through_the_handle_given_and_never_written() {
        use std::io::Read;
        let d = dir("read");
        let s = service(&d);
        let (r, data) = s.serve(me(), &req(1, GENERIC_READ, 3, 0, &p(&d, r"game\image.bin"), ""));
        assert_eq!(r, result::OK);
        let mut got = String::new();
        handle_of(&data).read_to_string(&mut got).unwrap();
        assert_eq!(got, "image bytes");
        let (r, _) = s.serve(me(), &req(1, GENERIC_READ | GENERIC_WRITE, 3, 0, &p(&d, r"game\image.bin"), ""));
        assert_eq!(r, result::POLICY);
        let (r, _) = s.serve(me(), &req(1, GENERIC_WRITE, 2, 0, &p(&d, r"game\new.txt"), ""));
        assert_eq!(r, result::POLICY);
    }

    #[test]
    fn the_cache_takes_files_folders_renames_and_removes() {
        use std::io::Write;
        let d = dir("cache");
        let s = service(&d);
        let (r, data) = s.serve(me(), &req(1, GENERIC_WRITE, 2, 0x80, &p(&d, r"game\cache\a.tmp"), ""));
        assert_eq!(r, result::OK);
        let mut f = handle_of(&data);
        f.write_all(b"hello cache").unwrap();
        // (the game's handle carries what CreateFileW's does: the attributes' read beside what it asked)
        assert!(tag_of(&OwnedHandle::from(f)).is_some(), "the game's write-only handle reads its attributes");
        let (r, data) = s.serve(me(), &req(2, 0, 0, 0, &p(&d, r"game\cache\a.tmp"), ""));
        assert_eq!(r, result::OK);
        assert_eq!(u64::from_le_bytes(data[32..40].try_into().unwrap()), 11);
        std::fs::write(d.0.join(r"game\cache\b.bin"), "old").unwrap();
        let (r, _) = s.serve(me(), &req(6, 1, 0, 0, &p(&d, r"game\cache\a.tmp"), &p(&d, r"game\cache\b.bin")));
        assert_eq!(r, result::OK);
        assert_eq!(std::fs::read_to_string(d.0.join(r"game\cache\b.bin")).unwrap(), "hello cache");
        assert_eq!(s.serve(me(), &req(3, 0, 0, 0, &p(&d, r"game\cache\sub"), "")).0, result::OK);
        let (r, data) = s.serve(me(), &req(3, 0, 0, 0, &p(&d, r"game\cache\sub"), ""));
        assert_eq!((r, u32::from_le_bytes(data[..4].try_into().unwrap())), (result::FAILED, ERROR_ALREADY_EXISTS));
        assert_eq!(s.serve(me(), &req(5, 0, 0, 0, &p(&d, r"game\cache\sub"), "")).0, result::OK);
        assert!(!d.0.join(r"game\cache\sub").exists());
        assert_eq!(s.serve(me(), &req(4, 0, 0, 0, &p(&d, r"game\cache\b.bin"), "")).0, result::OK);
        assert!(!d.0.join(r"game\cache\b.bin").exists());
        let (r, data) = s.serve(me(), &req(7, 0, 0, 0, &p(&d, "game"), ""));
        assert_eq!(r, result::OK);
        // (let go before the folder is removed: under Wine the removal tried for ever while it was open)
        drop(handle_of(&data));
    }

    /// `rel`'s file opened as RENAME opens it, in root 1 (the cache).
    fn to_rename(s: &Service, d: &Dir, rel: &str) -> OwnedHandle {
        let access = DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
        open_in(&s.at(1), &p(d, rel), access, SHARE_ALL, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, 0, true).unwrap().0
    }

    #[test]
    fn a_rename_reaches_its_target_by_the_folder_s_handle() {
        let d = dir("rename");
        let s = service(&d);
        let cache = d.0.join(r"game\cache");
        std::fs::write(cache.join("a.tmp"), "new").unwrap();
        std::fs::write(cache.join("b.bin"), "old").unwrap();
        let h = to_rename(&s, &d, r"game\cache\a.tmp");
        let folder = open_parent(&s.at(1), &p(&d, r"game\cache\b.bin")).unwrap();
        assert_eq!(rename(&h, &folder, "b.bin", false), Err(ERROR_ALREADY_EXISTS), "replaced only when asked");
        assert_eq!(std::fs::read_to_string(cache.join("b.bin")).unwrap(), "old");
        assert_eq!(rename(&h, &folder, "b.bin", true), Ok(()));
        assert_eq!(std::fs::read_to_string(cache.join("b.bin")).unwrap(), "new");
        assert!(!cache.join("a.tmp").exists());
    }

    /// A junction at `at` to `to`: none where there are none to make (Wine).
    fn junction(at: &std::path::Path, to: &std::path::Path) -> bool {
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(to).output();
        made.is_ok_and(|o| o.status.success()) && std::fs::symlink_metadata(at).is_ok_and(|m| m.is_symlink())
    }

    #[test]
    fn a_folder_swapped_for_a_junction_after_the_check_takes_no_rename_out() {
        let d = dir("swap");
        let s = service(&d);
        let cache = d.0.join(r"game\cache");
        std::fs::create_dir(cache.join("sub")).unwrap();
        std::fs::write(cache.join("a.tmp"), "theirs").unwrap();
        let h = to_rename(&s, &d, r"game\cache\a.tmp");
        let folder = open_parent(&s.at(1), &p(&d, r"game\cache\sub\secret.txt")).unwrap();
        // (what the game could do between the check and the rename)
        std::fs::rename(cache.join("sub"), cache.join("moved")).unwrap();
        if !junction(&cache.join("sub"), &d.0.join("outside")) {
            return;
        }
        assert_eq!(rename(&h, &folder, "secret.txt", true), Ok(()));
        assert_eq!(std::fs::read_to_string(d.0.join(r"outside\secret.txt")).unwrap(), "secret", "outside untouched");
        assert_eq!(std::fs::read_to_string(cache.join(r"moved\secret.txt")).unwrap(), "theirs");
        // (and through the service, the junction in place when it is asked)
        std::fs::write(cache.join("b.tmp"), "theirs").unwrap();
        let to = p(&d, r"game\cache\sub\secret.txt");
        let (r, _) = s.serve(me(), &req(6, 1, 0, 0, &p(&d, r"game\cache\b.tmp"), &to));
        assert_ne!(r, result::OK, "a rename through a junction");
        assert_eq!(std::fs::read_to_string(d.0.join(r"outside\secret.txt")).unwrap(), "secret");
    }

    #[test]
    fn a_rename_to_a_name_that_is_no_plain_file_s_is_refused() {
        // (the NT call takes a name as it is, where CreateFileW would rewrite it: the form must refuse each)
        let d = dir("names");
        let s = service(&d);
        let cache = d.0.join(r"game\cache");
        std::fs::write(cache.join("a.tmp"), "theirs").unwrap();
        let from = p(&d, r"game\cache\a.tmp");
        let base = p(&d, r"game\cache");
        for leaf in
            ["b.bin:s", "b.bin::$DATA", ":s", "b?", "b*", r"..\e.bin", r"..\..\outside\secret.txt", "NUL", "con.txt"]
        {
            let (r, _) = s.serve(me(), &req(6, 1, 0, 0, &from, &format!(r"{base}\{leaf}")));
            assert_ne!(r, result::OK, "{leaf}");
            assert_eq!(std::fs::read_to_string(cache.join("a.tmp")).unwrap(), "theirs", "{leaf}");
        }
        assert_eq!(std::fs::read_to_string(d.0.join(r"outside\secret.txt")).unwrap(), "secret");
        assert_eq!(std::fs::read_to_string(d.0.join(r"game\image.bin")).unwrap(), "image bytes");
        // (a name Windows would trim stays trimmed: never a file only the NT names can reach)
        for leaf in ["c.bin.", "c.bin "] {
            std::fs::write(cache.join("a.tmp"), "theirs").unwrap();
            let _ = s.serve(me(), &req(6, 1, 0, 0, &from, &format!(r"{base}\{leaf}")));
            let kept = |e: std::fs::DirEntry| !e.file_name().to_string_lossy().ends_with(['.', ' ']);
            assert!(std::fs::read_dir(&cache).unwrap().all(|e| kept(e.unwrap())), "{leaf:?}");
        }
    }

    #[test]
    fn a_handle_given_reads_its_attributes_as_create_file_w_s_does() {
        // (CreateFileW's handle always carries FILE_READ_ATTRIBUTES: Rust's std::fs::metadata, is_dir and is_file open
        // with access 0 and read them by the handle, as the save list's and the title skip's search do)
        let d = dir("attrs");
        let s = service(&d);
        for (rel, folder) in
            [("game", true), (r"game\cache", true), (r"game\image.bin", false), (r"game\language.txt", false)]
        {
            let (r, data) = s.serve(me(), &req(1, 0, 3, FILE_FLAG_BACKUP_SEMANTICS, &p(&d, rel), ""));
            assert_eq!(r, result::OK, "{rel}");
            let m = handle_of(&data).metadata();
            assert!(m.as_ref().is_ok_and(|m| m.is_dir() == folder), "{rel}: {m:?}");
        }
    }

    #[test]
    fn a_file_root_is_written_in_place_and_never_deleted() {
        let d = dir("file");
        let s = service(&d);
        let (r, _) = s.serve(me(), &req(1, GENERIC_READ | GENERIC_WRITE, 3, 0, &p(&d, r"game\language.txt"), ""));
        assert_eq!(r, result::OK);
        assert_eq!(s.serve(me(), &req(4, 0, 0, 0, &p(&d, r"game\language.txt"), "")).0, result::POLICY);
    }

    #[test]
    fn what_leaves_the_roots_is_refused() {
        let d = dir("out");
        let s = service(&d);
        assert_eq!(s.serve(me(), &req(1, GENERIC_READ, 3, 0, &p(&d, r"outside\secret.txt"), "")).0, result::POLICY);
        let dotdot = format!(r"{}\..\..\outside\secret.txt", p(&d, r"game\cache"));
        assert_eq!(s.serve(me(), &req(1, GENERIC_READ, 3, 0, &dotdot, "")).0, result::POLICY);
        let stream = format!(r"{}:hidden", p(&d, r"game\cache\x.bin"));
        assert_ne!(s.serve(me(), &req(1, GENERIC_WRITE, 2, 0, &stream, "")).0, result::OK);
        std::fs::write(d.0.join(r"game\cache\e.bin"), "").unwrap();
        let (r, _) = s.serve(me(), &req(6, 0, 0, 0, &p(&d, r"game\cache\e.bin"), &p(&d, r"game\e.bin")));
        assert_eq!(r, result::POLICY);
        let (r, _) = s.serve(me(), &req(6, 0, 0, 0, &p(&d, r"game\cache\e.bin"), &p(&d, r"outside\e.bin")));
        assert_eq!(r, result::POLICY);
    }

    #[test]
    fn a_malformed_request_breaks_the_form() {
        let d = dir("frame");
        let s = service(&d);
        let mut bad = vec![0u8; crate::files_rules::HEAD + 4];
        bad[0] = 1;
        bad[1] = 1;
        assert_eq!(s.serve(me(), &bad).0, result::FRAME);
    }
}
