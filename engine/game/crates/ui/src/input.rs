//! What the renderer hands the UI each present (`MkwUiInput`, `gpu/vk/ui_draw.h`) and what the UI says back
//! (`MkwUiOutput`), and the same as plain Rust ([`Input`]) for the UI thread and the tests.

use std::sync::Arc;

/// `MKW_UI_NAV_*`: the menu's own actions, from the keys and the controller as the Insert menu reads them
/// (`gpu/vk/vk_menu_keys.h`): each bit set the present it was pressed (the renderer repeats a held one as the menu
/// does).
pub mod nav {
    /// Up (the arrow, the D-pad, the left stick).
    pub const UP: u32 = 1;
    /// Down.
    pub const DOWN: u32 = 2;
    /// Left.
    pub const LEFT: u32 = 4;
    /// Right.
    pub const RIGHT: u32 = 8;
    /// Confirm (Enter, the button A is bound to).
    pub const CONFIRM: u32 = 16;
    /// Back (Esc, B's button, a right click).
    pub const BACK: u32 = 32;
    /// The tab before (the left shoulder; Q and Home by the keys: `Core::menu_keys`).
    pub const TAB_PREV: u32 = 64;
    /// The tab after (the right shoulder; E and End).
    pub const TAB_NEXT: u32 = 128;
    /// Delete: an input's default asked for (`onReset`).
    pub const RESET: u32 = 256;
    /// Right Shift, the pad's Y: the hosted settings page's compact toggled (the Insert menu's: [`Output::compacts`]).
    pub const COMPACT: u32 = 512;
}

/// `MKW_UI_IN_*`: the input's own switches.
pub mod flag {
    /// The Insert menu is open: it has every input, the UI none.
    pub const MENU_OPEN: u32 = 1;
    /// The pointer is over the window's client area.
    pub const POINTER_IN: u32 = 2;
    /// The last input was the controller's (prompts show its glyphs; the focus ring shows).
    pub const PAD: u32 = 4;
    /// Shift held.
    pub const SHIFT: u32 = 8;
    /// Ctrl (Command) held.
    pub const CTRL: u32 = 16;
    /// The input is the hosted page's (`host_*`): the Insert menu's keys, controller, typed text and pointer.
    pub const HOSTED: u32 = 64;
    /// `taken` holds the serial of the last frame whose texture changes the renderer took.
    pub const TAKEN: u32 = 128;
}

/// `MKW_UI_OUT_*`: what the UI asks of the renderer after a present.
pub mod out {
    /// A window of the UI has the focus: the game and the old UI get no keys or controller (unless `PASS_INPUT`).
    pub const FOCUS: u32 = 1;
    /// A text field is being typed into: the window's text input (and the IME) on, `ime_rect` where.
    pub const TEXT: u32 = 2;
    /// The focused window leaves the game its keys and controller (`passInput`); its clicks are its own.
    pub const PASS_INPUT: u32 = 4;
    /// The pointer is over a window of the UI: a click there is the UI's.
    pub const POINTER_OVER: u32 = 8;
    /// Something animates (a caret, a drag, a scroll easing): tick again next present even with no input.
    pub const ANIMATING: u32 = 16;
    /// The player copied (Ctrl+C) or cut (Ctrl+X) a field's selection: `copy` goes on the system's clipboard. Once.
    pub const COPY: u32 = 32;
    /// The hosted page did not take Back (no `@back` or `@no` control): the host goes back itself (the menu closes).
    /// Once.
    pub const BACK: u32 = 64;
    /// A control of the hosted page whose `focusKey` is `@close` or starts `@close:` was pressed: the host closes (the
    /// menu, over a strip it opened). Once.
    pub const CLOSE: u32 = 128;
    /// The last input the player used was the pointer (moved, clicked, the wheel), not the keys or the controller: a
    /// host shows the pointer's look (its prompts hidden). Every present while it holds.
    pub const POINTER: u32 = 256;
    /// The last input the player used was the controller (`flag::PAD`, not the pointer since): a host shows the
    /// controller's look (the Insert menu's controller bar). Every present while it holds.
    pub const PAD: u32 = 512;
    /// A Choice is open as a dropdown: Up and Down move its cursor, Confirm chooses, Back closes it (a host's hints say
    /// so). Every present while it holds.
    pub const DROPDOWN: u32 = 1024;
    /// A Keybind listens for its key: the host sends every key (Shift, Ctrl, Alt and Caps Lock too, which it keeps for
    /// itself otherwise). Every present while it holds.
    pub const LISTENS: u32 = 2048;
}

/// `MKW_UI_CURSOR_*`: the system cursor's shape the UI asks for ([`Output::cursor`]): what a click on what is under the
/// pointer would do. The host shows it while the pointer is over its window and shown, and the arrow otherwise.
pub mod cursor {
    /// The arrow: nothing under the pointer does anything on a click; also the keys' and the controller's mode, the
    /// pointer outside every window of the UI, and a disabled control.
    pub const DEFAULT: u32 = 0;
    /// A hand: a click does something (a Pressable, a Choice, a Slider, a Keybind, a Tabs' title, a List's item, a
    /// dropdown's option, a Window's close box).
    pub const POINTER: u32 = 1;
    /// An I-beam: a TextInput.
    pub const TEXT: u32 = 2;
    /// A circle struck through.
    pub const NOT_ALLOWED: u32 = 3;
    /// Left and right: a Compare's divider, a Slider's thumb while dragged.
    pub const EW_RESIZE: u32 = 4;
    /// Up and down.
    pub const NS_RESIZE: u32 = 5;
    /// Corner to corner: a resizable Window's grip.
    pub const NWSE_RESIZE: u32 = 6;
    /// Four ways: a Window dragged by its title bar.
    pub const MOVE: u32 = 7;
    /// A cross: aiming, drawing (a Canvas's).
    pub const CROSSHAIR: u32 = 8;
    /// Each shape by its name in a `cursor` prop (CSS's names).
    pub const NAMES: [(&str, u32); 9] = [
        ("default", DEFAULT),
        ("pointer", POINTER),
        ("text", TEXT),
        ("not-allowed", NOT_ALLOWED),
        ("ew-resize", EW_RESIZE),
        ("ns-resize", NS_RESIZE),
        ("nwse-resize", NWSE_RESIZE),
        ("move", MOVE),
        ("crosshair", CROSSHAIR),
    ];
}

/// `MKW_UI_BUTTON_*`: the mouse's buttons.
pub mod button {
    /// The left one.
    pub const LEFT: u32 = 1;
    /// The right one.
    pub const RIGHT: u32 = 2;
    /// The middle one.
    pub const MIDDLE: u32 = 4;
}

/// `MkwUiInput`: one present's input, the renderer's.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct InputC {
    /// `MKW_UI_VERSION`.
    pub version: u32,
    /// [`flag`].
    pub flags: u32,
    /// The pointer, pixels of the target.
    pub pointer: [f32; 2],
    /// [`button`] held now.
    pub buttons: u32,
    /// Pressed since the last present.
    pub pressed: u32,
    /// Let go since the last present.
    pub released: u32,
    /// [`nav`] pressed (or repeated) this present.
    pub nav: u32,
    /// The wheel since the last present, lines (x, y; y up positive).
    pub wheel: [f32; 2],
    /// Seconds since the last present.
    pub dt: f32,
    /// The controller's glyphs: 0 keyboard, 1 Xbox, 2 PlayStation, 3 Switch, 4 Steam Deck.
    pub glyphs: u32,
    /// Keys pressed this present, Windows virtual-key codes (a `Keybind` waiting, a text field's editing keys).
    pub keys: *const u16,
    /// Text typed this present, UTF-8 (`ntext` bytes; not NUL-terminated).
    pub text: *const u8,
    /// The IME's composition now, UTF-8 (`ncompose` bytes; 0 none).
    pub compose: *const u8,
    /// How many keys.
    pub nkeys: u32,
    /// Text bytes.
    pub ntext: u32,
    /// Composition bytes.
    pub ncompose: u32,
    /// The caret inside the composition, bytes (-1: at its end).
    pub compose_caret: i32,
    /// The page the renderer hosts (`host_surface` not 0): where, pixels (left, top, right, bottom).
    pub host_rect: [f32; 4],
    /// Whose: its mod's id, UTF-8 (`nhost_mod` bytes).
    pub host_mod: *const u8,
    /// `host_mod`'s bytes.
    pub nhost_mod: u32,
    /// 0 none, 1 the mod's settings page, 2 its debug page.
    pub host_surface: u32,
    /// The host's banner, pixels (left, top, right, bottom; all 0: none): the hosted page's top Tabs' titles are
    /// drawn there (`root::HOSTED_BAR`), its panels in `host_rect`.
    pub bar_rect: [f32; 4],
    /// [`flag::TAKEN`]: the serial of the last frame whose texture changes the renderer took. Until then a frame's
    /// changes are handed over again (carried into newer frames), never dropped.
    pub taken: u64,
    /// `host_surface` 1: the Insert menu's unit (pixels per point of a 720-line window, at its Menu size).
    pub menu_unit: f32,
    /// And the edge it keeps clear, pixels (the menu's frame is drawn by them: `longshot-game` `screens`).
    pub menu_safe: f32,
    /// This present's time on the host's clock (`hos_now_ns`, claysong/time's `now()`), ns; 0 none.
    pub now_ns: i64,
    /// (version 11) `host_surface` 1: the Menu size's share of Medium (1 at Medium: vk_ui_theme.h `unit`); the
    /// hosted page's rows are drawn at it, as the frame at `menu_unit`.
    pub menu_share: f32,
    /// 0.
    pub reserved: u32,
}

/// `MkwUiOutput`: what the UI asks of the renderer, as of the last tick done. Its texts are UTF-8, not
/// NUL-terminated, and live until the renderer's next `game_ui_present` (the caller keeps them: [`Output`]).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OutputC {
    /// [`out`].
    pub flags: u32,
    /// `copy`'s bytes.
    pub ncopy: u32,
    /// The caret's box while typing (for the IME's candidates), pixels: left, top, right, bottom.
    pub ime_rect: [f32; 4],
    /// [`out::COPY`]: the text for the clipboard (else null).
    pub copy: *const u8,
    /// The focused control's name (its `label`; null none): the Insert menu's help box's title.
    pub label: *const u8,
    /// Its help (null none).
    pub help: *const u8,
    /// `label`'s bytes.
    pub nlabel: u32,
    /// `help`'s bytes.
    pub nhelp: u32,
    /// The focused control's name for a host's status (the control bridge's `overlays.focus`; null none): its `label`,
    /// else a Tabs' shown title, else its `focusKey`.
    pub focus: *const u8,
    /// `focus`'s bytes.
    pub nfocus: u32,
    /// The system cursor's shape ([`cursor`]), every present.
    pub cursor: u32,
}

impl Default for OutputC {
    fn default() -> Self {
        Self {
            flags: 0,
            ncopy: 0,
            ime_rect: [0.0; 4],
            copy: std::ptr::null(),
            label: std::ptr::null(),
            help: std::ptr::null(),
            nlabel: 0,
            nhelp: 0,
            focus: std::ptr::null(),
            nfocus: 0,
            cursor: cursor::DEFAULT,
        }
    }
}

/// What the UI asks of the renderer, as of the last tick done (its C view is [`OutputC`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    /// [`out`].
    pub flags: u32,
    /// The caret's box while typing, pixels: left, top, right, bottom.
    pub ime_rect: [f32; 4],
    /// [`out::COPY`]'s text: given once.
    pub copy: Option<Arc<str>>,
    /// The `label` of the control whose help a host shows: the focused one's, or the one's under the pointer (its row's)
    /// while the pointer is the player's last input.
    pub label: Option<Arc<str>>,
    /// Its `help`.
    pub help: Option<Arc<str>>,
    /// The hints a mod gives the host's controller bar: the nearest `hints` from the focused control up to its root
    /// (the hosted page's root's when nothing is focused).
    pub hints: Option<Arc<[crate::ops::Hint]>>,
    /// The focused control's name for a host's status: its `label`, else a Tabs' shown title, else its `focusKey`.
    pub focus: Option<Arc<str>>,
    /// A control has the focus (in the window with it): the host's hint bar shows only then.
    pub focused: bool,
    /// The system cursor's shape for what is under the pointer ([`cursor`]).
    pub cursor: u32,
    /// How many times the player asked for the compact menu, or the full one ([`nav::COMPACT`]), since the start: its
    /// host toggles it once for each more (a count, so an output read twice asks once).
    pub compacts: u32,
}

impl Output {
    /// Its C view, pointing into it (valid while it lives unchanged).
    #[must_use]
    pub fn c(&self) -> OutputC {
        let view = |t: &Option<Arc<str>>| {
            t.as_ref().map_or((std::ptr::null(), 0), |t| (t.as_ptr(), u32::try_from(t.len()).unwrap_or(0)))
        };
        let (copy, ncopy) = view(&self.copy);
        let (label, nlabel) = view(&self.label);
        let (help, nhelp) = view(&self.help);
        let (focus, nfocus) = view(&self.focus);
        let flags = if self.copy.is_some() { self.flags | out::COPY } else { self.flags & !out::COPY };
        OutputC {
            flags,
            ncopy,
            ime_rect: self.ime_rect,
            copy,
            label,
            help,
            nlabel,
            nhelp,
            focus,
            nfocus,
            cursor: self.cursor,
        }
    }
}

/// One present's input, as the UI reads it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Input {
    /// [`flag`].
    pub flags: u32,
    /// The pointer, pixels.
    pub pointer: [f32; 2],
    /// [`button`] held.
    pub buttons: u32,
    /// Pressed this present.
    pub pressed: u32,
    /// Let go this present.
    pub released: u32,
    /// [`nav`] this present.
    pub nav: u32,
    /// The wheel, lines.
    pub wheel: [f32; 2],
    /// Seconds since the last present.
    pub dt: f32,
    /// This present's time on the host's clock, ns (0: none): what a style's drift moves by.
    pub now_ns: i64,
    /// The controller's glyphs.
    pub glyphs: u32,
    /// Keys pressed, virtual-key codes.
    pub keys: Vec<u16>,
    /// Text typed.
    pub text: String,
    /// The IME's composition (empty: none), and its caret in bytes.
    pub compose: String,
    /// Likewise.
    pub compose_caret: Option<usize>,
    /// The page the renderer hosts this present.
    pub host: Option<crate::core::Host>,
    /// The serial of the last frame whose texture changes the renderer took (`None`: none yet), for
    /// [`crate::thread::UiThread::present`].
    pub taken: Option<u64>,
}

impl Input {
    /// This present's input over `earlier`, a present the UI did not take yet: what happened in that one (its presses,
    /// its moves, its keys and text, its wheel, its time) is kept in this one, never lost because the UI's thread was
    /// behind; the state (the pointer, the buttons held, the flags, the host) is this one's.
    pub fn absorb(&mut self, earlier: Input) {
        self.pressed |= earlier.pressed;
        self.released |= earlier.released;
        self.nav |= earlier.nav;
        self.wheel = [self.wheel[0] + earlier.wheel[0], self.wheel[1] + earlier.wheel[1]];
        self.dt += earlier.dt;
        if !earlier.keys.is_empty() {
            let mut keys = earlier.keys;
            keys.append(&mut self.keys);
            self.keys = keys;
        }
        if !earlier.text.is_empty() {
            self.text.insert_str(0, &earlier.text);
        }
        if self.taken.is_none() {
            self.taken = earlier.taken;
        }
    }

    /// Nothing at all happened: no tick is needed for it.
    #[must_use]
    pub fn is_idle(&self, last: &Input) -> bool {
        self.pressed == 0
            && self.released == 0
            && self.nav == 0
            && self.wheel == [0.0, 0.0]
            && self.keys.is_empty()
            && self.text.is_empty()
            && self.compose == last.compose
            && self.pointer == last.pointer
            && self.buttons == last.buttons
            && self.flags == last.flags
            && self.host == last.host
    }

    /// Held: a [`flag`].
    #[must_use]
    pub fn has(&self, f: u32) -> bool {
        self.flags & f != 0
    }
}

/// Windows' virtual-key codes the UI reads itself.
pub mod vk {
    /// Backspace.
    pub const BACK: u16 = 0x08;
    /// Tab.
    pub const TAB: u16 = 0x09;
    /// Enter.
    pub const RETURN: u16 = 0x0D;
    /// Esc.
    pub const ESCAPE: u16 = 0x1B;
    /// Page Up.
    pub const PRIOR: u16 = 0x21;
    /// Page Down.
    pub const NEXT: u16 = 0x22;
    /// End.
    pub const END: u16 = 0x23;
    /// Home.
    pub const HOME: u16 = 0x24;
    /// Left.
    pub const LEFT: u16 = 0x25;
    /// Up.
    pub const UP: u16 = 0x26;
    /// Right.
    pub const RIGHT: u16 = 0x27;
    /// Down.
    pub const DOWN: u16 = 0x28;
    /// Delete.
    pub const DELETE: u16 = 0x2E;
    /// A (with Ctrl: all).
    pub const A: u16 = 0x41;
    /// C (copy).
    pub const C: u16 = 0x43;
    /// V (paste).
    pub const V: u16 = 0x56;
    /// X (cut).
    pub const X: u16 = 0x58;
}
