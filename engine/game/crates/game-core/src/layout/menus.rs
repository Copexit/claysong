//! The layout the menus' mouse reads: the menu screens and their buttons, the pause menu's panes, Key Items' page, the
//! map page's floors, and the functions of the game's it calls (all of build e0f3ccfa).

use guest::GameFn;

use crate::mem::Field;

// ---- the screens, by vtable ----

/// The screens whose update means a game menu is up, for Sprint (the pause menu's, the panel's frame, Key Items',
/// Threads of Time's): the first is the pause menu's.
pub const SPRINT_MENU_VTABLES: [u64; 4] = [0x84c0_baa8, PANEL_FRAME_VTABLE, KEY_ITEMS_VTABLE, THREADS_VTABLE];
/// The R button's item choice (N_SlideList_00: a carousel of the items in a row, shown while R is held in play).
pub const ITEM_CHOICE_VTABLE: u64 = 0x84c0_d430;
/// The panel's frame (Key Items, Threads of Time and the Map; it runs under the pause menu too): the Map page has no
/// screen of its own, so the frame running alone is the Map page.
pub const PANEL_FRAME_VTABLE: u64 = 0x84c0_8aa0;
/// Key Items' screen (the panel's page 0), running only while it is shown.
pub const KEY_ITEMS_VTABLE: u64 = 0x84c0_7798;
/// Threads of Time's screen (page 1; its list of threads: N_SlideList_00, the framework's buttons).
pub const THREADS_VTABLE: u64 = 0x84c0_4a18;
/// The game's HUD screen (the songs' icons, its 30 Pa_MelodyIcon_00; it runs through the play): it holds the map
/// page's floors.
pub const HUD_SCREEN_VTABLE: u64 = 0x84c0_8300;

// ---- a screen ----

/// A screen's list of entries: its head node (a node equal to it ends the list).
pub const SCREEN_LIST_HEAD: u64 = 136;
/// ... its first node.
pub const SCREEN_LIST_FIRST: Field<u64> = Field::new(144);
/// ... an entry's offset from its node.
pub const SCREEN_LIST_OFFSET: Field<i32> = Field::new(156);
/// A list node's next node.
pub const NODE_NEXT: Field<u64> = Field::new(8);
/// An entry's button.
pub const ENTRY_BUTTON: Field<u64> = Field::new(24);
/// A screen's UI controller; its +96 the focus manager.
pub const SCREEN_CONTROLLER: Field<u64> = Field::new(32);
/// The UI controller's focus manager.
pub const CONTROLLER_FOCUS: Field<u64> = Field::new(96);
/// A screen's layout (its panes looked up by name).
pub const SCREEN_LAYOUT: Field<u64> = Field::new(40);

/// Key Items' screen: the page's key buffer (a pointer to the text of the item chosen).
pub const KEYS_BUFFER: u64 = 760;
/// ... its room.
pub const KEYS_ROOM: Field<i32> = Field::new(768);
/// ... the page's mode (0 browsing, 1 an item's details shown).
pub const KEYS_MODE: Field<i32> = Field::new(840);

/// The HUD screen: the map page's floors, three `i32`s: the floor chosen (2F 1, 1F 0, B1 -1), how many floors, the
/// lowest (found by a search of memory in Lord Jabu-Jabu's Belly).
pub const HUD_FLOORS: u64 = 0x1368;

// ---- a pane and a button ----

/// A pane's flags byte: bit 0x20, its owner is one more step away.
pub const PANE_FLAGS: Field<u8> = Field::new(65);
/// ... the bit.
pub const PANE_FLAG_INDIRECT: u8 = 0x20;
/// A pane's owner (or, with the flag, the owner's holder: its +48).
pub const PANE_OWNER: u64 = 32;
/// ... the holder's owner.
pub const PANE_OWNER_INDIRECT: u64 = 48;
/// A pane's name (a pointer to its text).
pub const PANE_NAME: Field<u64> = Field::new(0x18);
/// The owner's screen (for the trace).
pub const OWNER_SCREEN: Field<u64> = Field::new(40);
/// A page object's name, f_807923a0's: +128, then +248, then +24, its text.
pub const PAGE_NAME_WALK: [u64; 3] = [128, 248, 24];
/// The pause menu's pages by their panes' names: 0 Collection, 1 Equipment, 2 Items, 3 System.
pub const PAGES: [&str; 4] = ["PaCollectMenu_00", "PaEquipmentMenu_00", "PaItemMenu_00", "PaSystemMenu_00"];

/// A button's focus state (0: not focused).
pub const BUTTON_STATE: Field<u8> = Field::new(56);
/// A button's boxes (0xb0 apart): the first is its hit box.
pub const BUTTON_BOX: Field<u64> = Field::new(0x58);
/// A box's global matrix, 3 x 4 by column (the translation at +0x4c, +0x50; the layout's units).
pub const BOX_MATRIX: u64 = 0x28;
/// ... its rectangle (x, y, w, h about the box's origin).
pub const BOX_RECT: u64 = 0x84;
/// The second box's scale.
pub const BOX2_SCALE: u64 = 0xd8;
/// The second box's translation (centred on the slot's picture).
pub const BOX2_CENTRE: u64 = 0xfc;

// ---- Key Items' items ----

/// The item database's holder.
pub const ITEM_DB_SLOT: u64 = 0x84c9_e0d0;
/// An item list: its count.
pub const ITEM_LIST_COUNT: Field<i32> = Field::new(8);
/// ... its entries.
pub const ITEM_LIST_ENTRIES: Field<u64> = Field::new(16);
/// The two lists of the database Key Items' page shows, in its order.
pub const ITEM_LISTS: [u64; 2] = [4, 3];

// ---- the game's functions ----

/// The focus setter (screen, button, flag), as the game's screens call it (f_80795090).
pub const FOCUS_SET: GameFn = GameFn(0x8088_ffc0);
/// The item database's list (db, which).
pub const ITEM_LIST: GameFn = GameFn(0x80a8_f690);
/// An entry's key, step one (f_8002a520).
pub const ITEM_KEY_A: GameFn = GameFn(0x8002_a520);
/// ... step two (f_80d666a0, its second argument 0).
pub const ITEM_KEY_B: GameFn = GameFn(0x80d6_66a0);
/// ... step three (f_8002a4c0): a string, its text first.
pub const ITEM_KEY_C: GameFn = GameFn(0x8002_a4c0);
/// An entry's pane's name (f_80a963c0: its text first).
pub const ITEM_PANE_NAME: GameFn = GameFn(0x80a9_63c0);
/// The pane of a name in a layout (f_8078e2b0).
pub const LAYOUT_PANE: GameFn = GameFn(0x8078_e2b0);
/// A pane's position (f_8078fcb0): x in s0, y in s1.
pub const PANE_POS: GameFn = GameFn(0x8078_fcb0);
/// Key Items' refresh (f_833fda00: screen, its key buffer): the cursor's key and the item's name and description.
pub const ITEM_REFRESH: GameFn = GameFn(0x833f_da00);

// ---- the sites ----

/// menu.focus (entry): the screen.
pub const FOCUS_SCREEN_REG: usize = 0;
/// ... the pane.
pub const FOCUS_PANE_REG: usize = 1;
/// menu.update (entry): the screen.
pub const UPDATE_SCREEN_REG: usize = 0;
