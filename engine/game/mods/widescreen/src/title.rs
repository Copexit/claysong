//! The area title card's large frame at the picture's width (#1841, `host/hos_wide_ui.c`'s title strips): each of its
//! eight quarters (four corners and their shadows, a 1920-unit picture each) is drawn in three strips instead of being
//! stretched. The outside and middle ornaments keep their own size; only the plain line between them is drawn longer
//! (or shorter, on a narrower screen) to reach the picture's side. The artwork, its noise and its distortion take the
//! same cuts, their generated coordinates too, so the reveal runs on without a jump at the strips' joins.
//!
//! As the pause menu's background ([`crate::bg`]): at `ui.pictureConstants` the quarter's record is packed three times,
//! once per strip; the drawer keeps the first strip's constants, and the other two are drawn just before it at its
//! draw (`ui.pictureDraw`). The plan publishes how far the frame reaches ([`crate::Shape::title_ex`]) once a present;
//! the packs take it then, and a draw uses what was packed, so a change of the setting never splits one quarter. A
//! record the guards do not know (another texture count, size or sampling) is drawn as the game packed it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::wide::has_draw_picture;
use crate::wide::{PictureSite, draw_piece, drawer_packed};
use game_core::mem;
use guest::GuestCtx;

use crate::names::Rule;
use crate::state::with_ui;

/// A record's bytes, as the pack reads them.
pub const RECORD: usize = 0x640;
/// The frame's quarter picture across, and its cuts: the outside ornament, the plain line, the middle ornament.
const CUTS: [f32; 4] = [0.0, 384.0, 1752.0, 1920.0];
/// The quarter's width.
const WIDTH: f32 = 1920.0;
/// The quarter's height.
const HEIGHT: f32 = 1080.0;
/// The record's opacity (a float).
const ALPHA: usize = 0x20;
/// Its 3x4 matrix, by rows of four floats.
const MATRIX: usize = 0x40;
/// Its size across, then up.
const SIZE: usize = 0xb0;
/// Its three textures' corner coordinates (two rows, left then right, u and v each).
const UV: [usize; 3] = [0xc0, 0x110, 0x150];
/// The two generated coordinate sets' transforms (two rows of two floats, then their translations).
const GENERATED: [usize; 2] = [0x130, 0x170];
/// ... and the texture sizes they divide by.
const GENERATED_SIZE: [usize; 2] = [0x108, 0x190];
/// Its flags: the low three bits its texture count.
const FLAGS: usize = 0x630;
/// The drawers prepared at once at most (eight quarters, each perhaps in two frames' arenas).
pub const SLOTS: usize = 32;

/// One strip: drawn `width` across with its centre at `centre` (canvas units from the frame's), from `source0` to
/// `source1` of the quarter's picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    /// Its width.
    pub width: f32,
    /// Its centre's move.
    pub centre: f32,
    /// Where it starts in the picture (0 to 1).
    pub source0: f32,
    /// Where it ends.
    pub source1: f32,
}

/// The three strips of a quarter reaching `extension` further out (`right`: a right-hand quarter, mirrored), `None`
/// when there is nothing to change or the line would vanish.
#[must_use]
pub fn strips(extension: f32, right: bool) -> Option<[Strip; 3]> {
    if extension == 0.0 || !extension.is_finite() || extension <= -(CUTS[2] - CUTS[1]) {
        return None;
    }
    let dest = [CUTS[0], CUTS[1], CUTS[2] + extension, CUTS[3] + extension];
    let mut out = [Strip { width: 0.0, centre: 0.0, source0: 0.0, source1: 0.0 }; 3];
    for i in 0..3 {
        let s = Strip {
            width: dest[i + 1] - dest[i],
            centre: -WIDTH / 2.0 - extension + (dest[i] + dest[i + 1]) * 0.5,
            source0: CUTS[i] / WIDTH,
            source1: CUTS[i + 1] / WIDTH,
        };
        if right {
            out[2 - i] =
                Strip { width: s.width, centre: -s.centre, source0: 1.0 - s.source1, source1: 1.0 - s.source0 };
        } else {
            out[i] = s;
        }
    }
    Some(out)
}

fn get(b: &[u8; RECORD], at: usize) -> f32 {
    f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put(b: &mut [u8; RECORD], at: usize, v: f32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The record for one strip of the quarter's record `rec`: its across column scaled and its origin moved, every
/// texture's coordinates cut at the strip's ends, and the generated coordinates' transforms composed with the cut, so
/// each strip samples only its part of the effect rather than starting it again.
#[must_use]
pub fn strip_record(rec: &[u8; RECORD], s: Strip) -> [u8; RECORD] {
    let mut out = *rec;
    for row in 0..3 {
        let o = MATRIX + 16 * row;
        let x = get(rec, o);
        put(&mut out, o, x * (s.width / WIDTH));
        put(&mut out, o + 12, get(rec, o + 12) + x * s.centre);
    }
    for base in UV {
        for row in 0..2 {
            for component in 0..2 {
                let o = base + row * 16 + component * 4;
                let (l, r) = (get(rec, o), get(rec, o + 8));
                put(&mut out, o, l + (r - l) * s.source0);
                put(&mut out, o + 8, l + (r - l) * s.source1);
            }
        }
    }
    // (the generated sets start from the quad's position: .5 + (position - .5) * pane size / texture size)
    let span = s.source1 - s.source0;
    for (m, size) in GENERATED.into_iter().zip(GENERATED_SIZE) {
        let ratio = get(rec, SIZE) / get(rec, size);
        let shift = s.source0 * ratio + 0.5 * (1.0 - span) * (1.0 - ratio);
        for row in 0..2 {
            let (column, translation) = (m + row * 8, m + 16 + row * 4);
            let x = get(rec, column);
            put(&mut out, column, x * span);
            put(&mut out, translation, get(rec, translation) + x * shift);
        }
    }
    out
}

/// Whether a quarter's record is one the strips know: three textures, the 1920 x 1080 picture, generated coordinates
/// over textures of a size; and drawn (its opacity above 0).
#[must_use]
pub fn record_known(rec: &[u8; RECORD]) -> bool {
    let flags = u32::from_le_bytes([rec[FLAGS], rec[FLAGS + 1], rec[FLAGS + 2], rec[FLAGS + 3]]);
    let (w, h) = (get(rec, SIZE), get(rec, SIZE + 4));
    flags & 7 == 3
        && get(rec, ALPHA) > 0.0
        && w.is_finite()
        && h.is_finite()
        && (w - WIDTH).abs() <= 0.01
        && (h - HEIGHT).abs() <= 0.01
        && GENERATED_SIZE.iter().all(|&at| get(rec, at).is_finite() && get(rec, at) > 0.0)
}

/// Whether the picture's material samples as the strips expect (its first sampler plain, the two generated sets
/// clamped from the quad's position): read from the game's material at the picture's +0x30.
fn material_known(picture: u64) -> bool {
    let Some(material) = mem::read::<u64>(picture, 0x30).filter(|&m| m != 0) else { return false };
    let mode = mem::read::<u32>(material, 0x58).unwrap_or(0);
    let Some(samplers) = mem::read::<u64>(material, 0x30).filter(|&s| s != 0) else { return false };
    let byte = |at| mem::read::<u8>(samplers, at);
    (mode >> 15) & 7 == 3
        && byte(0x20) == Some(0)
        && byte(0x70) == Some(6)
        && byte(0xc0) == Some(6)
        && byte(0x71) == Some(0)
        && byte(0xc1) == Some(0)
}

/// One drawer's strips.
#[derive(Debug, Clone, Copy, Default)]
struct Prepared {
    drawer: u64,
    /// What the drawer keeps: the first strip's pack.
    own: [u64; 3],
    /// The other two strips' packs.
    out: [[u64; 3]; 2],
    /// Its strips are being drawn now (their draw reaches the site again: it is left alone).
    drawing: bool,
    /// When it was packed, to free the oldest first.
    sequence: u64,
}

struct Table {
    slots: [Prepared; SLOTS],
    sequence: u64,
}

static TABLE: Mutex<Table> = Mutex::new(Table {
    slots: [Prepared { drawer: 0, own: [0; 3], out: [[0; 3]; 2], drawing: false, sequence: 0 }; SLOTS],
    sequence: 0,
});

/// The strips were told in the log once.
static TOLD: AtomicBool = AtomicBool::new(false);

fn table() -> std::sync::MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A slot for `drawer`: its own, else a free one, else the oldest not being drawn.
fn slot(s: &[Prepared; SLOTS], drawer: u64) -> Option<usize> {
    s.iter()
        .position(|x| x.drawer == drawer)
        .or_else(|| s.iter().position(|x| x.drawer == 0))
        .or_else(|| s.iter().enumerate().filter(|(_, x)| !x.drawing).min_by_key(|(_, x)| x.sequence).map(|(i, _)| i))
}

fn forget(drawer: u64) {
    let mut t = table();
    if let Some(x) = t.slots.iter_mut().find(|x| x.drawer == drawer && !x.drawing) {
        x.drawer = 0;
    }
}

/// At `ui.pictureConstants`, after a picture's record was packed, before the drawer keeps what it returned: a quarter
/// of the title card's frame packed in three strips. Whether it was (the pause background's split is not asked then).
pub(crate) fn constants(g: &mut GuestCtx<'_>) -> bool {
    let site = PictureSite::of(g);
    let (rule, extension) = with_ui(|ui| (ui.node(site.pane.0).map(|n| n.class.rule), ui.shape.title_ex));
    let right = match rule {
        Some(Rule::TitleFrameLeft) => false,
        Some(Rule::TitleFrameRight) => true,
        _ => return false,
    };
    let Some(cut) = strips(extension, right) else {
        forget(site.drawer);
        return false;
    };
    let mut rec = [0u8; RECORD];
    if !mem::read_bytes(site.record, 0, &mut rec) {
        return false;
    }
    if !record_known(&rec) || !material_known(site.drawer) {
        forget(site.drawer);
        return false;
    }
    // (the second and third strips, then the first: the drawer's own, which the pack leaves at `out` last)
    let mut made = [[0u64; 3]; 3];
    let mut ok = true;
    for k in [1, 2, 0] {
        let packed =
            if mem::write_bytes(site.record, 0, &strip_record(&rec, cut[k])) { site.pack(g) } else { Ok(None) };
        if let Ok(Some(p)) = packed {
            made[k] = p;
        } else {
            ok = false;
            break;
        }
    }
    let _ = mem::write_bytes(site.record, 0, &rec);
    if !ok {
        // (the game's own pack is still what the drawer keeps: x8 and x9 as the site found them, `out` repacked)
        forget(site.drawer);
        let _ = site.pack(g);
        return true;
    }
    {
        let mut t = table();
        let Some(i) = slot(&t.slots, site.drawer) else {
            drop(t);
            let _ = site.pack(g);
            return true;
        };
        t.sequence = t.sequence.wrapping_add(1);
        let sequence = t.sequence;
        t.slots[i] = Prepared { drawer: site.drawer, own: made[0], out: [made[1], made[2]], drawing: false, sequence };
    }
    PictureSite::set_packed_regs(g, made[0]);
    if !TOLD.swap(true, Ordering::Relaxed) {
        crate::log::say(format!(
            "wide ui: the area title card's frame drawn in three strips, {extension:.0} units out"
        ));
    }
    true
}

/// At `ui.pictureDraw`, the start of a picture's draw (the drawer x0, what it draws with x1): a prepared quarter's
/// second and third strips before the drawer draws its first. Whether the drawer was one of them.
pub(crate) fn draw(g: &mut GuestCtx<'_>) -> bool {
    let (drawer, with) = crate::wide::draw_site(g);
    let pieces = {
        let mut t = table();
        let Some(i) = t.slots.iter().position(|x| x.drawer != 0 && x.drawer == drawer) else { return false };
        if t.slots[i].drawing {
            return true;
        }
        // (the drawer can have been packed again by the game alone, or let go and made again at the same address)
        if drawer_packed(drawer) != Some(t.slots[i].own) {
            t.slots[i].drawer = 0;
            return false;
        }
        if !has_draw_picture() {
            return true;
        }
        t.slots[i].drawing = true;
        t.slots[i].out
    };
    for packed in pieces {
        let _ = draw_piece(g, drawer, with, packed);
    }
    let mut t = table();
    if let Some(x) = t.slots.iter_mut().find(|x| x.drawer == drawer) {
        x.drawing = false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn the_line_alone_grows_and_the_ornaments_keep_their_size() {
        let s = strips(600.0, false).expect("strips");
        assert!(close(s[0].width, 384.0) && close(s[2].width, 168.0), "the ornaments");
        assert!(close(s[1].width, 1368.0 + 600.0), "the line, longer by the extension");
        // (the strips meet: each starts where the one before ends)
        for k in 0..2 {
            assert!(close(s[k].centre + s[k].width / 2.0, s[k + 1].centre - s[k + 1].width / 2.0));
            assert!(close(s[k].source1, s[k + 1].source0));
        }
        // (the outside edge reaches out by the extension; the inside edge stays at the frame's centre)
        assert!(close(s[0].centre - s[0].width / 2.0, -960.0 - 600.0));
        assert!(close(s[2].centre + s[2].width / 2.0, 960.0));
        assert_eq!((s[0].source0, s[2].source1), (0.0, 1.0));
    }

    #[test]
    fn a_right_quarter_is_the_mirror() {
        let l = strips(250.0, false).expect("left");
        let r = strips(250.0, true).expect("right");
        for k in 0..3 {
            assert!(close(r[2 - k].width, l[k].width));
            assert!(close(r[2 - k].centre, -l[k].centre));
            assert!(close(r[2 - k].source0, 1.0 - l[k].source1));
        }
    }

    #[test]
    fn short_and_long_widths() {
        assert_eq!(strips(0.0, false), None, "16:9 or Middle: the game's frame");
        assert_eq!(strips(f32::NAN, false), None);
        assert_eq!(strips(-1368.0, false), None, "the line would vanish");
        let narrow = strips(-200.0, false).expect("a narrower screen");
        assert!(close(narrow[1].width, 1168.0));
        let wide = strips(1920.0 * 2.0, true).expect("48:9");
        assert!(close(wide[1].width, 1368.0 + 3840.0));
    }

    fn record() -> [u8; RECORD] {
        let mut r = [0u8; RECORD];
        put(&mut r, ALPHA, 0.5);
        put(&mut r, SIZE, WIDTH);
        put(&mut r, SIZE + 4, HEIGHT);
        r[FLAGS] = 3;
        for row in 0..3 {
            put(&mut r, MATRIX + 16 * row, if row == 0 { 2.0 } else { 0.0 });
            put(&mut r, MATRIX + 16 * row + 12, 10.0);
        }
        for base in UV {
            for row in 0..2 {
                put(&mut r, base + row * 16, 0.0);
                put(&mut r, base + row * 16 + 4, 0.25);
                put(&mut r, base + row * 16 + 8, 1.0);
                put(&mut r, base + row * 16 + 12, 0.25);
            }
        }
        for (m, size) in GENERATED.into_iter().zip(GENERATED_SIZE) {
            put(&mut r, size, 960.0);
            put(&mut r, m, 1.0);
            put(&mut r, m + 8, 1.0);
        }
        r
    }

    #[test]
    fn a_strips_record_is_scaled_moved_and_cut() {
        let r = record();
        let s = Strip { width: 960.0, centre: 100.0, source0: 0.25, source1: 0.75 };
        let out = strip_record(&r, s);
        assert!(close(get(&out, MATRIX), 2.0 * 0.5), "the across column scaled to the strip's width");
        assert!(close(get(&out, MATRIX + 12), 10.0 + 2.0 * 100.0), "its origin moved by its centre");
        assert!(close(get(&out, MATRIX + 16 + 12), 10.0), "a row with nothing across stays");
        for base in UV {
            assert!(close(get(&out, base), 0.25) && close(get(&out, base + 8), 0.75), "u cut");
            assert!(close(get(&out, base + 4), 0.25) && close(get(&out, base + 12), 0.25), "v the same across: kept");
        }
        // (the generated sets: their across column times the span, their translation shifted to the strip's start)
        let ratio = WIDTH / 960.0;
        let shift = 0.25 * ratio + 0.5 * 0.5 * (1.0 - ratio);
        for m in GENERATED {
            assert!(close(get(&out, m), 0.5));
            assert!(close(get(&out, m + 16), shift));
        }
        assert_eq!(out[SIZE..SIZE + 8], r[SIZE..SIZE + 8], "size and clipping untouched");
    }

    #[test]
    fn the_strips_generated_coordinates_join_without_a_restart() {
        // (the generated coordinate at the strips' join, from each side, is the same: the reveal runs on. A quad's
        // position p (0 to 1 across) gives .5 + (p - .5) * size / texture size, then the set's transform)
        let r = record();
        let s = strips(500.0, false).expect("strips");
        let ratio = WIDTH / 960.0;
        let at = |rec: &[u8; RECORD], p: f32| {
            get(rec, GENERATED[0]) * (0.5 + (p - 0.5) * ratio) + get(rec, GENERATED[0] + 16)
        };
        for k in 0..2 {
            let a = strip_record(&r, s[k]);
            let b = strip_record(&r, s[k + 1]);
            assert!(close(at(&a, 1.0), at(&b, 0.0)), "join {k}");
        }
    }

    #[test]
    fn only_a_known_drawn_record_is_cut() {
        let r = record();
        assert!(record_known(&r));
        let mut faded = r;
        put(&mut faded, ALPHA, 0.0);
        assert!(!record_known(&faded), "not drawn yet");
        let mut wider = r;
        put(&mut wider, SIZE, 3840.0);
        assert!(!record_known(&wider), "already stretched");
        let mut two = r;
        two[FLAGS] = 2;
        assert!(!record_known(&two));
        let mut no_size = r;
        put(&mut no_size, GENERATED_SIZE[1], 0.0);
        assert!(!record_known(&no_size));
    }

    #[test]
    fn a_slot_is_the_drawers_own_else_a_free_one_else_the_oldest() {
        let mut s = [Prepared::default(); SLOTS];
        assert_eq!(slot(&s, 0x10), Some(0));
        s[4].drawer = 0x10;
        assert_eq!(slot(&s, 0x10), Some(4));
        for (i, x) in s.iter_mut().enumerate() {
            *x = Prepared { drawer: 0x100 + i as u64, sequence: 100 - i as u64, ..Prepared::default() };
        }
        assert_eq!(slot(&s, 0x10), Some(SLOTS - 1), "the oldest");
        s[SLOTS - 1].drawing = true;
        assert_eq!(slot(&s, 0x10), Some(SLOTS - 2), "not one being drawn");
    }
}
