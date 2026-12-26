//! The mouse in the game's own menus: the title and its lists, the pause menu, the panel of Key Items, Threads of Time
//! and the Map, the options, the save files' dialogs.
//!
//! The mouse frees itself over them (the host's window), points at their buttons (the focus as the pad moves it),
//! clicks them (A), backs out (the right button: B) and scrolls their lists. Two of the game's functions call here
//! first, at the hook sites menu.focus and menu.update:
//!
//! - f_802ed660 (in the pause menu's vtable at 0x84c0bc18), the pause menu's handler of a pane getting the focus: it
//!   matches the pane's name against the pages (PaItemMenu_00, PaEquipmentMenu_00, PaCollectMenu_00,
//!   PaSystemMenu_00) and hands the pane to the page. The pause menu's page, for its tabs ([`focus`]).
//! - f_802f1380, every menu screen's update (each frame, before its UI controller at +56 runs the buttons' requests):
//!   the screens are tracked, and the mouse is for the one in front ([`tick`]).
//!
//! The focus setter is f_8088ffc0(screen, button, flag), as the game's screens call it (f_80795090): it finds the
//! button's entry in the screen's list and hands it to the focus manager when the manager takes the player's input.
//!
//! The layout's units: 3840 x 2160, the origin at the screen's centre, y up; the window shows it fit (the larger of the
//! two scales) and centred.
//!
//! On Windows only (the host's mouse menus): elsewhere the focus hook clears the input's toggles and the update only
//! tells Sprint a menu is up. `HOS_MENU_TRACE=1`: the focus changes, the screens and what the mouse does logged.
//!
//! The screens' updates run on several of the game's threads: the mouse's state is one, taken by one update at a time
//! (an update that finds it taken passes, it never waits), and held across its calls into the game. The focus hook
//! never waits for it either: a focus change it cannot hand over at once is kept (the latest only) for the mouse to
//! take, right after its own call into the game returns or at its next update.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};

use game_sites::{SiteCx, SiteFn};

use crate::call::{Caller, menus as call};
use crate::fixes::high_fps::{hex, switch_on};
use crate::layout::menus as layout;
use crate::mem;

/// The host's mouse buttons (`HOS_MOUSE_*`, gpu/vk/vk_api.h), as [`host_sys::mouse::Pointer::pressed`] gives them.
const MOUSE_LEFT: u32 = 1;
/// The right button.
const MOUSE_RIGHT: u32 = 2;
/// The middle button.
const MOUSE_MIDDLE: u32 = 4;

/// Whether the mouse menus are this platform's (the host's window takes the mouse for them on Windows only).
const MOUSE_MENUS: bool = cfg!(windows);

/// A menu choice of the mouse's, as an input recording keeps it and gives it again in a replay
/// (host/input_movie.c's `MovieMenu`): the input movie is the host's, so the type is host-sys's.
pub use host_sys::movie::MenuChoice;

// ---- Sprint's signal ----

/// A screen of the game's menus updated since Sprint last looked.
static SPRINT_MENU_SEEN: AtomicBool = AtomicBool::new(false);

/// Whether a game menu's screen updated since the last call (`hos_game_menu_sprint_active`): Sprint consumes it at
/// Hero's update, so the first update after the screens stop releases the sprint even when Hero stands still. The
/// panel's frame runs on all three panel pages and in pause.
#[must_use]
pub fn sprint_active() -> bool {
    SPRINT_MENU_SEEN.swap(false, Ordering::Relaxed)
}

fn sprint_menu_tick(screen: u64) {
    if screen == 0 {
        return;
    }
    if mem::read::<u64>(screen, 0).is_some_and(|vt| layout::SPRINT_MENU_VTABLES.contains(&vt)) {
        SPRINT_MENU_SEEN.store(true, Ordering::Relaxed);
    }
}

// ---- reading the game's objects ----

fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_on("HOS_MENU_TRACE"))
}

fn peek64(a: u64) -> u64 {
    mem::read::<u64>(a, 0).unwrap_or(0)
}

/// `N` floats at `a`, all or none.
fn peek_f32s<const N: usize>(a: u64) -> Option<[f32; N]> {
    let mut out = [0f32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = mem::read::<f32>(a, 4 * i as u64)?;
    }
    Some(out)
}

/// A printable C string at `a`, at most `cap - 1` bytes (else `-`): cut at its first unprintable byte past the second.
fn text_at(a: u64, cap: usize) -> String {
    let mut buf = vec![0u8; cap - 1];
    if !mem::read_bytes(a, 0, &mut buf) {
        return "-".to_owned();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let s = &buf[..end];
    if let Some(i) = s.iter().position(|&b| !(32..=126).contains(&b)) {
        return if i > 2 { String::from_utf8_lossy(&s[..i]).into_owned() } else { "-".to_owned() };
    }
    if s.is_empty() { "-".to_owned() } else { String::from_utf8_lossy(s).into_owned() }
}

/// The screen's list of entries: `f(button)` for each, at most `max`; how many there were.
fn each_entry(screen: u64, max: usize, mut f: impl FnMut(u64)) -> usize {
    let head = screen.wrapping_add(layout::SCREEN_LIST_HEAD);
    let off = layout::SCREEN_LIST_OFFSET.read(screen).unwrap_or(0);
    let mut node = layout::SCREEN_LIST_FIRST.read(screen).unwrap_or(0);
    let mut i = 0;
    while node != 0 && node != head && i < max {
        let entry = node.wrapping_sub(i64::from(off) as u64);
        f(layout::ENTRY_BUTTON.read(entry).unwrap_or(0));
        node = layout::NODE_NEXT.read(node).unwrap_or(0);
        i += 1;
    }
    i
}

/// A rectangle in the layout's units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    const ZERO: Self = Self { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 };

    fn cy(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
}

/// A button's rectangle in the layout's units (`None` when it has none or is hidden). Its first box is its hit box:
/// its global matrix (all 0 while its page is not shown) and its rectangle. The second is centred on the slot's
/// picture. A few slots' hit boxes cover only a side of the picture (Pa_ItemIcon_05: 100 wide on the right of a slot
/// 260 wide): such a box is mirrored about the picture's centre and both taken.
fn button_rect(button: u64) -> Option<Rect> {
    let bx = layout::BUTTON_BOX.read(button).unwrap_or(0);
    let m = peek_f32s::<12>(bx.wrapping_add(layout::BOX_MATRIX))?;
    let b = peek_f32s::<4>(bx.wrapping_add(layout::BOX_RECT))?;
    let (sx, sy, tx, ty) = (m[0], m[4], m[9], m[10]);
    if !(sx > 1e-3 && sy > 1e-3 && b[2] > 0.0 && b[3] > 0.0) {
        return None;
    }
    let mut r =
        Rect { x0: tx + sx * b[0], x1: tx + sx * (b[0] + b[2]), y0: ty + sy * b[1], y1: ty + sy * (b[1] + b[3]) };
    let s2 = mem::read::<f32>(bx, layout::BOX2_SCALE);
    if let (Some(s2), Some(c)) = (s2, peek_f32s::<2>(bx.wrapping_add(layout::BOX2_CENTRE)))
        && s2 > 1e-3
    {
        let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        // (the picture's centre near the box)
        if c[0] - cx < w && cx - c[0] < w && c[1] - cy < h && cy - c[1] < h {
            let (x0, x1, y0, y1) = (2.0 * c[0] - r.x1, 2.0 * c[0] - r.x0, 2.0 * c[1] - r.y1, 2.0 * c[1] - r.y0);
            r.x0 = r.x0.min(x0);
            r.x1 = r.x1.max(x1);
            r.y0 = r.y0.min(y0);
            r.y1 = r.y1.max(y1);
        }
    }
    Some(r)
}

/// The mouse's place and the buttons shown, with the one under it.
#[derive(Debug, Clone)]
struct Hit {
    x: f32,
    y: f32,
    hit: u64,
    area: f32,
    n: usize,
    button: [u64; 128],
    rect: [Rect; 128],
}

impl Hit {
    const EMPTY: Self = Self { x: 0.0, y: 0.0, hit: 0, area: 0.0, n: 0, button: [0; 128], rect: [Rect::ZERO; 128] };
}

/// The boxes as the mouse takes them, from the game's: a box under 100 x 100 (the title's: 60 x 60, a cursor's mark
/// at the middle of a line of text) made 1100 wide; then boxes one above the other (centres less than 60 apart across)
/// grown to meet halfway across a gap under 240, and the column's ends by as much as the gap they have (no dead lines
/// between the rows of a list, and its first and last rows as tall as the others).
fn list_boxes(h: &mut Hit) {
    for r in &mut h.rect[..h.n] {
        if r.x1 - r.x0 < 100.0 && r.y1 - r.y0 < 100.0 {
            let cx = (r.x0 + r.x1) / 2.0;
            r.x0 = cx - 550.0;
            r.x1 = cx + 550.0;
        }
    }
    let mut out = [Rect::ZERO; 128];
    let rects = &h.rect[..h.n];
    for (i, (&r, slot)) in rects.iter().zip(out.iter_mut()).enumerate() {
        let cx = (r.x0 + r.x1) / 2.0;
        // (the gaps to the nearest box above and below in the column)
        let (mut above, mut below) = (-1.0f32, -1.0f32);
        for (j, o) in rects.iter().enumerate() {
            let ox = (o.x0 + o.x1) / 2.0;
            if j == i || ox - cx > 60.0 || cx - ox > 60.0 {
                continue;
            }
            let (up, down) = (o.y0 - r.y1, r.y0 - o.y1);
            if (0.0..240.0).contains(&up) && (above < 0.0 || up < above) {
                above = up;
            }
            if (0.0..240.0).contains(&down) && (below < 0.0 || down < below) {
                below = down;
            }
        }
        *slot = r;
        if above >= 0.0 {
            slot.y1 += above / 2.0;
        }
        if below >= 0.0 {
            slot.y0 -= below / 2.0;
        }
        // (an end of the column)
        if above >= 0.0 && below < 0.0 {
            slot.y0 -= above / 2.0;
        }
        if below >= 0.0 && above < 0.0 {
            slot.y1 += below / 2.0;
        }
    }
    h.rect[..h.n].copy_from_slice(&out[..h.n]);
}

/// Whether the mouse is on the "Back" prompt at the bottom right (no button's).
fn on_back_prompt(x: f32, y: f32) -> bool {
    y > -1080.0 && y < -960.0 && (1600.0..1900.0).contains(&x)
}

/// The buttons shown and the smallest under the mouse (a slot inside a panel).
fn hit_test(screen: u64, h: &mut Hit) {
    h.n = 0;
    h.hit = 0;
    each_entry(screen, 400, |button| {
        if h.n < 128
            && let Some(r) = button_rect(button)
        {
            h.rect[h.n] = r;
            h.button[h.n] = button;
            h.n += 1;
        }
    });
    list_boxes(h);
    if on_back_prompt(h.x, h.y) {
        return;
    }
    for i in 0..h.n {
        let r = h.rect[i];
        if h.x < r.x0 || h.x > r.x1 || h.y < r.y0 || h.y > r.y1 {
            continue;
        }
        let area = (r.x1 - r.x0) * (r.y1 - r.y0);
        if h.hit == 0 || area < h.area {
            h.hit = h.button[i];
            h.area = area;
        }
    }
}

/// The pause menu's tab bar's L sign.
const TAB_L: i32 = 4;
/// ... its R sign.
const TAB_R: i32 = 5;

/// The tab bar across the top (no buttons of the screen's list: the pages' names and the L and R signs), measured from
/// the menu as shown: the names centred at about -696, -228, 240, 708, L at -1002 and R at 1014; the boxes meet
/// halfway between. -1: none.
fn tab_at(x: f32, y: f32) -> i32 {
    if !(900.0..=1080.0).contains(&y) {
        return -1;
    }
    if (-1100.0..-926.0).contains(&x) {
        return TAB_L;
    }
    if (-926.0..942.0).contains(&x) {
        return if x < -462.0 {
            0
        } else if x < 6.0 {
            1
        } else if x < 474.0 {
            2
        } else {
            3
        };
    }
    if (942.0..=1100.0).contains(&x) {
        return TAB_R;
    }
    -1
}

/// Whether a button is focused and shown (a screen with one takes the mouse).
fn focused_shown(button: u64) -> bool {
    layout::BUTTON_STATE.read(button).is_some_and(|s| s != 0) && button_rect(button).is_some()
}

// ---- the screens ----

/// The screen f_802ed660 ran for: the pause menu.
static PAUSE_SCREEN: AtomicU64 = AtomicU64::new(0);
/// The pause menu's updates since its focus came (for the trace only).
static TICKS: AtomicU32 = AtomicU32::new(0);
/// The panel's frame runs, and neither other page nor the pause menu: the Map page is shown.
static MAP_PAGE: AtomicBool = AtomicBool::new(false);
/// The game's HUD screen, kept as the screens are seen.
static HUD_SCREEN: AtomicU64 = AtomicU64::new(0);

fn pause_screen() -> u64 {
    PAUSE_SCREEN.load(Ordering::Relaxed)
}

/// The panel's page a screen's vtable is (0 Key Items, 1 Threads of Time, 2 the Map), -1 none.
fn panel_page_vt(vt: u64) -> i32 {
    match vt {
        layout::KEY_ITEMS_VTABLE => 0,
        layout::THREADS_VTABLE => 1,
        layout::PANEL_FRAME_VTABLE if MAP_PAGE.load(Ordering::Relaxed) => 2,
        _ => -1,
    }
}

fn panel_page(screen: u64) -> i32 {
    panel_page_vt(peek64(screen))
}

/// The map page's floors from the HUD screen: (the floor chosen, the top, the bottom), when it holds a sane count.
fn map_floors() -> Option<(i32, i32, i32)> {
    let hud = HUD_SCREEN.load(Ordering::Relaxed);
    if hud == 0 {
        return None;
    }
    let f = [0u64, 4, 8].map(|o| mem::read::<i32>(hud, layout::HUD_FLOORS + o));
    let [Some(cur), Some(count), Some(bottom)] = f else { return None };
    if !(1..=12).contains(&count) {
        return None;
    }
    let top = bottom + count - 1;
    (cur >= bottom && cur <= top).then_some((cur, top, bottom))
}

/// Key Items' items, in their grid's order.
const ITEM_KEYS: [&str; 9] = [
    "Item_Medal_Shadow",
    "Item_Medal_Light",
    "Item_Medal_Forest",
    "Item_Stone_Forest",
    "Item_Stone_Fire",
    "Item_Stone_Water",
    "Item_Medal_Spirit",
    "Item_Medal_Water",
    "Item_Medal_Fire",
];

/// One of Key Items' items: its key, its place in the grid, its centre (adult's ring) and, for a stone, its centre in
/// the child's wider row (0: the same).
struct KeyItem {
    key: &'static str,
    row: i32,
    x: f32,
    y: f32,
    cx: f32,
}

/// Key Items' items as the pages are shown (the item's centre in the layout's units, from 1280 x 720 screenshots).
const KEY_ITEMS: [KeyItem; 9] = [
    KeyItem { key: "Item_Medal_Shadow", row: 0, x: -750.0, y: 294.0, cx: 0.0 },
    KeyItem { key: "Item_Medal_Light", row: 0, x: 0.0, y: 660.0, cx: 0.0 },
    KeyItem { key: "Item_Medal_Forest", row: 0, x: 744.0, y: 294.0, cx: 0.0 },
    KeyItem { key: "Item_Stone_Forest", row: 1, x: -429.0, y: -24.0, cx: -640.0 },
    KeyItem { key: "Item_Stone_Fire", row: 1, x: 0.0, y: -15.0, cx: 0.0 },
    KeyItem { key: "Item_Stone_Water", row: 1, x: 429.0, y: -6.0, cx: 650.0 },
    KeyItem { key: "Item_Medal_Spirit", row: 2, x: -756.0, y: -354.0, cx: 0.0 },
    KeyItem { key: "Item_Medal_Water", row: 2, x: 0.0, y: -714.0, cx: 0.0 },
    KeyItem { key: "Item_Medal_Fire", row: 2, x: 759.0, y: -354.0, cx: 0.0 },
];

/// Which of [`ITEM_KEYS`] a key the game read names (the game's strings hold a length: the text need not end in a NUL,
/// so the key's end is where a name's character cannot go).
fn item_of_key(key: &[u8]) -> Option<usize> {
    ITEM_KEYS.iter().position(|k| {
        let n = k.len();
        let after = key.get(n).copied().unwrap_or(0);
        key.len() >= n && &key[..n] == k.as_bytes() && !after.is_ascii_alphanumeric() && after != b'_'
    })
}

/// Key Items' items where the page shows them, as the page finds them to place its cursor (f_833fdaa0): the item
/// database, its lists 4 and 3; each entry's key and its pane's name; the pane in the screen's layout and its
/// position. Bit i of the first: item i found, at the positions given.
fn item_panes(c: &mut impl Caller, screen: u64) -> (u32, [f32; 9], [f32; 9]) {
    let (mut found, mut px, mut py) = (0u32, [0f32; 9], [0f32; 9]);
    let db = peek64(peek64(layout::ITEM_DB_SLOT));
    let lay = layout::SCREEN_LAYOUT.read(screen).unwrap_or(0);
    if db == 0 || lay == 0 {
        return (found, px, py);
    }
    for which in layout::ITEM_LISTS {
        let list = call::item_list(c, db, which).unwrap_or(0);
        let count = layout::ITEM_LIST_COUNT.read(list).unwrap_or(0);
        let entries = layout::ITEM_LIST_ENTRIES.read(list).unwrap_or(0);
        for i in 0..count.clamp(0, 32) {
            let e = peek64(entries.wrapping_add(8 * i as u64));
            if e == 0 {
                continue;
            }
            let k = call::item_key(c, e).unwrap_or(0);
            let mut key = [0u8; 40];
            if k == 0 || !mem::read_bytes(peek64(k), 0, &mut key[..39]) {
                continue;
            }
            let named = call::item_pane_name(c, e).unwrap_or(0);
            let pane = if named != 0 { call::layout_pane(c, lay, peek64(named)).unwrap_or(0) } else { 0 };
            if pane == 0 {
                continue;
            }
            let (x, y) = call::pane_pos(c, pane).unwrap_or((0.0, 0.0));
            if x.is_nan() || y.is_nan() {
                continue;
            }
            let end = key.iter().position(|&b| b == 0).unwrap_or(39);
            if let Some(j) = item_of_key(&key[..end]) {
                found |= 1 << j;
                px[j] = x;
                py[j] = y;
            }
        }
    }
    (found, px, py)
}

/// Key Items' setter (`set_item_key`): the item's key into the page's key buffer and the page's refresh (the cursor's
/// key and the item's name and description; the page's update places the cursor from the key next frame), as the page
/// does when it opens. Only while the page browses.
fn set_item_key(c: &mut impl Caller, screen: u64, key: &str) -> bool {
    let buf = peek64(screen.wrapping_add(layout::KEYS_BUFFER));
    let room = layout::KEYS_ROOM.read(screen).unwrap_or(0);
    let mode = layout::KEYS_MODE.read(screen).unwrap_or(1);
    let n = key.len();
    // (the buffer's whole range checked: a buf near 2^64 would wrap)
    let fits = buf != 0 && mem::at(buf, 0, n as u64 + 1).is_some();
    if !layout::ITEM_REFRESH.exists() || !fits || i64::from(room) <= n as i64 || mode != 0 {
        return false;
    }
    let mut bytes = key.as_bytes().to_vec();
    bytes.push(0);
    if !mem::write_bytes(buf, 0, &bytes) {
        return false;
    }
    let _ = call::item_refresh(c, screen);
    // (HOS_INPUT_RECORD: the mouse's item choice)
    host_sys::movie::menu(screen, &MenuChoice::ItemKey(key.to_owned()));
    true
}

/// The game's focus setter on a button (on the game's thread, at a screen's update): -1 when there is no setter, else
/// its bit 0. An input recording keeps the focus change, to give it again in a replay.
fn focus_button(c: &mut impl Caller, screen: u64, button: u64) -> i32 {
    let r = match call::set_focus(c, screen, button) {
        Ok(took) => i32::from(took),
        Err(_) => -1,
    };
    host_sys::movie::menu(screen, &MenuChoice::Focus(button));
    r
}

// ---- the mouse ----

/// How far apart the panel's page turns are: a press while a page slides in is lost.
const PANEL_TURN_NS: i64 = 300_000_000;

/// The press of a panel page turn (`dir` above 0: the page before).
fn panel_tap(dir: i32) -> &'static str {
    if dir > 0 { "0.00:L/75" } else { "0.00:R/75" }
}

/// The panel's waiting page turn is to be dropped: the panel closes or is not in front.
static PANEL_CANCEL: AtomicBool = AtomicBool::new(false);

/// Each controller read's buttons (`game_menu_input`): Back, Plus or Minus pressed now can close the panel before its
/// screen drops out of the ownership window, so a turn that waits is dropped at once. The input thread.
pub fn buttons(held: u64) {
    /// The close presses of the read before.
    static WAS: AtomicU64 = AtomicU64::new(0);
    let close = held & (1 << 1 | 1 << 10 | 1 << 11);
    if close & !WAS.swap(close, Ordering::Relaxed) != 0 {
        PANEL_CANCEL.store(true, Ordering::Relaxed);
    }
}

/// Key Items' page as the mouse sees it.
#[derive(Debug, Clone, Copy)]
struct Keys {
    /// The ring is shown (worked out again when the page has been away).
    adult: bool,
    /// The page's last update seen.
    keys_ns: i64,
    /// A click on an item: when, and which (-1: none), for Details once it is the one chosen.
    click_ns: i64,
    click_item: i32,
}

/// The mouse's state: one, taken by one screen's update at a time.
#[derive(Debug)]
struct Mouse {
    /// A clicked tab: the page to step to, and how many pages the menu has, and the page stepped from.
    tab_goal: i32,
    tab_pages: i32,
    tab_from: i32,
    goal_ns: i64,
    /// The last pane f_802ed660 was handed.
    focused_button: u64,
    /// The button the mouse asked the focus for, until it has it.
    asked: u64,
    /// The pause menu's shown page: 0 Collection, 1 Equipment, 2 Items, 3 System (L and R step through them).
    page_now: i32,
    /// A left press on a panel page, its click at the release.
    ldown: bool,
    ldrag: bool,
    lx0: i32,
    ly0: i32,
    llx: i32,
    lly: i32,
    hit: Hit,
    last_x: i32,
    last_y: i32,
    drag_logged: i64,
    refocus_ns: i64,
    /// The row the wheel gave the focus, out of view.
    scroll_row: u64,
    scroll_lo: f32,
    scroll_hi: f32,
    last_cur: i32,
    arrive_ns: i64,
    keys: Keys,
    /// When the last press the item choice queued has been let go.
    dpad_free_ns: i64,
    /// The panel's wheel turn waiting (its direction, 0 none): the current turn and one waiting are the most that can
    /// be outstanding, and the next press waits for the page to settle.
    panel_pending: i32,
    /// When the panel's next turn may be pressed.
    panel_next_ns: i64,
}

impl Mouse {
    const fn new() -> Self {
        Self {
            tab_goal: -1,
            tab_pages: 0,
            tab_from: -9,
            goal_ns: 0,
            focused_button: 0,
            asked: 0,
            page_now: -1,
            ldown: false,
            ldrag: false,
            lx0: 0,
            ly0: 0,
            llx: 0,
            lly: 0,
            hit: Hit::EMPTY,
            last_x: -1,
            last_y: -1,
            drag_logged: 0,
            refocus_ns: 0,
            scroll_row: 0,
            scroll_lo: 0.0,
            scroll_hi: 0.0,
            last_cur: -9,
            arrive_ns: 0,
            keys: Keys { adult: false, keys_ns: 0, click_ns: 0, click_item: -1 },
            dpad_free_ns: 0,
            panel_pending: 0,
            panel_next_ns: 0,
        }
    }

    /// No turn of the panel's pages waits.
    fn panel_clear(&mut self) {
        self.panel_pending = 0;
        self.panel_next_ns = 0;
    }

    /// The panel's page turns: the waiting one pressed once the page before has settled, all dropped when the panel is
    /// not the screen in front or a press that closes it came ([`buttons`]).
    fn panel_turns(&mut self, screen: u64) {
        let panel = panel_page(screen) >= 0;
        if PANEL_CANCEL.swap(false, Ordering::Relaxed) || !panel {
            self.panel_clear();
        }
        if panel && self.panel_pending != 0 && host_sys::time::now_ns() >= self.panel_next_ns {
            host_sys::input::tap(panel_tap(self.panel_pending));
            self.panel_pending = 0;
            self.panel_next_ns = host_sys::time::now_ns() + PANEL_TURN_NS;
        }
    }

    /// The wheel over the panel, turning its pages: L or R (75 ms, as its tab clicks), 0.3 s apart (a press while a page
    /// slides in is lost), at most its other two pages.
    fn panel_wheel(&mut self, page: i32, wheel: i32, now: i64) {
        let dir = wheel.signum();
        if now >= self.panel_next_ns && self.panel_pending == 0 {
            host_sys::input::tap(panel_tap(dir));
            self.panel_next_ns = now + PANEL_TURN_NS;
            if wheel.unsigned_abs() > 1 {
                self.panel_pending = dir;
            }
        } else if self.panel_pending == 0 {
            self.panel_pending = dir;
        }
        if trace() {
            let way = if wheel > 0 { "L" } else { "R" };
            host_sys::log::info(&format!("menu: panel page {page} wheel {wheel}: the pages ({way})"));
        }
    }

    /// The focus came to a pane of the pause menu (`focus_locked`).
    fn focused(&mut self, screen: u64, pane: u64, lr: u64) {
        if screen != pause_screen() {
            PAUSE_SCREEN.store(screen, Ordering::Relaxed);
            TICKS.store(0, Ordering::Relaxed);
        }
        let flags = layout::PANE_FLAGS.read(pane).unwrap_or(0);
        let at = if flags & layout::PANE_FLAG_INDIRECT != 0 {
            peek64(pane.wrapping_add(layout::PANE_OWNER)).wrapping_add(layout::PANE_OWNER_INDIRECT)
        } else {
            pane.wrapping_add(layout::PANE_OWNER)
        };
        let obj = peek64(at);
        self.focused_button = pane;
        self.asked = 0;
        let name_at = layout::PAGE_NAME_WALK.iter().fold(obj, |p, &o| peek64(p.wrapping_add(o)));
        let page = text_at(name_at, 96);
        if let Some(i) = layout::PAGES.iter().position(|p| *p == page) {
            self.page_now = i as i32;
        }
        if trace() {
            host_sys::log::info(&format!(
                "menu: focus (caller {}, tick {}) screen {} pane {} {} page {} {page}; owner screen {}",
                hex(lr),
                TICKS.load(Ordering::Relaxed),
                hex(screen),
                hex(pane),
                text_at(layout::PANE_NAME.read(pane).unwrap_or(0), 64),
                hex(obj),
                hex(layout::OWNER_SCREEN.read(peek64(pane.wrapping_add(layout::PANE_OWNER))).unwrap_or(0))
            ));
        }
    }

    /// The focus change kept for the mouse, if any.
    fn take_pending(&mut self) {
        let kept = lock(&PENDING).take();
        if let Some((screen, pane, lr)) = kept {
            self.focused(screen, pane, lr);
        }
    }

    /// The game's focus setter, then the focus change its handler made, if it could not hand it over.
    fn set_focus(&mut self, c: &mut impl Caller, screen: u64, button: u64) -> i32 {
        let r = focus_button(c, screen, button);
        self.take_pending();
        r
    }

    /// The R button's item choice (a carousel of the items in a row, shown while R is held in play, turned by the
    /// D-pad's left and right, not wrapping; none of its buttons is focused as it opens, so it is the mouse's screen
    /// whenever it runs, and each of its frames tells the host it is shown, whose mouse motion then steers nothing:
    /// host/nn_hid.c). The mouse stays the camera's; the wheel turns it: the D-pad's right (the
    /// wheel down) or left, a notch each. Each press after the last one queued has been let go (60 ms down, 60 up), at
    /// most 0.72 s ahead, so the row stops soon after the wheel.
    fn item_choice(&mut self) {
        let wheel = host_sys::mouse::wheel_take();
        if wheel == 0 {
            return;
        }
        let now = host_sys::time::now_ns();
        let k = wheel.unsigned_abs();
        self.dpad_free_ns = self.dpad_free_ns.max(now);
        let dir = if wheel < 0 { "RIGHT" } else { "LEFT" };
        let mut taps = String::new();
        let mut i = 0;
        #[allow(clippy::cast_precision_loss, reason = "under a second of nanoseconds")]
        while i < k && i < 6 && self.dpad_free_ns - now < 720_000_000 {
            let comma = if taps.is_empty() { "" } else { "," };
            taps.push_str(&format!("{comma}{:.3}:{dir}/60", (self.dpad_free_ns - now) as f64 / 1e9));
            self.dpad_free_ns += 120_000_000;
            i += 1;
        }
        if !taps.is_empty() {
            host_sys::input::tap(&taps);
        }
        if trace() {
            let way = if wheel < 0 { "right" } else { "left" };
            host_sys::log::info(&format!("menu: wheel {wheel}: the item choice turned {way}"));
        }
    }

    /// The mouse on the screen in front (`mouse_tick_locked`).
    #[allow(clippy::too_many_lines, reason = "the C's one pass over the mouse, kept in its order")]
    #[allow(clippy::cast_precision_loss, reason = "pixels and the layout's units")]
    fn tick(&mut self, c: &mut impl Caller, screen: u64) {
        self.panel_turns(screen);
        if peek64(screen) == layout::ITEM_CHOICE_VTABLE {
            self.ldown = false;
            self.ldrag = false;
            self.item_choice();
            return;
        }
        host_sys::mouse::game_menu();
        let Some(p) = host_sys::mouse::game_pointer() else {
            // (outside the window or under the Insert menu: a release there is not seen, so no click on return)
            self.ldown = false;
            self.ldrag = false;
            return;
        };
        let (mut px, mut py, w, h, mut pressed, wheel) = (p.x, p.y, p.width, p.height, p.pressed, p.wheel);
        // (the cursor hidden while the pad is in use: the wheel only, no pointing)
        let hidden = p.hidden;
        let pause = screen == pause_screen();
        let scale = (3840.0 / w as f32).max(2160.0 / h as f32);
        self.hit.x = (px - w / 2) as f32 * scale;
        self.hit.y = (h / 2 - py) as f32 * scale;
        self.hit.hit = 0;
        let mut moved = !hidden && (px != self.last_x || py != self.last_y);
        if !hidden {
            self.last_x = px;
            self.last_y = py;
        }
        // The panel's pages: the left button dragged pans the map and the tapestry (the left stick, against the drag:
        // the picture follows the mouse) and turns Key Items' stone (the right stick, with the drag); pressed and let
        // go without a drag it is a click, at its release. The middle button is Y on the map (the world map and back).
        let page = panel_page(screen);
        let (map, keys) = (page == 2, page == 0);
        // The pause menu's Items page: the chosen item's model at the right, turned left and right by the right stick:
        // a drag there turns it, off the buttons; the page's slots at the left (to x about 100), the tabs above (y
        // 900), the prompts below (-960).
        let item_model = pause && self.page_now == 2;
        if page >= 0 || item_model {
            let held = host_sys::mouse::left_held();
            let was_down = self.ldown;
            let mut grab = !item_model;
            let (hx, hy) = (self.hit.x, self.hit.y);
            if item_model
                && pressed & MOUSE_LEFT != 0
                && !self.ldown
                && hx > 300.0
                && hx < 1900.0
                && hy > -900.0
                && hy < 880.0
            {
                hit_test(screen, &mut self.hit);
                grab = self.hit.hit == 0;
            }
            if pressed & MOUSE_LEFT != 0 && !self.ldown && grab {
                self.ldown = true;
                self.ldrag = false;
                (self.lx0, self.llx, self.ly0, self.lly) = (px, px, py, py);
            }
            if self.ldown {
                // (a click is at the release)
                pressed &= !MOUSE_LEFT;
            }
            if self.ldown && held {
                if !self.ldrag && ((px - self.lx0).abs() > 6 || (py - self.ly0).abs() > 6) {
                    self.ldrag = true;
                    if trace() {
                        host_sys::log::info(&format!("menu: drag from ({}, {})", self.lx0, self.ly0));
                    }
                }
                if self.ldrag && (px != self.llx || py != self.lly) {
                    // (against the drag: the picture follows the mouse)
                    let (dx, dy) = (px - self.llx, py - self.lly);
                    if keys {
                        host_sys::input::drag(dx, -dy, true);
                    } else if item_model {
                        // (left and right only)
                        host_sys::input::drag(dx, 0, true);
                    } else {
                        host_sys::input::drag(-dx, dy, false);
                    }
                    let now = host_sys::time::now_ns();
                    if trace() && now - self.drag_logged > 250_000_000 {
                        self.drag_logged = now;
                        host_sys::log::info(&format!("menu: drag: {dx}, {dy} pixels"));
                    }
                }
                self.llx = px;
                self.lly = py;
            } else if self.ldown && was_down {
                if !self.ldrag {
                    // (a click: where it was pressed)
                    pressed |= MOUSE_LEFT;
                    px = self.lx0;
                    py = self.ly0;
                    self.hit.x = (px - w / 2) as f32 * scale;
                    self.hit.y = (h / 2 - py) as f32 * scale;
                }
                if trace() {
                    let what = if self.ldrag { "the drag's end" } else { "a click" };
                    host_sys::log::info(&format!("menu: left button up: {what}"));
                }
                self.ldown = false;
            }
            if map && pressed & MOUSE_MIDDLE != 0 {
                host_sys::input::tap("0:Y/80");
            }
            if self.ldown {
                // (no hover while dragging)
                moved = false;
            }
        }
        // The wheel: the pause menu's pages (L, R), and the panel's on Key Items (nothing else takes the wheel there) or
        // over its tab bar (y 900 up, on every page). Elsewhere it scrolls a list: the focus to the row shown last that
        // way (the lowest for down), then the pad's down (up) a notch each, which moves the list on by a row as at its
        // end; then the focus back to the row the mouse is over.
        let now = host_sys::time::now_ns();
        if wheel != 0 {
            let mut taps = String::new();
            let k = wheel.unsigned_abs();
            // (the wheel scrolls a list, or turns the pages)
            let (mut list, mut pan_off) = (!keys, keys);
            let on_tabs = !hidden && self.hit.y > 900.0 && self.hit.y < 1080.0;
            let panel_turn = page >= 0 && (keys || on_tabs);
            if panel_turn {
                self.panel_wheel(page, wheel, now);
                list = false;
                pan_off = true;
            }
            // The Map page, anywhere: a dungeon's floors (the pad's up and down, a notch each) and the world map's
            // zoom (the right stick, below): each view takes its own and lets the other be. The view shown is not
            // known.
            if map && !panel_turn {
                let dir = if wheel > 0 { "UP" } else { "DOWN" };
                for i in 0..k.min(4) {
                    let comma = if taps.is_empty() { "" } else { "," };
                    taps.push_str(&format!("{comma}{:.2}:{dir}/75", f64::from(i) * 0.25));
                }
                if trace() {
                    host_sys::log::info(&format!("menu: map wheel {wheel}: the floors ({dir}) and the zoom"));
                }
                list = false;
            }
            if (map || page == 1) && !pan_off {
                // (off the list, or no row of it focused: the world map's, the tapestry's: the zoom. Threads of Time:
                // its list focused, the wheel scrolls it wherever the mouse is; the map: the list's rows under the
                // mouse scroll it, else the zoom)
                let mut focused = false;
                each_entry(screen, 400, |b| focused = focused || focused_shown(b));
                if focused && page != 1 {
                    hit_test(screen, &mut self.hit);
                }
                if !focused || (page != 1 && self.hit.hit == 0) {
                    let ms = 120 * k.min(6) as i32;
                    host_sys::input::stick(0, 0, 0, if wheel > 0 { 32767 } else { -32767 }, ms);
                    list = false;
                    if trace() {
                        let way = if wheel > 0 { "up" } else { "down" };
                        host_sys::log::info(&format!(
                            "menu: map wheel {wheel}: the zoom (right stick {way} for {ms} ms)"
                        ));
                    }
                }
                self.hit.hit = 0;
            }
            if list && !pause {
                self.wheel_list(c, screen, wheel, now);
                list = false;
            }
            let mut i = 0;
            while list && i < k && i < 6 {
                let comma = if taps.is_empty() { "" } else { "," };
                let dir = match (pause, wheel > 0) {
                    (true, true) => "L",
                    (true, false) => "R",
                    (false, true) => "UP",
                    (false, false) => "DOWN",
                };
                taps.push_str(&format!("{comma}{:.2}:{dir}/60", f64::from(i) * 0.12));
                i += 1;
            }
            if !taps.is_empty() {
                host_sys::input::tap(&taps);
            }
        }
        // (the list has moved under the mouse: the row the wheel gave the focus is in view, as the list scrolls at its
        // own pace; at most 1.2 s on. Taken back sooner, the scroll stopped short of it)
        if self.refocus_ns != 0 && self.scroll_row != 0 {
            let cy = button_rect(self.scroll_row).map_or(0.0, |r| r.cy());
            if cy >= self.scroll_lo && cy <= self.scroll_hi {
                self.refocus_ns = now;
            }
        }
        if self.refocus_ns != 0 && now >= self.refocus_ns {
            self.refocus_ns = 0;
            self.scroll_row = 0;
            moved = true;
            self.asked = 0;
        }
        if moved || pressed & MOUSE_LEFT != 0 {
            hit_test(screen, &mut self.hit);
        } else {
            self.hit.hit = 0;
        }
        // hover: the focus to the button under the mouse, only as it moves (the pad keeps the focus it moved)
        let mut just = false;
        let hit = self.hit.hit;
        let state = if hit != 0 { layout::BUTTON_STATE.read(hit).unwrap_or(0) } else { 0 };
        if hit != 0 && hit != self.focused_button && hit != self.asked && state == 0 {
            self.asked = hit;
            just = true;
            let r = self.set_focus(c, screen, hit);
            if trace() {
                host_sys::log::info(&format!(
                    "menu: mouse ({:.0}, {:.0}): the focus to {} ({r}) on screen {}",
                    f64::from(self.hit.x),
                    f64::from(self.hit.y),
                    text_at(layout::PANE_NAME.read(hit).unwrap_or(0), 64),
                    hex(screen)
                ));
            }
        }
        // a click on the tabs: L or R pressed as many times as the pages between (one at a time, as the pages slide)
        if pause && pressed & MOUSE_LEFT != 0 && self.hit.hit == 0 {
            let tab = tab_at(self.hit.x, self.hit.y);
            if tab == TAB_L || tab == TAB_R {
                host_sys::input::tap(if tab == TAB_L { "0:L/120" } else { "0:R/120" });
            } else if tab >= 0 && self.page_now >= 0 && tab != self.page_now {
                (self.tab_goal, self.tab_pages, self.goal_ns, self.tab_from) = (tab, 4, now, -9);
            }
            if trace() && tab != -1 {
                host_sys::log::info(&format!(
                    "menu: mouse ({:.0}, {:.0}): tab {tab} from page {}",
                    f64::from(self.hit.x),
                    f64::from(self.hit.y),
                    self.page_now
                ));
            }
        }
        // A tab clicked (the pause menu's, the panel's): L or R one at a time toward it, the next once the page has
        // come and settled (0.25 s: a press while a page slides in is lost); given up after 4 s.
        let cur = if pause { self.page_now } else { page };
        if cur != self.last_cur {
            self.last_cur = cur;
            self.arrive_ns = now;
        }
        if self.tab_goal >= 0 && (cur < 0 || now - self.goal_ns > 4_000_000_000) {
            self.tab_goal = -1;
        }
        if self.tab_goal >= 0 {
            if cur == self.tab_goal {
                self.tab_goal = -1;
            } else if cur != self.tab_from && now - self.arrive_ns > 250_000_000 {
                let d = self.tab_goal - cur;
                // (the panel: 75 ms, not into the next page)
                let tap = match (self.tab_pages == 4, d < 0) {
                    (true, true) => "0:L/120",
                    (true, false) => "0:R/120",
                    (false, true) => "0:L/75",
                    (false, false) => "0:R/75",
                };
                host_sys::input::tap(tap);
                if trace() {
                    let way = if d < 0 { "L" } else { "R" };
                    host_sys::log::info(&format!("menu: tab: page {cur} toward {}: {way}", self.tab_goal));
                }
                self.tab_from = cur;
            }
        }
        if keys {
            self.key_items(c, screen, &mut pressed, moved, now);
        }
        if page >= 0 && pressed & MOUSE_LEFT != 0 && self.hit.hit == 0 {
            self.panel_click(page, map, now);
        }
        // The "Back" prompt at the bottom right (B), on every screen with one (the title's load list, the pause menu,
        // the map): a click there off the buttons.
        if pressed & MOUSE_LEFT != 0 && self.hit.hit == 0 && on_back_prompt(self.hit.x, self.hit.y) {
            host_sys::input::tap("0:B/80");
            if trace() {
                host_sys::log::info(&format!(
                    "menu: the Back prompt clicked ({:.0}, {:.0})",
                    f64::from(self.hit.x),
                    f64::from(self.hit.y)
                ));
            }
        }
        // a click: the button under it decided (A: after the focus has landed, at the next update, when it moved
        // it), the right button back (B)
        if pressed & MOUSE_LEFT != 0 && self.hit.hit != 0 {
            host_sys::input::tap(if just || self.hit.hit == self.asked { "0.05:A/80" } else { "0:A/80" });
        }
        if pressed & MOUSE_RIGHT != 0 {
            host_sys::input::tap("0:B/80");
        }
    }

    /// The wheel over a list off the pause menu. A list's rows in their order down the screen. The wheel's target is
    /// the row the pad's down would bring in from the lowest row shown (up: the highest), a notch each: the first rows
    /// off the screen that way. Given the focus, the list scrolls it in, without the pad's sound; the focus goes back
    /// to the row under the mouse once the list has moved. With no row off the screen that way (a short list, or a
    /// list's end) the focus steps from the focused row to the next, and stays.
    fn wheel_list(&mut self, c: &mut impl Caller, screen: u64, wheel: i32, now: i64) {
        hit_test(screen, &mut self.hit);
        let n_rows = self.hit.n;
        let mut order = [0usize; 128];
        for i in 0..n_rows {
            let mut j = i;
            let cy = self.hit.rect[i].cy();
            while j > 0 && self.hit.rect[order[j - 1]].cy() < cy {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = i;
        }
        let at_focus = (0..n_rows)
            .find(|&j| layout::BUTTON_STATE.read(self.hit.button[order[j]]).unwrap_or(0) != 0)
            .map_or(-1, |j| j as i32);
        let k = wheel.unsigned_abs().min(3) as i32;
        let step = if wheel < 0 { 1 } else { -1 };
        let want = k * step;
        // (the rows in view: the screen's height, or Threads of Time's list frame, y -756 to 594 (from the page as
        // shown): the game takes a row as shown once its centre is in it, and scrolls a focused row only that far)
        let threads = peek64(screen) == layout::THREADS_VTABLE;
        let (view_lo, view_hi) = if threads { (-760.0f32, 598.0f32) } else { (-1080.0, 1080.0) };
        let (mut first, mut last) = (-1i32, -1i32);
        for (j, &row) in order[..n_rows].iter().enumerate() {
            let cy = self.hit.rect[row].cy();
            if cy >= view_lo && cy <= view_hi {
                last = j as i32;
                if first < 0 {
                    first = j as i32;
                }
            }
        }
        let n = n_rows as i32;
        let to = if first >= 0 && step > 0 && last + 1 < n {
            (last + want).min(n - 1)
        } else if first >= 0 && step < 0 && first > 0 {
            (first + want).max(0)
        } else if at_focus >= 0 {
            (at_focus + want).clamp(0, n - 1)
        } else {
            -1
        };
        if to >= 0 && to != at_focus {
            let row = order[to as usize];
            let (button, cy) = (self.hit.button[row], self.hit.rect[row].cy());
            self.set_focus(c, screen, button);
            let out_of_view = cy < view_lo || cy > view_hi;
            if trace() {
                host_sys::log::info(&format!(
                    "menu: wheel {wheel}: the focus from row {at_focus} to {to} of {n} (y {:.0}){}",
                    f64::from(cy),
                    if out_of_view { ", out of view: the list moves" } else { "" }
                ));
            }
            if out_of_view {
                // (then the row under the mouse, once the list has brought it into view)
                self.refocus_ns = now + 1_200_000_000;
                self.scroll_row = button;
                self.scroll_lo = view_lo;
                self.scroll_hi = view_hi;
                self.asked = 0;
            } else {
                // (the hover leaves it be until the mouse moves on)
                self.asked = button;
            }
        }
        self.hit.hit = 0;
    }

    /// Key Items: the stones and the medallions (not the framework's buttons). The item chosen is the page's own key
    /// of it, a string at the page's key buffer (an empty slot has its key too). The page moves its choice with the
    /// left stick on a 3 x 3 grid, and a press off the grid's edge leaves the page. With the medallions (an adult's
    /// page) the items sit in a ring round the stones; without (a child's) only the stones are shown, further apart.
    /// The key is the page's whole choice: so the mouse moved onto an item sets that item's key and calls the page's
    /// own refresh, silently; a click on an item is Details (A) for it, once it is the one chosen (given up after 2 s).
    fn key_items(&mut self, c: &mut impl Caller, screen: u64, pressed: &mut u32, moved: bool, now: i64) {
        if now - self.keys.keys_ns > 1_000_000_000 {
            // The page shown anew: the layout from the items' panes, found as the page finds them to place its glow;
            // the Emerald's x tells them apart (a child's wider row: about -680, the ring's -430). The panes'
            // positions are their parent's, about 200 below the items as drawn: the hit boxes stay those measured.
            let (found, px, py) = item_panes(c, screen);
            self.keys.adult = found & (1 << 3) != 0 && px[3] > -540.0;
            if trace() {
                let shown = if self.keys.adult { "the ring" } else { "the stones' row" };
                let mut line = format!("menu: Key Items' panes ({shown}):");
                for (i, item) in KEY_ITEMS.iter().enumerate() {
                    if line.len() >= 560 {
                        break;
                    }
                    if found & (1 << i) != 0 {
                        line.push_str(&format!(" {} {:.0},{:.0}", &item.key[5..], f64::from(px[i]), f64::from(py[i])));
                    } else {
                        line.push_str(&format!(" {} -", &item.key[5..]));
                    }
                }
                host_sys::log::info(&line);
            }
        }
        self.keys.keys_ns = now;
        let mut key = [0u8; 40];
        let p = peek64(screen.wrapping_add(layout::KEYS_BUFFER));
        if p == 0 || !mem::read_bytes(p, 0, &mut key[..39]) {
            key = [0; 40];
        }
        let end = key.iter().position(|&b| b == 0).unwrap_or(39);
        let key = String::from_utf8_lossy(&key[..end]).into_owned();
        let at = KEY_ITEMS.iter().rposition(|i| i.key == key).map_or(-1, |i| i as i32);
        if at >= 0 && KEY_ITEMS[at as usize].row != 1 {
            self.keys.adult = true;
        }
        let mut want = -1i32;
        let mut best = 0f32;
        for (i, item) in KEY_ITEMS.iter().enumerate() {
            if !self.keys.adult && item.row != 1 {
                // (a child's page: the stones alone)
                continue;
            }
            let ix = if self.keys.adult || item.cx == 0.0 { item.x } else { item.cx };
            let r = if self.keys.adult { 190.0f32 } else { 240.0 };
            let (dx, dy) = (self.hit.x - ix, self.hit.y - item.y);
            let d = dx * dx + dy * dy;
            if d < r * r && (want < 0 || d < best) {
                want = i as i32;
                best = d;
            }
        }
        if *pressed & MOUSE_LEFT != 0 && want >= 0 {
            self.keys.click_item = want;
            self.keys.click_ns = now;
            // (a click on an item is this, not the tabs' or the prompts')
            *pressed &= !MOUSE_LEFT;
        }
        if self.keys.click_item >= 0 && now - self.keys.click_ns > 2_000_000_000 {
            self.keys.click_item = -1;
        }
        if self.keys.click_item >= 0 && at == self.keys.click_item {
            host_sys::input::tap("0:A/75");
            if trace() {
                host_sys::log::info(&format!("menu: Key Items: {key} clicked: A"));
            }
            self.keys.click_item = -1;
        }
        // (the mouse moved onto an item, or clicked one: the stick may move the choice away while the mouse rests)
        let to = if self.keys.click_item >= 0 {
            self.keys.click_item
        } else if moved && !self.ldown {
            want
        } else {
            -1
        };
        if to >= 0 && at >= 0 && to != at {
            let item = KEY_ITEMS[to as usize].key;
            let r = set_item_key(c, screen, item);
            if trace() {
                let not = if r { "" } else { "(not now)" };
                host_sys::log::info(&format!("menu: Key Items: {key} chosen, the mouse over {item}: set {not}"));
            }
        }
    }

    /// A click on the panel's pages off the buttons (in the layout's units, from its screens as shown): the prompts at
    /// the bottom right ("World Map" / "Current Location" with Y, "Back" with B) and the panel's tab bar (Key Items,
    /// Threads of Time, Map; L and R): the map's screen has the mouse while the Map page is shown, so a tab is that many
    /// pages from it.
    fn panel_click(&mut self, page: i32, map: bool, now: i64) {
        let (x, y) = (self.hit.x, self.hit.y);
        let mut tap = String::new();
        if y > -1080.0 && y < -960.0 {
            // (the Y prompt: World Map / Current Location, See Tapestry)
            if page >= 1 && x > 1040.0 && x < 1570.0 {
                tap.push_str("0:Y/75");
            }
        } else if map && x > 1400.0 && x < 1880.0 && y > -960.0 && y < -560.0 {
            // (an area's map, not a dungeon's: its World Map picture and prompt above Back)
            tap.push_str("0:Y/75");
        } else if map && x > -1850.0 && x < -1200.0 && y < 700.0 && y > -1000.0 {
            // A dungeon's floors (not the framework's buttons): the rows 142 apart, the list centred at y -119 (from
            // the screens as shown: Lord Jabu-Jabu's 3 floors' top row at y 23; the Water Temple's 4 sit half a row
            // higher): the floor of the row clicked, and the pad's up or down as many times as it is from the floor
            // chosen. A row past the last floor is the last.
            if let Some((cur, top, bottom)) = map_floors() {
                let top_y = -119.0 + (top - bottom) as f32 * 71.0;
                #[allow(clippy::cast_possible_truncation, reason = "a row of a dozen at most")]
                let row = (((top_y - y) / 142.0 + 0.5) as i32).max(0);
                let want = (top - row).max(bottom);
                let steps = want - cur;
                let dir = if steps > 0 { "UP" } else { "DOWN" };
                for i in 0..steps.abs() {
                    if tap.len() >= 256 - 16 {
                        break;
                    }
                    let comma = if tap.is_empty() { "" } else { "," };
                    tap.push_str(&format!("{comma}{:.2}:{dir}/60", f64::from(i) * 0.15));
                }
                if trace() {
                    host_sys::log::info(&format!(
                        "menu: map floors {bottom}..{top}, floor {cur}; row {row} clicked: floor {want}"
                    ));
                }
            }
        } else if y > 900.0 && y < 1080.0 {
            // (the tabs: Key Items, Threads of Time, Map; L and R)
            if (-1100.0..-850.0).contains(&x) {
                tap.push_str("0:L/75");
            } else if (850.0..1100.0).contains(&x) {
                tap.push_str("0:R/75");
            } else {
                // (L to the left, R to the right: stepped toward it, in the tick)
                let to = if (-850.0..-300.0).contains(&x) {
                    0
                } else if (-300.0..345.0).contains(&x) {
                    1
                } else if (345.0..850.0).contains(&x) {
                    2
                } else {
                    page
                };
                if to != page {
                    (self.tab_goal, self.tab_pages, self.goal_ns, self.tab_from) = (to, 3, now, -9);
                }
            }
        }
        if !tap.is_empty() {
            host_sys::input::tap(&tap);
        }
        if trace() {
            let what = if tap.is_empty() { "-" } else { &tap };
            host_sys::log::info(&format!(
                "menu: panel page {page} click ({:.0}, {:.0}): {what}",
                f64::from(x),
                f64::from(y)
            ));
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The mouse's state.
static MOUSE: Mutex<Mouse> = Mutex::new(Mouse::new());
/// A focus change the hook could not hand over at once (the mouse taken, by an update on another thread or by the
/// mouse's own call into the game): the latest only, for the mouse to take. Held only to copy these words.
static PENDING: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);

/// The pause menu's handler of a pane getting the focus (`hos_game_menu_focus`): the screen, the pane and the
/// caller's return address, before the handler runs.
pub fn focus(screen: u64, pane: u64, lr: u64) {
    if !MOUSE_MENUS {
        // (every menu screen's pane-focus hook runs elsewhere too, without the mouse menus)
        host_sys::input::clear_toggles();
        return;
    }
    let mine = match MOUSE.try_lock() {
        Ok(g) => Some(g),
        Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    };
    // (a newer one than any kept)
    *lock(&PENDING) = mine.is_none().then_some((screen, pane, lr));
    if let Some(mut m) = mine {
        m.focused(screen, pane, lr);
    }
}

/// The mouse for the screen in front: one update at a time (an update that finds it taken passes).
fn mouse_tick(c: &mut impl Caller, screen: u64) {
    let mut m = match MOUSE.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    m.take_pending();
    m.tick(c, screen);
}

/// One screen f_802f1380 runs for (the HUD's, the menus', the title's: each frame each).
#[derive(Debug, Clone, Copy)]
struct Seen {
    screen: u64,
    vt: u64,
    first_ns: i64,
    seen_ns: i64,
    lost_ns: i64,
    focus: bool,
    running: bool,
    n: u32,
}

impl Seen {
    const EMPTY: Self =
        Self { screen: 0, vt: 0, first_ns: 0, seen_ns: 0, lost_ns: 0, focus: false, running: false, n: 0 };
}

/// The screens seen, and which held the mouse.
#[derive(Debug)]
struct Screens {
    seen: [Seen; 24],
    front_was: u64,
    none_since: i64,
}

static SCREENS: Mutex<Screens> = Mutex::new(Screens { seen: [Seen::EMPTY; 24], front_was: 0, none_since: 0 });

impl Screens {
    /// The screen's place, or the place of the one gone longest, made anew for it.
    fn place(&mut self, screen: u64, now: i64) -> usize {
        let mut free = 0;
        for (i, s) in self.seen.iter().enumerate() {
            if s.screen == screen {
                return i;
            }
            if i == 0 || s.seen_ns < self.seen[free].seen_ns {
                free = i;
            }
        }
        let vt = peek64(screen);
        self.seen[free] = Seen { screen, first_ns: now, vt, ..Seen::EMPTY };
        if vt == layout::HUD_SCREEN_VTABLE {
            HUD_SCREEN.store(screen, Ordering::Relaxed);
        }
        if trace() {
            let ctl = layout::SCREEN_CONTROLLER.read(screen).unwrap_or(0);
            let mgr = layout::CONTROLLER_FOCUS.read(ctl).unwrap_or(0);
            let pause = if screen == pause_screen() { " (the pause menu)" } else { "" };
            host_sys::log::info(&format!(
                "menu: a screen: {} (vtable {}) entries {}, focus manager {}{pause}",
                hex(screen),
                hex(vt),
                each_entry(screen, 400, |_| {}),
                hex(mgr)
            ));
        }
        free
    }

    /// Tracks the screen's update; whether the mouse is for it, whether the menus have closed, and whether the panel is
    /// in front.
    fn update(&mut self, screen: u64, now: i64) -> (bool, bool, bool) {
        let me = self.place(screen, now);
        if !self.seen[me].running {
            self.seen[me].running = true;
            if trace() {
                host_sys::log::info(&format!("menu: screen {} (vtable {}) runs", hex(screen), hex(peek64(screen))));
            }
        }
        self.seen[me].seen_ns = now;
        // (a screen with no update for 200 ms has stopped)
        for s in &mut self.seen {
            if s.running && now - s.seen_ns > 200_000_000 {
                s.running = false;
                if trace() {
                    host_sys::log::info(&format!("menu: screen {} stopped", hex(s.screen)));
                }
            }
        }
        // (whether a screen has a focused button is looked at 10 times a second: each look reads its list)
        let n = self.seen[me].n;
        self.seen[me].n = n.wrapping_add(1);
        if n.is_multiple_of(6) {
            let had = self.seen[me].focus;
            let ctl = layout::SCREEN_CONTROLLER.read(screen).unwrap_or(0);
            let mut focus = false;
            if layout::CONTROLLER_FOCUS.read(ctl).unwrap_or(0) != 0 {
                each_entry(screen, 400, |b| focus = focus || focused_shown(b));
            }
            self.seen[me].focus = focus;
            if had && !focus {
                self.seen[me].lost_ns = now;
            }
            if trace() && focus != had {
                let has = if focus { "has" } else { "no longer has" };
                host_sys::log::info(&format!(
                    "menu: screen {} {has} a focused button ({} frames in)",
                    hex(screen),
                    self.seen[me].n
                ));
            }
        }
        // (the Map page: the panel's frame running alone)
        let running = self.seen.iter().filter(|s| s.screen != 0 && s.running);
        let (mut frame, mut other) = (false, false);
        for s in running {
            frame |= s.vt == layout::PANEL_FRAME_VTABLE;
            other |= s.vt == layout::KEY_ITEMS_VTABLE || s.vt == layout::THREADS_VTABLE || s.screen == pause_screen();
        }
        let map = frame && !other;
        if MAP_PAGE.swap(map, Ordering::Relaxed) != map && trace() {
            host_sys::log::info(&format!("menu: the panel's Map page {}", if map { "shown" } else { "gone" }));
        }
        // The mouse is for the one in front: of those that ran in the last 100 ms with a focused button shown (or one
        // gone for under 0.5 s: the map's list loses it for 6 to 24 frames as it moves; the panel's pages and the item
        // carousel, which show none, whenever they run), the one that came last (a dialog over the menu that opened it).
        let mut front: Option<usize> = None;
        for (i, s) in self.seen.iter().enumerate() {
            let takes = s.focus
                || now - s.lost_ns < 500_000_000
                || panel_page_vt(s.vt) >= 0
                || s.vt == layout::ITEM_CHOICE_VTABLE;
            if s.screen != 0
                && takes
                && s.running
                && now - s.seen_ns < 100_000_000
                && front.is_none_or(|f| s.first_ns > self.seen[f].first_ns)
            {
                front = Some(i);
            }
        }
        let front_screen = front.map_or(0, |f| self.seen[f].screen);
        if trace() && front.is_some() && front_screen != self.front_was {
            host_sys::log::info(&format!("menu: the mouse is for screen {}", hex(front_screen)));
        }
        self.front_was = front_screen;
        // (no screen has held the mouse for 50 ms of frames, the HUD's among them in play: the game's menus have
        // closed, and the window gives the camera its mouse back now, not after the host's 300 ms)
        let gone = front.is_none() && self.none_since != 0 && now - self.none_since > 50_000_000;
        self.none_since = if front.is_some() {
            0
        } else if self.none_since != 0 {
            self.none_since
        } else {
            now
        };
        (front == Some(me), gone, front.is_some_and(|f| panel_page_vt(self.seen[f].vt) >= 0))
    }
}

/// Every menu screen's update (`hos_game_menu_tick`): the screens tracked, and the mouse for the one in front. While
/// an input recording plays, the mouse is the recording's: its focus changes and item choices given at the frame
/// they were made at, on their screen (a button only when it is one of this screen's buttons now, an item key only
/// when it is one of the page's items; any other, or one the setter refuses, counted as not met).
pub fn tick(c: &mut impl Caller, screen: u64) {
    if screen == 0 {
        return;
    }
    sprint_menu_tick(screen);
    if !MOUSE_MENUS {
        return;
    }
    if peek64(screen) == layout::ITEM_CHOICE_VTABLE {
        host_sys::mouse::item_choice_shown();
    }
    let now = host_sys::time::now_ns();
    let (mine, gone, panel) = lock(&SCREENS).update(screen, now);
    // (a turn dropped even when no screen owns the mouse, so it cannot survive closing and reopening the panel)
    if !panel || host_sys::movie::playing() {
        PANEL_CANCEL.store(true, Ordering::Relaxed);
    }
    if gone {
        host_sys::mouse::game_menu_gone();
    }
    if host_sys::movie::playing() {
        while let Some(choice) = host_sys::movie::menu_take(screen) {
            let met = match &choice {
                MenuChoice::Focus(button) => {
                    let mut has = false;
                    each_entry(screen, 400, |b| has = has || (b != 0 && b == *button));
                    has && focus_button(c, screen, *button) >= 0
                }
                MenuChoice::ItemKey(key) => ITEM_KEYS.contains(&key.as_str()) && set_item_key(c, screen, key),
            };
            host_sys::movie::menu_done(met);
        }
    } else if mine {
        mouse_tick(c, screen);
    }
    if screen == pause_screen() {
        TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

/// menu.focus (entry): the screen, the pane and the caller's return address, before the handler runs.
pub(crate) fn on_menu_focus(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    focus(g.x(layout::FOCUS_SCREEN_REG), g.x(layout::FOCUS_PANE_REG), g.lr());
    0
}

/// menu.update (entry): the screen, before its update runs.
pub(crate) fn on_menu_update(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let screen = g.x(layout::UPDATE_SCREEN_REG);
    tick(g, screen);
    0
}

/// This module's engine callbacks, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] =
    &[("menu.focus", on_menu_focus), ("menu.update", on_menu_update)];

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    #[test]
    fn a_lists_rows_meet_halfway_and_its_ends_grow_alike() {
        let mut h = Hit::EMPTY;
        h.n = 3;
        h.rect[0] = rect(-500.0, 100.0, 500.0, 200.0);
        h.rect[1] = rect(-500.0, -100.0, 500.0, 0.0);
        h.rect[2] = rect(-500.0, -300.0, 500.0, -200.0);
        list_boxes(&mut h);
        assert_eq!(h.rect[0], rect(-500.0, 50.0, 500.0, 250.0), "the top row: down to halfway, up as much");
        assert_eq!(h.rect[1], rect(-500.0, -150.0, 500.0, 50.0));
        assert_eq!(h.rect[2], rect(-500.0, -350.0, 500.0, -150.0));
    }

    #[test]
    fn a_small_box_is_made_a_line_wide() {
        let mut h = Hit::EMPTY;
        h.n = 1;
        h.rect[0] = rect(-30.0, -30.0, 30.0, 30.0);
        list_boxes(&mut h);
        assert_eq!(h.rect[0], rect(-550.0, -30.0, 550.0, 30.0));
    }

    #[test]
    fn the_tabs_are_where_the_menu_shows_them() {
        assert_eq!(tab_at(-1000.0, 1000.0), TAB_L);
        assert_eq!(tab_at(-700.0, 1000.0), 0);
        assert_eq!(tab_at(-228.0, 1000.0), 1);
        assert_eq!(tab_at(240.0, 1000.0), 2);
        assert_eq!(tab_at(708.0, 1000.0), 3);
        assert_eq!(tab_at(1014.0, 1000.0), TAB_R);
        assert_eq!(tab_at(0.0, 0.0), -1);
        assert!(on_back_prompt(1700.0, -1000.0));
        assert!(!on_back_prompt(1700.0, -900.0));
    }

    #[test]
    fn an_item_key_ends_where_a_name_cannot_go_on() {
        assert_eq!(item_of_key(b"Item_Medal_Fire"), Some(8));
        assert_eq!(item_of_key(b"Item_Medal_Fire.x"), Some(8), "a length-held string: what follows is not the name's");
        assert_eq!(item_of_key(b"Item_Medal_Fire_2"), None);
        assert_eq!(item_of_key(b"Item_Medal_FireX"), None);
        assert_eq!(item_of_key(b"Item_Stone"), None);
    }

    #[test]
    fn a_text_is_printable_or_a_dash() {
        host_sys::fake::reset();
        host_sys::fake::map(0x8000_0000, 0x1000);
        host_sys::fake::write(0x8000_0000, b"PaItemMenu_00\0");
        assert_eq!(text_at(0x8000_0000, 96), "PaItemMenu_00");
        host_sys::fake::write(0x8000_0100, b"Pane\x01rest\0");
        assert_eq!(text_at(0x8000_0100, 64), "Pane");
        host_sys::fake::write(0x8000_0200, b"ab\x01\0");
        assert_eq!(text_at(0x8000_0200, 64), "-");
        assert_eq!(text_at(0x10, 64), "-");
    }

    #[test]
    fn a_buttons_hit_box_is_its_rectangle_through_its_matrix() {
        host_sys::fake::reset();
        host_sys::fake::map(0x8000_0000, 0x1000);
        let (button, bx) = (0x8000_0000u64, 0x8000_0100u64);
        host_sys::fake::write_u64(button + 0x58, bx);
        let mut m = [0f32; 12];
        m[0] = 2.0;
        m[4] = 1.0;
        m[9] = 100.0;
        m[10] = -50.0;
        for (i, v) in m.iter().enumerate() {
            host_sys::fake::write_u32(bx + 0x28 + 4 * i as u64, v.to_bits());
        }
        for (i, v) in [-10.0f32, -5.0, 20.0, 10.0].iter().enumerate() {
            host_sys::fake::write_u32(bx + 0x84 + 4 * i as u64, v.to_bits());
        }
        assert_eq!(button_rect(button), Some(rect(80.0, -55.0, 120.0, -45.0)));
        host_sys::fake::write_u32(bx + 0x28, 0);
        assert_eq!(button_rect(button), None, "hidden: its matrix is 0");
    }

    /// The tests that read or write the process's menu state ([`MAP_PAGE`]) run one at a time.
    static MENU_STATE: Mutex<()> = Mutex::new(());

    /// A menu screen of that vtable, with nothing in it.
    fn screen(at: u64, vtable: u64) -> u64 {
        host_sys::fake::write_u64(at, vtable);
        at
    }

    /// The mouse at a place of the layout, with the wheel's notches.
    fn wheel_at(x: i32, y: i32, wheel: i32) {
        // (a window of 3840 x 2160: a pixel is a unit of the layout's)
        let pointer = host_sys::mouse::Pointer {
            x: 1920 + x,
            y: 1080 - y,
            width: 3840,
            height: 2160,
            pressed: 0,
            wheel,
            hidden: false,
        };
        host_sys::fake::set_mouse(host_sys::fake::MouseState { pointer: Some(pointer), ..Default::default() });
    }

    #[test]
    fn the_wheel_turns_the_panels_pages_on_key_items_and_over_its_tab_bar() {
        let _alone = lock(&MENU_STATE);
        host_sys::fake::reset();
        host_sys::fake::map(0x8000_0000, 0x1000);
        host_sys::fake::set_now(1_000_000_000_000);
        let keys = screen(0x8000_0000, layout::KEY_ITEMS_VTABLE);
        let panel = screen(0x8000_0200, layout::PANEL_FRAME_VTABLE);
        let threads = screen(0x8000_0400, layout::THREADS_VTABLE);
        let mut m = Mouse::new();
        let run = |m: &mut Mouse, screen: u64, at: (i32, i32), wheel: i32, after_ns: i64| {
            host_sys::fake::advance(after_ns);
            wheel_at(at.0, at.1, wheel);
            m.tick(&mut crate::call::OwnThread, screen);
        };
        let taps = host_sys::fake::taps;
        // (successive notches: one turn now, one waiting, the third dropped, the waiting one 0.3 s on)
        run(&mut m, keys, (0, 0), -1, 0);
        assert_eq!(taps(), ["0.00:R/75"], "Key Items, anywhere: down is the next page");
        run(&mut m, keys, (0, 0), -1, 0);
        run(&mut m, keys, (0, 0), -1, 0);
        run(&mut m, keys, (0, 0), 0, 200_000_000);
        assert_eq!(taps().len(), 1, "not while the page slides in");
        run(&mut m, keys, (0, 0), 0, 100_000_000);
        assert_eq!(taps(), ["0.00:R/75", "0.00:R/75"]);
        run(&mut m, keys, (-800, -500), 1, 300_000_000);
        assert_eq!(taps()[2], "0.00:L/75", "up: the page before");
        // (a spin: one now, one waiting)
        run(&mut m, keys, (0, 0), -5, 300_000_000);
        run(&mut m, keys, (0, 0), 0, 300_000_000);
        assert_eq!(taps()[3..], ["0.00:R/75", "0.00:R/75"]);
        // (the Map page: the tab bar turns the page, with no floor and no zoom; its middle keeps both)
        MAP_PAGE.store(true, Ordering::Relaxed);
        run(&mut m, panel, (0, 1000), -1, 300_000_000);
        assert_eq!(taps()[5..], ["0.00:R/75"]);
        run(&mut m, panel, (0, 0), -1, 300_000_000);
        assert_eq!(taps()[6..], ["0.00:DOWN/75"]);
        MAP_PAGE.store(false, Ordering::Relaxed);
        run(&mut m, threads, (300, 1000), 1, 300_000_000);
        assert_eq!(taps()[7..], ["0.00:L/75"], "Threads of Time, over the tab bar");
        // (closing before the second turn discards it: B, read before the screen leaves the front)
        run(&mut m, threads, (300, 1000), -2, 300_000_000);
        assert_eq!(taps()[8..], ["0.00:R/75"]);
        buttons(1 << 1);
        buttons(0);
        run(&mut m, threads, (300, 1000), 0, 300_000_000);
        assert_eq!(taps().len(), 9, "no turn survives the panel's close");
        // (a press held across reads is one press)
        buttons(1 << 10);
        assert!(PANEL_CANCEL.swap(false, Ordering::Relaxed));
        buttons(1 << 10);
        assert!(!PANEL_CANCEL.load(Ordering::Relaxed));
        buttons(0);
        // (another screen takes the mouse: the waiting turn is dropped)
        run(&mut m, threads, (300, 1000), -2, 300_000_000);
        m.panel_turns(0x8000_0600);
        run(&mut m, threads, (300, 1000), 0, 300_000_000);
        assert_eq!(taps().len(), 10);
    }

    #[test]
    fn the_item_carousel_has_the_mouse_with_none_of_its_buttons_focused() {
        // (as it opens, showing its choice: Claysong #2672)
        let _alone = lock(&MENU_STATE);
        host_sys::fake::reset();
        host_sys::fake::map(0x8000_0000, 0x1000);
        let choice = screen(0x8000_0000, layout::ITEM_CHOICE_VTABLE);
        let mut s = Screens { seen: [Seen::EMPTY; 24], front_was: 0, none_since: 0 };
        // (past the half second in which any screen's focus gone counts)
        assert_eq!(s.update(choice, 10_000_000_000), (true, false, false));
        let other = screen(0x8000_0200, 0x8400_0000);
        assert!(!s.update(other, 10_000_000_000).0, "a screen with no focused button");
    }

    #[test]
    fn every_callback_names_a_site_of_the_def() {
        for (site, _) in ENGINE_CALLBACKS {
            assert!(game_sites::SiteId::by_name(site).is_some(), "{site}");
        }
    }
}
