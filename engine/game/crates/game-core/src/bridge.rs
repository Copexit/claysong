//! The control bridge's game commands: Hero's samples, the watches and their polls, and the game's state.
//!
//! The control bridge (host/control.c, docs/dev/reference/control-bridge.md) is the host's: its socket, its JSON and
//! its requests stay there. What it asked of the game through its `HosControlGame` table is here, typed, for
//! `longshot-game`'s `game.h` exports to call. None of it reads guest memory or calls the game: a sample is copied
//! JSON the state tap made on Hero's update ([`crate::state_tap`]), and the state and the map are what travel last saw
//! ([`crate::travel`]). So every function here may be called from the bridge's own thread.
//!
//! | C (`HosControlGame`, what it pointed at) | Rust |
//! |---|---|
//! | `game_state` (`hos_game_state`, host/hos_main.c) | [`state`] |
//! | `map` (`hos_game_current_map`, host/hos_main.c) | [`map`] |
//! | `game_sample_ask` (`hos_game_sample_ask`) | [`sample_ask`] |
//! | `game_sample_cancel` (`hos_game_sample_cancel`) | [`sample_cancel`] |
//! | `game_sample` (`hos_game_sample`) | [`sample`] |
//! | `game_watch` (`hos_game_watch`), with control.c's `game_watch_args` checks | [`watch`], [`Watch::new`] |
//! | `game_poll` (`hos_game_poll`) | [`poll`] |
//!
//! The teleports, the age switch and the destinations (`teleport`, `teleport_result`, `teleport_cancel`, `age`,
//! `destination`) are travel's, and the input recordings' (`record_start` ...) the session's: `longshot-game` calls
//! those directly.

/// The connections the bridge serves at once, each with a watch of its own (`HOS_CONTROL_GAME_CLIENTS`).
pub const CLIENTS: usize = 8;
/// The flags one watch may name (`HOS_CONTROL_GAME_FLAGS`).
pub const WATCH_FLAGS: usize = 64;
/// The longest flag name a watch takes, in bytes (the C kept 48 with its NUL).
pub const FLAG_NAME_MAX: usize = 47;
/// A sample's largest JSON, in bytes (`HOS_CONTROL_GAME_JSON`): 64 watched strings of 63 bytes, each escaped to six
/// JSON bytes a byte, plus the names, the core fields and 32 changes.
pub const SAMPLE_MAX: usize = 32768;
/// The longest a watch waits between samples, in presents (an hour at 60 fps).
pub const EVERY_MAX: i64 = 216_000;

/// What the game is doing, as travel last saw it at Hero's update: 0 before any (`hos_game_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// An event plays (a cutscene, a map change's).
    pub event: bool,
    /// A map is loading.
    pub loading: bool,
    /// Hero is the child.
    pub child: bool,
}

impl State {
    /// Hero's age as the bridge's replies name it: `"child"` or `"adult"`.
    #[must_use]
    pub fn age(self) -> &'static str {
        if self.child { "child" } else { "adult" }
    }
}

impl From<crate::travel::Situation> for State {
    fn from(s: crate::travel::Situation) -> Self {
        Self { event: s.event, loading: s.loading, child: s.child }
    }
}

/// The game's state, `None` before Hero's first update with a save (the bridge's `game_state`; also Discord's and
/// the input recordings').
#[must_use]
pub fn state() -> Option<State> {
    crate::travel::situation().map(Into::into)
}

/// The map the game is in, the last one known (`Sequence_CurrentBanc`), `None` before any (the bridge's `map`).
#[must_use]
pub fn map() -> Option<String> {
    crate::travel::current_map()
}

/// A connection's slot, `0..CLIENTS`: each holds one watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Slot(usize);

impl Slot {
    /// The slot of that number, `None` past the last (the C ignored such a slot).
    #[must_use]
    pub fn new(index: usize) -> Option<Self> {
        (index < CLIENTS).then_some(Self(index))
    }

    /// Its number.
    #[must_use]
    pub fn index(self) -> usize {
        self.0
    }
}

/// Why a watch was not taken (control.c answered these `bad_request`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WatchError {
    /// More flags than [`WATCH_FLAGS`].
    #[error("a watch names at most {WATCH_FLAGS} flags, not {0}")]
    TooManyFlags(usize),
    /// A flag that is no name (1 to 47 letters, digits, `_` or `.`) and no `0x` and 8 hex digits.
    #[error("{0:?} is no flag name (1 to {FLAG_NAME_MAX} letters, digits, _ or .) or 0x and 8 hex digits")]
    BadFlag(String),
    /// A wait between samples outside 1 to [`EVERY_MAX`] presents.
    #[error("every: 1 to {EVERY_MAX} frames, not {0}")]
    BadEvery(i64),
}

impl WatchError {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            WatchError::TooManyFlags(_) => 1,
            WatchError::BadFlag(_) => 2,
            WatchError::BadEvery(_) => 3,
        }
    }
}

/// One flag a watch names: its name as asked (the sample's key) and the hash the game keeps it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchFlag {
    name: String,
    hash: u32,
}

impl WatchFlag {
    /// A flag by its name (`"PlayerStatus.Life"`, hashed as the game hashes it) or by its hash (`"0x31ab5580"`).
    pub fn parse(name: &str) -> Result<Self, WatchError> {
        let bad = || WatchError::BadFlag(name.to_owned());
        let b = name.as_bytes();
        if b.is_empty() || b.len() > FLAG_NAME_MAX {
            return Err(bad());
        }
        if !b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
            return Err(bad());
        }
        let hash = if let Some(hex) = name.strip_prefix("0x") {
            if hex.len() != 8 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(bad());
            }
            u32::from_str_radix(hex, 16).map_err(|_| bad())?
        } else {
            crate::flags::hash(b)
        };
        Ok(Self { name: name.to_owned(), hash })
    }

    /// The name as asked: the key the samples write its value under.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The flag's hash.
    #[must_use]
    pub fn hash(&self) -> u32 {
        self.hash
    }
}

/// A connection's watch (`HosControlOotWatch`): a sample every `every` presents, with the named flags' values and,
/// when asked, the flags that changed since the last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    every: i64,
    flags: Vec<WatchFlag>,
    changes: bool,
}

impl Watch {
    /// A watch, checked as the bridge checks a subscribe request (`game_watch_args` and `every`'s range).
    pub fn new<S: AsRef<str>>(every: i64, flags: &[S], changes: bool) -> Result<Self, WatchError> {
        if !(1..=EVERY_MAX).contains(&every) {
            return Err(WatchError::BadEvery(every));
        }
        if flags.len() > WATCH_FLAGS {
            return Err(WatchError::TooManyFlags(flags.len()));
        }
        let flags = flags.iter().map(|f| WatchFlag::parse(f.as_ref())).collect::<Result<_, _>>()?;
        Ok(Self { every, flags, changes })
    }

    /// The presents between two samples.
    #[must_use]
    pub fn every(&self) -> i64 {
        self.every
    }

    /// The flags whose values each sample carries.
    #[must_use]
    pub fn flags(&self) -> &[WatchFlag] {
        &self.flags
    }

    /// Whether each sample carries the flags that changed since the last.
    #[must_use]
    pub fn changes(&self) -> bool {
        self.changes
    }
}

/// Asks for the next sample made at a safe Hero update: a ticket for [`sample`]. Asks made before that sample is
/// made share one ticket (`hos_game_sample_ask`).
#[must_use]
pub fn sample_ask() -> u64 {
    crate::state_tap::ask()
}

/// Drops an ask that was not answered (`hos_game_sample_cancel`): the state tap stops making samples nobody waits for.
pub fn sample_cancel(ticket: u64) {
    crate::state_tap::cancel(ticket);
}

/// The sample that answers `ticket`, `None` while it is not made yet; ticket 0 reads the last one kept, whatever its
/// age (its frame and time date it). No guest reads (`hos_game_sample`).
#[must_use]
pub fn sample(ticket: u64) -> Option<String> {
    crate::state_tap::sample(ticket)
}

/// Puts a connection's watch in place of the one it had; `None` cancels it and forgets its pending sample
/// (`hos_game_watch`). No guest reads.
pub fn watch(slot: Slot, watch: Option<&Watch>) {
    let tap = watch.map(|w| crate::state_tap::Watch {
        every: w.every,
        changes: w.changes,
        flags: w.flags.iter().map(|f| f.name.clone()).collect(),
    });
    crate::state_tap::watch(slot.index(), tap.as_ref());
}

/// The latest sample a connection's watch made and nobody took yet, taken; `None` when there is none
/// (`hos_game_poll`). No guest reads, no socket.
#[must_use]
pub fn poll(slot: Slot) -> Option<String> {
    crate::state_tap::poll(slot.index())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_a_name_or_a_hash() {
        let life = WatchFlag::parse("PlayerStatus.Life").expect("a name");
        assert_eq!(life.hash(), 0x31ab_5580, "hashed as the game hashes it");
        assert_eq!(life.name(), "PlayerStatus.Life");
        assert_eq!(WatchFlag::parse("0x31ab5580").map(|f| f.hash()), Ok(0x31ab_5580));
        assert_eq!(WatchFlag::parse("0xABCDEF01").map(|f| f.hash()), Ok(0xabcd_ef01));
        let long = "a".repeat(48);
        for bad in ["", "a b", "Life!", "0x123", "0x1234567g", "0x123456789", long.as_str()] {
            assert_eq!(WatchFlag::parse(bad).map_err(|e| e.code()), Err(2), "{bad:?}");
        }
        assert!(WatchFlag::parse(&"a".repeat(47)).is_ok(), "47 bytes is the most");
    }

    #[test]
    fn a_watch_is_checked_as_the_bridge_checks_it() {
        let w = Watch::new(60, &["PlayerStatus.Life", "0xfbe01da1"], true).expect("a watch");
        assert_eq!((w.every(), w.flags().len(), w.changes()), (60, 2, true));
        assert_eq!(Watch::new::<&str>(0, &[], false), Err(WatchError::BadEvery(0)));
        assert_eq!(Watch::new::<&str>(EVERY_MAX + 1, &[], false).map_err(|e| e.code()), Err(3));
        let many: Vec<String> = (0..=WATCH_FLAGS).map(|i| format!("F{i}")).collect();
        assert_eq!(Watch::new(1, &many, false), Err(WatchError::TooManyFlags(WATCH_FLAGS + 1)));
        assert!(Watch::new(1, &many[..WATCH_FLAGS], false).is_ok());
    }

    #[test]
    fn a_slot_is_one_of_the_clients() {
        assert_eq!(Slot::new(7).map(Slot::index), Some(7));
        assert_eq!(Slot::new(CLIENTS), None);
    }

    #[test]
    fn the_state_names_links_age() {
        let s = State { event: false, loading: true, child: true };
        assert_eq!((s.event, s.loading, s.age()), (false, true, "child"));
        assert_eq!(State { event: false, loading: false, child: false }.age(), "adult");
    }
}
