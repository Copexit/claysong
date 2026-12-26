//! The game's message files (MSBT), read and written. Ported from the MSBT half of `host/mod_text.c` (at 336075ba).
//!
//! The bytes may come from a mod (a whole archive it serves), so nothing in them is trusted, and everything is
//! bounded: [`MAX`] bytes, [`LABELS`] texts and labels, [`SLOTS_MAX`] label slots.
//!
//! **The format.** `"MsgStdBn"`, a byte-order mark (FF FE: little-endian; the game's are, and only those are read), u16
//! 0, u8 encoding (0 UTF-8, 1 UTF-16), u8 version (3), u16 sections, u16 0, u32 file size, 10 bytes of 0. Then sections,
//! each 4 bytes of magic, u32 size, 8 bytes of 0, the data, padded with 0xAB to 16 bytes. The game's have two:
//!
//! - LBL1, the labels: u32 slots; slots of (u32 labels, u32 offset into the section); each label u8 length, its bytes,
//!   u32 index of its text. A label is in slot `hash % slots`, `hash = hash * 0x492 + byte` over its bytes, 32-bit.
//! - TXT2, the texts: u32 texts, u32 offset of each into the section, the texts: in the encoding, each with its
//!   terminator, the game's control tags inside.
//!
//! A file with any other section is read ([`Msbt::other`]), not written: what such a section means for its texts is
//! not known here.

use crate::bin::{align_up, put_u16, put_u32, u32_at};
use crate::text::Encoding;
use crate::text::tags::{self, TagError, Tags};

/// Bytes of a message file, at most.
pub const MAX: usize = 16 << 20;
/// Texts (and labels) of a message file, at most.
pub const LABELS: usize = 65536;
/// LBL1's slots, at most.
pub const SLOTS_MAX: u32 = 4096;
/// The slots of a file made new, or read without labels (the game's own count).
pub const SLOTS_DEFAULT: u32 = 101;

/// One text of a message file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its label's bytes, `None` for a text no label names (kept as it is).
    pub label: Option<Vec<u8>>,
    /// Its bytes in the file's encoding, the terminator included.
    pub text: Vec<u8>,
}

/// A message file read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msbt {
    /// Its texts' encoding.
    pub encoding: Encoding,
    /// Its version byte (0 is written as 3).
    pub version: u8,
    /// LBL1's slots.
    pub slots: u32,
    /// Whether it has a section that is not LBL1 or TXT2: such a file is not written.
    pub other: bool,
    /// Its texts, in their order.
    pub entries: Vec<Entry>,
}

/// Why a message file could not be read, written or changed. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MsbtError {
    /// No `MsgStdBn`, too short or over [`MAX`].
    #[error("not a message file (MsgStdBn)")]
    NotMsbt,
    /// A big-endian file.
    #[error("a big-endian message file (only little-endian ones are read)")]
    BigEndian,
    /// An encoding byte other than 0 or 1.
    #[error("a message file in an encoding other than UTF-8 or UTF-16")]
    Encoding,
    /// A section past the file's end.
    #[error("a section past the file's end")]
    SectionPastEnd,
    /// No TXT2.
    #[error("a message file without its texts (TXT2)")]
    NoTexts,
    /// TXT2's table does not fit it, or holds more than [`LABELS`].
    #[error("its texts' table does not fit")]
    TextsTable,
    /// A text's offset outside TXT2.
    #[error("a text's offset is outside its section")]
    TextOutside,
    /// LBL1 shorter than its count.
    #[error("its labels' section is cut short")]
    LabelsCut,
    /// LBL1's slots do not fit it, are 0 or more than [`SLOTS_MAX`].
    #[error("its labels' table does not fit")]
    LabelsTable,
    /// More than [`LABELS`] labels.
    #[error("too many labels")]
    TooManyLabels,
    /// A label outside LBL1.
    #[error("a label outside its section")]
    LabelOutside,
    /// A label whose index is past the texts, or names a text named already.
    #[error("a label names no text, or one named already")]
    LabelIndex,
    /// A label with a NUL.
    #[error("a label with a NUL")]
    LabelNul,
    /// A new label for a file with [`LABELS`] texts already.
    #[error("the file has the most labels it can")]
    Full,
    /// A text whose tags are wrong.
    #[error("{0}")]
    Tag(#[from] TagError),
    /// Writing a file with another section (see [`Msbt::other`]).
    #[error("its message file has a section this does not write")]
    Other,
    /// Writing a file over [`MAX`] bytes, or with a label of 0 or over 255 bytes, or slots out of range.
    #[error("the message file would be over 16 MiB, or a label is empty or over 255 bytes")]
    TooLarge,
}

impl MsbtError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            MsbtError::NotMsbt => "msbt.not_msbt",
            MsbtError::BigEndian => "msbt.big_endian",
            MsbtError::Encoding => "msbt.encoding",
            MsbtError::SectionPastEnd => "msbt.section_past_end",
            MsbtError::NoTexts => "msbt.no_texts",
            MsbtError::TextsTable => "msbt.texts_table",
            MsbtError::TextOutside => "msbt.text_outside",
            MsbtError::LabelsCut => "msbt.labels_cut",
            MsbtError::LabelsTable => "msbt.labels_table",
            MsbtError::TooManyLabels => "msbt.too_many_labels",
            MsbtError::LabelOutside => "msbt.label_outside",
            MsbtError::LabelIndex => "msbt.label_index",
            MsbtError::LabelNul => "msbt.label_nul",
            MsbtError::Full => "msbt.full",
            MsbtError::Tag(e) => e.code(),
            MsbtError::Other => "msbt.other",
            MsbtError::TooLarge => "msbt.too_large",
        }
    }
}

/// The hash slot of a label (LBL1's rule).
#[must_use]
pub fn slot(label: &[u8], slots: u32) -> u32 {
    let h = label.iter().fold(0u32, |h, &c| h.wrapping_mul(0x492).wrapping_add(u32::from(c)));
    if slots == 0 { 0 } else { h % slots }
}

fn rd(d: &[u8], at: usize) -> usize {
    // (every caller checked the four bytes are inside first)
    u32_at(d, at).unwrap_or(0) as usize
}

impl Msbt {
    /// An empty file in an encoding (a message file a mod makes): version 3, [`SLOTS_DEFAULT`] slots.
    #[must_use]
    pub fn new(encoding: Encoding) -> Msbt {
        Msbt { encoding, version: 3, slots: SLOTS_DEFAULT, other: false, entries: Vec::new() }
    }

    /// A message file read from its bytes.
    pub fn read(d: &[u8]) -> Result<Msbt, MsbtError> {
        let n = d.len();
        if !(0x20..=MAX).contains(&n) || !d.starts_with(b"MsgStdBn") {
            return Err(MsbtError::NotMsbt);
        }
        if d[8] != 0xFF || d[9] != 0xFE {
            return Err(MsbtError::BigEndian);
        }
        let encoding = match d[12] {
            0 => Encoding::Utf8,
            1 => Encoding::Utf16,
            _ => return Err(MsbtError::Encoding),
        };
        let sections = usize::from(u16::from_le_bytes([d[14], d[15]]));
        let (mut at, mut lbl, mut txt, mut other) = (0x20usize, None, None, false);
        for _ in 0..sections {
            if at + 16 > n {
                return Err(MsbtError::SectionPastEnd);
            }
            let size = rd(d, at + 4);
            if size > n - at - 16 {
                return Err(MsbtError::SectionPastEnd);
            }
            match &d[at..at + 4] {
                b"LBL1" => lbl = Some((at + 16, size)),
                b"TXT2" => txt = Some((at + 16, size)),
                _ => other = true,
            }
            at = align_up(at + 16 + size, 16);
        }
        let Some((txt, txt_n)) = txt.filter(|&(_, size)| size >= 4) else {
            return Err(MsbtError::NoTexts);
        };
        let count = rd(d, txt);
        if count > LABELS || 4 + count * 4 > txt_n {
            return Err(MsbtError::TextsTable);
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let a = rd(d, txt + 4 + 4 * i);
            let b = if i + 1 < count { rd(d, txt + 8 + 4 * i) } else { txt_n };
            if a < 4 + count * 4 || b < a || b > txt_n {
                return Err(MsbtError::TextOutside);
            }
            entries.push(Entry { label: None, text: d[txt + a..txt + b].to_vec() });
        }
        let slots = match lbl {
            None => SLOTS_DEFAULT,
            Some((lbl, lbl_n)) => {
                if lbl_n < 4 {
                    return Err(MsbtError::LabelsCut);
                }
                let slots = rd(d, lbl);
                if slots == 0 || slots > SLOTS_MAX as usize || 4 + slots * 8 > lbl_n {
                    return Err(MsbtError::LabelsTable);
                }
                let mut total = 0usize;
                for s in 0..slots {
                    let k = rd(d, lbl + 4 + 8 * s);
                    let mut p = rd(d, lbl + 8 + 8 * s);
                    total += k;
                    if total > LABELS {
                        return Err(MsbtError::TooManyLabels);
                    }
                    for _ in 0..k {
                        if p >= lbl_n {
                            return Err(MsbtError::LabelOutside);
                        }
                        let len = usize::from(d[lbl + p]);
                        if len == 0 || p + 1 + len + 4 > lbl_n {
                            return Err(MsbtError::LabelOutside);
                        }
                        let idx = rd(d, lbl + p + 1 + len);
                        if idx >= entries.len() || entries[idx].label.is_some() {
                            return Err(MsbtError::LabelIndex);
                        }
                        let name = &d[lbl + p + 1..lbl + p + 1 + len];
                        if name.contains(&0) {
                            return Err(MsbtError::LabelNul);
                        }
                        entries[idx].label = Some(name.to_vec());
                        p += 1 + len + 4;
                    }
                }
                slots as u32
            }
        };
        Ok(Msbt { encoding, version: d[13], slots, other, entries })
    }

    /// The place of the text `label` names.
    #[must_use]
    pub fn find(&self, label: &[u8]) -> Option<usize> {
        self.entries.iter().position(|e| e.label.as_deref() == Some(label))
    }

    /// The text `label` names.
    #[must_use]
    pub fn get(&self, label: &[u8]) -> Option<&Entry> {
        self.find(label).map(|i| &self.entries[i])
    }

    /// `label` given `text` (a text with tags, written with `tags`): its text replaced when it has one, else added at
    /// the end.
    pub fn set(&mut self, label: &str, text: &str, tags: Tags<'_>) -> Result<(), MsbtError> {
        let bytes = tags::encode(self.encoding, text, tags)?;
        if let Some(at) = self.find(label.as_bytes()) {
            self.entries[at].text = bytes;
            return Ok(());
        }
        if self.entries.len() >= LABELS {
            return Err(MsbtError::Full);
        }
        self.entries.push(Entry { label: Some(label.as_bytes().to_vec()), text: bytes });
        Ok(())
    }

    /// The label taken away: its text stays, unnamed, so no other index moves. `false` when it has none.
    pub fn remove(&mut self, label: &[u8]) -> bool {
        match self.find(label) {
            Some(at) => {
                self.entries[at].label = None;
                true
            }
            None => false,
        }
    }

    /// The file's bytes: LBL1 (each slot's labels in their texts' order) and TXT2, each padded with 0xAB.
    pub fn write(&self) -> Result<Vec<u8>, MsbtError> {
        if self.other {
            return Err(MsbtError::Other);
        }
        if self.slots == 0 || self.slots > SLOTS_MAX {
            return Err(MsbtError::TooLarge);
        }
        let slots = self.slots as usize;
        let mut labels = 4 + 8 * slots;
        let mut texts = 4 + 4 * self.entries.len();
        for e in &self.entries {
            if let Some(l) = &e.label {
                if l.is_empty() || l.len() > 255 {
                    return Err(MsbtError::TooLarge);
                }
                labels += 1 + l.len() + 4;
            }
            texts += e.text.len();
        }
        let total = 0x20 + 16 + align_up(labels, 16) + 16 + align_up(texts, 16);
        if total > MAX {
            return Err(MsbtError::TooLarge);
        }
        let mut o = vec![0u8; total];
        o[..8].copy_from_slice(b"MsgStdBn");
        o[8] = 0xFF;
        o[9] = 0xFE;
        o[12] = self.encoding as u8;
        o[13] = if self.version == 0 { 3 } else { self.version };
        put_u16(&mut o, 14, 2);
        put_u32(&mut o, 18, total as u32);
        let l = 0x20;
        o[l..l + 4].copy_from_slice(b"LBL1");
        put_u32(&mut o, l + 4, labels as u32);
        let ld = l + 16;
        put_u32(&mut o, ld, self.slots);
        // (each label's slot hashed once: a slot's labels in their texts' order)
        let mut by_slot: Vec<Vec<(usize, &[u8])>> = vec![Vec::new(); slots];
        for (i, e) in self.entries.iter().enumerate() {
            if let Some(name) = e.label.as_deref() {
                by_slot[slot(name, self.slots) as usize].push((i, name));
            }
        }
        let mut p = 4 + 8 * slots;
        for (s, names) in by_slot.iter().enumerate() {
            let mut k = 0u32;
            put_u32(&mut o, ld + 8 + 8 * s, p as u32);
            for &(i, name) in names {
                o[ld + p] = name.len() as u8;
                o[ld + p + 1..ld + p + 1 + name.len()].copy_from_slice(name);
                put_u32(&mut o, ld + p + 1 + name.len(), i as u32);
                p += 1 + name.len() + 4;
                k += 1;
            }
            put_u32(&mut o, ld + 4 + 8 * s, k);
        }
        o[ld + labels..ld + align_up(labels, 16)].fill(0xAB);
        let t = ld + align_up(labels, 16);
        o[t..t + 4].copy_from_slice(b"TXT2");
        put_u32(&mut o, t + 4, texts as u32);
        let td = t + 16;
        put_u32(&mut o, td, self.entries.len() as u32);
        let mut q = 4 + 4 * self.entries.len();
        for (i, e) in self.entries.iter().enumerate() {
            put_u32(&mut o, td + 4 + 4 * i, q as u32);
            o[td + q..td + q + e.text.len()].copy_from_slice(&e.text);
            q += e.text.len();
        }
        o[td + texts..td + align_up(texts, 16)].fill(0xAB);
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Msbt {
        let mut m = Msbt::new(Encoding::Utf8);
        m.set("Hello", "Hi {{you}}", Tags::game()).unwrap();
        m.set("Bye", "See you{page}", Tags::game()).unwrap();
        m.entries.push(Entry { label: None, text: b"unnamed\0".to_vec() });
        m
    }

    #[test]
    fn writes_and_reads_back() {
        let m = sample();
        let b = m.write().unwrap();
        assert_eq!(b.len() % 16, 0);
        assert_eq!(u32_at(&b, 18).unwrap() as usize, b.len());
        let back = Msbt::read(&b).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.get(b"Hello").unwrap().text, b"Hi {you}\0");
        assert_eq!(back.write().unwrap(), b, "a file read and written is the same bytes");
    }

    #[test]
    fn labels_go_in_their_slots() {
        assert_eq!(slot(b"", 101), 0);
        assert_eq!(slot(b"A", 101), 65);
        assert_eq!(slot(b"AB", 101), (65 * 0x492 + 66) % 101);
        assert_eq!(slot(b"x", 0), 0);
    }

    #[test]
    fn remove_keeps_the_text() {
        let mut m = sample();
        assert!(m.remove(b"Hello"));
        assert!(!m.remove(b"Hello"));
        assert_eq!(m.entries.len(), 3);
        assert!(m.find(b"Hello").is_none());
    }

    #[test]
    fn refuses_what_is_broken() {
        assert_eq!(Msbt::read(b"MsgStdBn"), Err(MsbtError::NotMsbt));
        let good = sample().write().unwrap();
        let mut b = good.clone();
        b[8] = 0xFE;
        b[9] = 0xFF;
        assert_eq!(Msbt::read(&b), Err(MsbtError::BigEndian));
        let mut b = good.clone();
        b[12] = 2;
        assert_eq!(Msbt::read(&b), Err(MsbtError::Encoding));
        let mut b = good.clone();
        put_u16(&mut b, 14, 3);
        assert_eq!(Msbt::read(&b), Err(MsbtError::SectionPastEnd));
        let mut b = good.clone();
        b[0x20..0x24].copy_from_slice(b"ATR1");
        let other = Msbt::read(&b).unwrap();
        assert!(other.other);
        assert_eq!(other.write(), Err(MsbtError::Other));
        let mut b = good;
        // (the first label slot that has labels pointed past the section)
        let ld = 0x30;
        let first = (0..101).find(|s| u32_at(&b, ld + 4 + 8 * s).unwrap() > 0).unwrap();
        put_u32(&mut b, ld + 8 + 8 * first, 0xFFFF);
        assert_eq!(Msbt::read(&b), Err(MsbtError::LabelOutside));
    }

    #[test]
    fn a_wrong_tag_fails_the_set() {
        let mut m = Msbt::new(Encoding::Utf16);
        assert_eq!(m.set("L", "{bold}", Tags::game()).unwrap_err().code(), "text.tag_unknown");
        assert!(m.entries.is_empty());
    }
}
