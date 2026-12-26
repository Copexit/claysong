//! The mods' ExeFS patches, switched at a start without a build (the Modding API spec's 8.4).
//!
//! A mod's ExeFS patches are written into the game's image before its code is translated. The build takes a mod's
//! patches whether it is on or off (the builder's `game_files::switches`): each such mod is a switch, and the image
//! holds the game as with every switch on. Its table, `exefs_switch.txt` in the game folder, has for every byte a
//! switch writes first what is there with every switch off, then each byte written there in the mods' order, with its
//! switch (or "always": a mod built in for good). The switches are set once, before any of the game's code runs: the
//! bytes of each switch on, the game's own where none is, and each switch's byte (`hos_patch_on[n]`, [`Applied::on`]):
//! a function a switched mod's code changes was translated for every state of its switches, and picks its version at
//! its entry by them.
//!
//! What lives here is the decision, as data: [`parse`] reads the build's table, [`apply`] says which bytes to set;
//! `longshot-game` writes them into guest memory. Which switch is on is the loader's ([`super::Loader::switch_on`]:
//! the mod it names is on at this start).

/// A byte of the table that is the game's own (every switch off).
pub const SET_GAME: u8 = 0xFF;
/// A byte of a mod built in for good.
pub const SET_ALWAYS: u8 = 0xFE;
/// The most switches.
pub const SWITCH_MAX: usize = 254;

/// The build's switch tables, as the translated game exports them.
#[derive(Debug, Clone, Copy)]
pub struct Tables<'a> {
    /// How many switches there are (`hos_patch_count`).
    pub count: usize,
    /// Each byte's place, an offset from main's guest address (`hos_patch_write_off`).
    pub offsets: &'a [u32],
    /// Each byte (`hos_patch_write_byte`).
    pub bytes: &'a [u8],
    /// Each byte's switch, or [`SET_GAME`] or [`SET_ALWAYS`] (`hos_patch_write_set`).
    pub sets: &'a [u8],
}

/// What [`apply`] decided.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Applied {
    /// Each switch's byte for `hos_patch_on[]`, in order.
    pub on: Vec<bool>,
    /// The bytes to write, in the table's order (a later one at the same place wins), as (offset, byte).
    pub writes: Vec<(u32, u8)>,
}

impl Applied {
    /// How many switches are on.
    #[must_use]
    pub fn count_on(&self) -> usize {
        self.on.iter().filter(|&&o| o).count()
    }
}

/// The switches set as `on` says (switch number to on), and the bytes that match them: the game's own, a mod's built
/// in for good, and each switched-on mod's, in the table's order.
#[must_use]
pub fn apply(t: &Tables<'_>, on: impl Fn(usize) -> bool) -> Applied {
    let count = t.count.min(SWITCH_MAX);
    let on: Vec<bool> = (0..count).map(on).collect();
    let n = t.offsets.len().min(t.bytes.len()).min(t.sets.len());
    let writes = (0..n)
        .filter(|&i| {
            let s = t.sets[i];
            s == SET_GAME || s == SET_ALWAYS || on.get(usize::from(s)).copied().unwrap_or(false)
        })
        .map(|i| (t.offsets[i], t.bytes[i]))
        .collect();
    Applied { on, writes }
}

/// The table's name, in the game folder.
pub const FILE: &str = "exefs_switch.txt";
/// The most bytes of the table read.
pub const FILE_MAX: usize = 64 << 20;

/// The build's table, read: each switch's mod, and every byte's place, value and switch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// Each switch's mod, by number: its id.
    pub mods: Vec<String>,
    /// Each byte's place (`hos_patch_write_off`).
    pub offsets: Vec<u32>,
    /// Each byte.
    pub bytes: Vec<u8>,
    /// Each byte's switch, or [`SET_GAME`].
    pub sets: Vec<u8>,
}

impl Parsed {
    /// The table as [`apply`] reads it.
    #[must_use]
    pub fn tables(&self) -> Tables<'_> {
        Tables { count: self.mods.len(), offsets: &self.offsets, bytes: &self.bytes, sets: &self.sets }
    }
}

/// A line of the build's `exefs_switch.txt` that is not one of the build's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: not one of the build's ({text:?})")]
pub struct SwitchError {
    /// Its number, from 1.
    pub line: usize,
    /// The line.
    pub text: String,
}

/// The build's `exefs_switch.txt` (`switch <n> <mod>`, then `write <hex offset> <hex byte> <game or n>`, tab-separated),
/// or why it cannot be used: a line out of shape, a switch not numbered in order, a byte of a switch it does not name,
/// more than [`SWITCH_MAX`] switches, an offset past 32 bits. The whole table or none: a byte left out would leave a
/// mod half switched.
pub fn parse(text: &str) -> Result<Parsed, SwitchError> {
    let mut p = Parsed::default();
    for (k, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || SwitchError { line: k + 1, text: line.to_owned() };
        let f: Vec<&str> = line.split('\t').collect();
        match f[..] {
            ["switch", n, m] if !m.is_empty() => {
                if n.parse::<usize>().ok() != Some(p.mods.len()) || p.mods.len() >= SWITCH_MAX || !p.offsets.is_empty()
                {
                    return Err(bad());
                }
                p.mods.push(m.to_owned());
            }
            ["write", off, byte, set] => {
                let off = u32::from_str_radix(off, 16).map_err(|_| bad())?;
                let byte = u8::from_str_radix(byte, 16).map_err(|_| bad())?;
                let set = match set {
                    "game" => SET_GAME,
                    "always" => SET_ALWAYS,
                    n => n.parse::<u8>().ok().filter(|&n| usize::from(n) < p.mods.len()).ok_or_else(bad)?,
                };
                p.offsets.push(off);
                p.bytes.push(byte);
                p.sets.push(set);
            }
            _ => return Err(bad()),
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_then_each_switch_on_in_order() {
        let t = Tables {
            count: 2,
            offsets: &[0x10, 0x10, 0x10, 0x20, 0x30],
            bytes: &[0xAA, 0x01, 0x02, 0x03, 0x04],
            sets: &[SET_GAME, 0, 1, SET_ALWAYS, 0],
        };
        let a = apply(&t, |s| s == 1);
        assert_eq!(a.on, [false, true]);
        assert_eq!(a.writes, [(0x10, 0xAA), (0x10, 0x02), (0x20, 0x03)]);
        assert_eq!(a.count_on(), 1);
    }

    #[test]
    fn the_builds_table_is_read_whole_or_not_at_all() {
        let text = "# exefs_switch.txt 1: test\nswitch\t0\tdata\nswitch\t1\ta/mod\n\
                    write\t330\taa\tgame\nwrite\t330\t07\t0\nwrite\t330\t09\t1\n";
        let p = parse(text).unwrap();
        assert_eq!(p.mods, ["data", "a/mod"]);
        let a = apply(&p.tables(), |s| s == 0);
        assert_eq!(a.writes, [(0x330, 0xaa), (0x330, 0x07)], "the game's byte, then the switch's that is on");
        let none = apply(&p.tables(), |_| false);
        assert_eq!(none.writes, [(0x330, 0xaa)], "every switch off: the game's own");
        for bad in [
            "switch\t1\tx\n",
            "switch\t0\tx\nwrite\t10\t00\t1\n",
            "write\t1_0000_0000\t00\tgame\n",
            "switch\t0\tx\nwrite\t10\t100\t0\n",
            "write\t10\t00\n",
            "switch\t0\tx\nwrite\t10\t00\t0\nswitch\t1\ty\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
