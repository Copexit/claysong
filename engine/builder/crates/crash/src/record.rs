//! The crash record, written by the builder from what it saw of the crashing game (build_core::crash_block: the block
//! the game filled with numbers, the game's modules and what was read of its stacks), and the unclean record of a run
//! that ended with no crash handler and no clean end (killed, out of memory). The game writes no record of its own
//! (host/hos_crash_record.c); `bug-reports/pending/` is the builder's.
//!
//! A record holds labels (the version, the thread's name, module names) only as [`label`] lets them: a label that
//! holds this PC's home, user or host name, a path, an address or a control byte is `redacted` whole.

use crate::names;
use crate::redact::Who;
use build_core::crash_block::{F_FILTER, F_GUEST, Head, Map, Seen};

/// The most host frames a record lists.
const FRAMES: usize = 32;
/// The most guest frames.
const GUEST_FRAMES: usize = 40;

/// Ordinary C++ identifiers are useful thread names, not network addresses; all-hex segments stay private
/// (`dead::beef` is also an IPv6 address).
fn namespace_label(t: &[u8]) -> bool {
    let (mut at_start, mut scoped, mut non_hex) = (true, false, false);
    let mut i = 0;
    while i < t.len() {
        let c = t[i];
        if c == b':' {
            if at_start || i + 1 >= t.len() || t[i + 1] != b':' {
                return false;
            }
            i += 2;
            at_start = true;
            scoped = true;
            continue;
        }
        if !c.is_ascii_alphabetic() && c != b'_' && (!c.is_ascii_digit() || at_start) {
            return false;
        }
        if !c.is_ascii_digit() && !c.is_ascii_hexdigit() {
            non_hex = true;
        }
        at_start = false;
        i += 1;
    }
    scoped && !at_start && non_hex
}

/// A label as a record may hold it (the game's old host/hos_report_privacy.h rule): `redacted` when it holds an identity
/// of this PC's (`who`'s home and user, `host`, any case), a path, a `:` outside a C++ name, an `@`, a dotted number of
/// three dots or more (an IP address) or a control byte; "unknown" when empty; else itself, at most `max` bytes, any
/// byte outside ASCII a `?`.
#[must_use]
pub fn label(text: &str, who: &Who, host: &str, max: usize) -> String {
    let t = text.as_bytes();
    let t = &t[..t.len().min(max)];
    if t.is_empty() {
        return "unknown".into();
    }
    let mut private = false;
    let mut namespace = None;
    let mut i = 0;
    while i < t.len() && !private {
        let c = t[i];
        if c == b':' && namespace.is_none() {
            namespace = Some(namespace_label(t));
        }
        if c < 32 || c == 127 || c == b'/' || c == b'\\' || (c == b':' && namespace == Some(false)) || c == b'@' {
            private = true;
        }
        if c.is_ascii_digit() {
            let dots = t[i..].iter().take_while(|&&d| d.is_ascii_digit() || d == b'.').filter(|&&d| d == b'.').count();
            private |= dots >= 3;
        }
        i += 1;
    }
    let lower = String::from_utf8_lossy(t).to_ascii_lowercase();
    for id in [who.home.as_str(), who.user.as_str(), host] {
        if !id.is_empty() && lower.contains(&id.to_ascii_lowercase()) {
            private = true;
        }
    }
    if private {
        return "redacted".into();
    }
    t.iter().map(|&c| if c < 128 { c as char } else { '?' }).collect()
}

/// This PC's name, as a label must not hold it.
#[must_use]
pub fn host_name() -> String {
    if cfg!(windows) {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
    }
}

/// The reason's fixed text (host/hos_crash_record.h `HOS_CRASH_REASON_*`).
#[must_use]
pub fn reason(index: u32) -> &'static str {
    match index {
        1 => "unhandled exception",
        2 => "fatal signal",
        3 => "hos_fatal",
        4 => "device lost",
        5 => "Vulkan fatal",
        _ => "unknown",
    }
}

/// The module `pc` is in and its offset from the module's start: the code mapping that holds it, and the start of its
/// file's offset-zero mapping before it (ELF's segments need not sit at their file offsets: lld leaves gaps). None
/// when no mapping of a file holds it.
#[must_use]
pub fn module_at(maps: &[Map], pc: u64) -> Option<(String, u64)> {
    if pc == 0 {
        return None;
    }
    let k = maps.iter().position(|m| m.exec && m.lo <= pc && pc < m.hi && !m.path.is_empty())?;
    let code = &maps[k];
    let base = if code.offset == 0 {
        code.lo
    } else {
        maps[..k].iter().rev().find(|m| m.path == code.path && m.offset == 0)?.lo
    };
    let name = code.path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
    Some((name, pc - base))
}

/// The run the record is of, as the builder knows it.
#[derive(Clone, Debug, Default)]
pub struct RunFacts {
    /// The game's process.
    pub pid: u32,
    /// When it started, seconds since 1970.
    pub started: i64,
    /// The log's file name (its last part), "" for none.
    pub log: String,
}

struct Out(Vec<String>);

impl Out {
    fn put(&mut self, k: &str, v: impl std::fmt::Display) {
        self.0.push(format!("{k}: {v}"));
    }
}

fn module_line(maps: &[Map], pc: u64, who: &Who, host: &str) -> String {
    match module_at(maps, pc) {
        Some((name, off)) => format!("{}+0x{off:x}", label(&name, who, host, 159)),
        None => "unknown".into(), // (never an ASLR or heap address in its place)
    }
}

/// The crash record of what the builder saw (`seen`) of run `run`.
#[must_use]
pub fn crash(seen: &Seen, run: &RunFacts, who: &Who, host: &str) -> String {
    let h = Head::parse(&seen.block);
    let mut o = Out(vec!["Claysong crash record 1".into()]);
    o.put("version", label(&h.version, who, host, 128));
    o.put("run_id", if valid_run_id(&h.run_id) { h.run_id.as_str() } else { "unknown" });
    o.put("when", names::utc(seen.when));
    o.put("uptime_s", (seen.when - run.started).max(0));
    o.put("reason", reason(h.reason));
    o.put("thread", label(&h.thread, who, host, 47));
    o.put("module_offset", module_line(&seen.maps, h.pc, who, host));
    o.put("last_present_age_ms", "unknown");
    o.put("log", if run.log.is_empty() { "unknown".into() } else { label(&run.log, who, host, 128) });
    o.put("pid", run.pid);
    o.put("started", names::utc(run.started));
    o.put("signal", h.signal);
    o.put("signal_code", h.signal_code);
    o.put("exception", format!("0x{:x}", h.code));
    let class = if h.fault_address == 0 {
        "null"
    } else if h.fault_address >= h.guest_base && h.fault_address - h.guest_base < h.guest_size {
        "guest window"
    } else {
        "other"
    };
    o.put("fault_address_class", class);
    o.put("stack_source", seen.source.word());
    match &seen.frames {
        Some(frames) => {
            o.put("host_backtrace_method", "Windows unwind (dbghelp, by the builder)");
            for &pc in frames.iter().take(FRAMES) {
                o.put("host_backtrace", module_line(&seen.maps, pc, who, host));
            }
        }
        None => {
            o.put("host_backtrace_method", "frame pointer; may be partial");
            o.put("host_backtrace", module_line(&seen.maps, h.pc, who, host));
            let mut fp = h.fp;
            for _ in 1..FRAMES {
                if fp < h.sp || fp - h.sp > 64 << 20 || fp & 7 != 0 {
                    break;
                }
                let (Some(next), Some(ret)) = (seen.word(fp), fp.checked_add(8).and_then(|a| seen.word(a))) else {
                    break;
                };
                if ret == 0 {
                    break;
                }
                o.put("host_backtrace", module_line(&seen.maps, ret, who, host));
                if next <= fp {
                    break;
                }
                fp = next;
            }
        }
    }
    if h.flags & F_GUEST != 0 {
        for (k, r) in h.guest.iter().enumerate() {
            o.0.push(format!("guest_register: x{k}=0x{r:x}"));
        }
        o.put("guest_backtrace", format!("0x{:x}", h.guest[30]));
        let mut fp = h.guest[29];
        for _ in 0..GUEST_FRAMES {
            if fp == 0 || fp & 15 != 0 || h.guest_size < 16 || fp > h.guest_size - 16 {
                break;
            }
            let at = h.guest_base.wrapping_add(fp);
            let (Some(next), Some(ret)) = (seen.word(at), at.checked_add(8).and_then(|a| seen.word(a))) else {
                break;
            };
            o.put("guest_backtrace", format!("0x{ret:x}"));
            if next <= fp {
                break;
            }
            fp = next;
        }
    }
    o.put(
        "dump",
        match &seen.dump {
            Some(d) if h.flags & F_FILTER != 0 => format!("requested locally, not for sharing ({d})"),
            _ => "off".into(),
        },
    );
    o.put("record_complete", "yes");
    o.0.join("\n") + "\n"
}

fn valid_run_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// The unclean record of run `run`, which ended with no crash handler and no clean end (`head`: its block as it was
/// left; a block never mapped: the game ended before it could be). `quit`: the player had asked to quit; `log_lines`:
/// the log's tail facts (crate::store).
#[must_use]
pub fn unclean(
    head: &Head,
    run: &RunFacts,
    now: i64,
    log_lines: &[String],
    oom: bool,
    who: &Who,
    host: &str,
) -> String {
    let mut o = Out(vec!["Claysong unclean record 1".into()]);
    o.put("version", if head.mapped { label(&head.version, who, host, 128) } else { "unknown".into() });
    o.put("run_id", if valid_run_id(&head.run_id) { head.run_id.as_str() } else { "unknown" });
    o.put("when", names::utc(now));
    o.put("uptime_s", "unknown");
    o.put("reason", "ended without a clean exit");
    o.put("thread", "unknown");
    o.put("module_offset", "unknown");
    o.put("last_present_age_ms", "unknown");
    o.put("log", if run.log.is_empty() { "unknown".into() } else { label(&run.log, who, host, 128) });
    o.put("pid", run.pid);
    o.put("started", names::utc(run.started));
    o.put(
        "crash_handler",
        if head.mapped { "not observed" } else { "not observed (the game ended before it was set up)" },
    );
    o.put("termination_note", "ended from outside or lost power, not necessarily a crash");
    if head.quit {
        o.put("quit_asked", "yes");
    }
    o.0.extend(log_lines.iter().cloned());
    if oom {
        o.put("oom_kill", "yes");
    }
    o.put("dump", "off");
    o.put("record_complete", "yes");
    o.0.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_core::crash_block::{SIZE, Source};

    fn who() -> Who {
        Who { home: "/home/private-user".into(), user: "private-user".into(), ..Who::default() }
    }

    /// (the cases of the game's old C rule, which this replaced)
    #[test]
    fn a_label_with_an_identity_a_path_or_an_address_is_left_out_whole() {
        let w = who();
        for bad in [
            "/home/private-user/game",
            "private-user.dll",
            "PRIVATE-HOST.dll",
            "10.20.30.40",
            "fe80::1",
            "dead::beef",
            "DEAD::BEEF",
            "sead:MainThread",
            "sead::MainThread/path",
            "sead::MainThread\\path",
            "user@example.test",
            "..\\secret",
            "line\ninjected",
            "key:\tvalue",
        ] {
            assert_eq!(label(bad, &w, "private-host", 160), "redacted", "{bad:?}");
        }
        for good in [
            "longshot-game.exe",
            "claysong.exe",
            "libc.so.6",
            "nvoglv64.dll",
            "Presentation Thread",
            "v2.1.0-gabc123",
            "sead::MainThread",
            "sead::TaskMgr::Worker_2",
        ] {
            assert_eq!(label(good, &w, "private-host", 160), good);
        }
        assert_eq!(label("abcdef", &w, "", 3), "abc");
        assert_eq!(label("", &w, "", 3), "unknown");
        assert_eq!(label("\u{e9}", &w, "", 8), "??");
    }

    #[test]
    fn a_module_is_named_from_its_offset_zero_mapping() {
        let maps = build_core::crash_block::parse_maps(
            "1000-2000 r--p 00000000 08:01 1 /home/private-user/game/longshot-game\n\
             3000-5000 r-xp 00001000 08:01 1 /home/private-user/game/longshot-game\n\
             9000-a000 r-xp 00000000 08:01 2 /usr/lib/libc.so.6\n",
        );
        assert_eq!(module_at(&maps, 0x3010), Some(("longshot-game".into(), 0x2010)));
        assert_eq!(module_at(&maps, 0x9004), Some(("libc.so.6".into(), 4)));
        assert_eq!(module_at(&maps, 0x1500), None, "not code");
        assert_eq!(module_at(&maps, 0), None);
        // (virtual offsets that differ from the file's; the same name in another folder, a second instance, and code with
        // no offset-zero mapping: unknown, never a guessed base)
        let maps = build_core::crash_block::parse_maps(
            "00100000-00101000 r--p 00000000 00:01 1 /authored/libgap.so\n\
             00102000-00104000 r-xp 00001000 00:01 1 /authored/libgap.so\n\
             00200000-00201000 r--p 00000000 00:01 2 /other/libgap.so\n\
             00202000-00204000 r-xp 00001000 00:01 2 /other/libgap.so\n\
             00302000-00304000 r-xp 00001000 00:01 3 /missing/libgap.so\n\
             00400000-00401000 r--p 00000000 00:01 1 /authored/libgap.so\n\
             00403000-00405000 r-xp 00002000 00:01 1 /authored/libgap.so\n",
        );
        assert_eq!(module_at(&maps, 0x102020), Some(("libgap.so".into(), 0x2020)));
        assert_eq!(module_at(&maps, 0x202020), Some(("libgap.so".into(), 0x2020)));
        assert_eq!(module_at(&maps, 0x403020), Some(("libgap.so".into(), 0x3020)));
        assert_eq!(module_at(&maps, 0x302020), None);
        assert_eq!(module_at(&maps, 0x100020), None);
    }

    fn canned() -> Seen {
        let mut b = vec![0u8; SIZE];
        b[..8].copy_from_slice(b"LSCRASH1");
        b[16] = 2;
        b[24] = 2; // (fatal signal)
        b[28..32].copy_from_slice(&0xc000_0005u32.to_le_bytes());
        b[32] = 11;
        b[36] = 1;
        b[44] = F_GUEST as u8;
        let put = |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(&mut b, 48, 0x3010); // pc
        put(&mut b, 56, 0x7000); // sp
        put(&mut b, 64, 0x7010); // fp
        put(&mut b, 80, 0x10_0000); // guest base
        put(&mut b, 88, 0x1_0000); // guest size
        put(&mut b, 96, 0x1000); // x0
        put(&mut b, 96 + 29 * 8, 0x100); // x29
        put(&mut b, 96 + 30 * 8, 0x8000_5678); // x30
        b[352..384].copy_from_slice(b"0123456789abcdef0123456789abcdef");
        b[392..398].copy_from_slice(b"v3.1.0");
        b[520..532].copy_from_slice(b"private-user");
        let mut stack = vec![0u8; 64];
        stack[16..24].copy_from_slice(&0x7030u64.to_le_bytes()); // (the frame at fp: the next, then the return)
        stack[24..32].copy_from_slice(&0x3020u64.to_le_bytes());
        let mut guest = vec![0u8; 32];
        guest[8..16].copy_from_slice(&0x8000_1234u64.to_le_bytes());
        Seen {
            block: b,
            maps: build_core::crash_block::parse_maps(
                "3000-5000 r-xp 00000000 08:01 1 /home/private-user/longshot-game\n",
            ),
            memory: vec![(0x7000, stack), (0x10_0100, guest)],
            frames: None,
            source: Source::Copy,
            when: 1_000_100,
            dump: None,
        }
    }

    #[test]
    fn a_crash_record_from_a_canned_block_and_maps() {
        let text = crash(
            &canned(),
            &RunFacts { pid: 42, started: 1_000_000, log: "claysong_log.txt".into() },
            &who(),
            "private-host",
        );
        let r = crate::facts::Record::parse(&text);
        assert_eq!(r.kind, crate::facts::Kind::Crash);
        for line in [
            "version: v3.1.0",
            "run_id: 0123456789abcdef0123456789abcdef",
            "uptime_s: 100",
            "reason: fatal signal",
            "thread: redacted",
            "module_offset: longshot-game+0x10",
            "pid: 42",
            "signal: 11",
            "exception: 0xc0000005",
            "fault_address_class: null",
            "stack_source: the game's own copy",
            "host_backtrace: longshot-game+0x10\nhost_backtrace: longshot-game+0x20",
            "guest_register: x0=0x1000",
            "guest_backtrace: 0x80005678\nguest_backtrace: 0x80001234",
            "dump: off\nrecord_complete: yes\n",
        ] {
            assert!(text.contains(line), "{line:?} not in\n{text}");
        }
        assert!(!text.contains("/home/") && !text.contains("private-user"), "{text}");
        assert!(
            text.lines().skip(1).all(|l| l
                .split_once(": ")
                .is_some_and(|(k, _)| k.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')))
        );
    }

    /// (a hostile block: every address near the top of the space, its walks end, never an overflow)
    #[test]
    fn addresses_at_the_top_of_the_space_end_the_walks() {
        let mut s = canned();
        let put = |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for at in [48, 56, 64, 72, 80, 88, 96 + 29 * 8, 96 + 31 * 8] {
            put(&mut s.block, at, u64::MAX - 7);
        }
        s.memory.push((u64::MAX - 15, vec![0xff; 15]));
        let text = crash(&s, &RunFacts::default(), &who(), "private-host");
        assert!(text.ends_with("record_complete: yes\n"), "{text}");
        let c = build_core::crash_block::Seen::copies(&s.block);
        assert!(c.iter().all(|(at, _)| *at >= u64::MAX - 0x1_0000_0000));
    }

    #[test]
    fn an_unclean_record_says_what_the_builder_knows() {
        let h = Head { mapped: true, quit: true, version: "v3.1.0".into(), ..Head::default() };
        let text = unclean(&h, &RunFacts { pid: 7, started: 0, log: String::new() }, 60, &[], true, &who(), "");
        let r = crate::facts::Record::parse(&text);
        assert!(r.kind == crate::facts::Kind::Unclean && r.quit && r.oom && r.pid == 7);
        let never = unclean(&Head::default(), &RunFacts::default(), 0, &[], false, &who(), "");
        assert!(never.contains("version: unknown") && never.contains("the game ended before it was set up"));
    }
}
