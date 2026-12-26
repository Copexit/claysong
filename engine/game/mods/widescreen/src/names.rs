//! The layouts and panes the planner treats by name, as the ultrawide UI romfs mod's `rules.py` and `menu.py` do by
//! hand (`host/hos_wide_ui.c`'s lists, `RULES` and `classify`).
//!
//! A pane is classed once, when it is first placed in a layout (and again after a change of the screen's shape): its
//! layout's kind, its own rule, and what the HUD's groups and the map need of it ([`Class`]).

/// How a layout is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutKind {
    /// By the plan.
    #[default]
    Plain,
    /// By code from the world (a 3D gauge, a pointer, a speech bubble): never moved.
    World,
    /// On a screen kept whole: its canvas already spans the screen.
    Whole,
    /// Held where the game puts it, at the HUD's size (the text box and its choices).
    Held,
    /// A pause menu page: by hand.
    Page,
    /// A page with a canvas of its own (the System page).
    Canvas,
}

/// What the plan does with one pane, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rule {
    /// As the plan finds it.
    #[default]
    None,
    /// Kept where it is.
    Keep,
    /// Kept, but what is in it is looked into.
    KeepLook,
    /// Drawn the screen's width.
    Widen,
    /// Moved to the left side.
    Left,
    /// Moved to the right side.
    Right,
    /// Slid in by the game from beside its parent: planned where it comes to rest.
    Slide,
    /// At the canvas's origin it tells the map page (kept over the map there); on the minimap it moves with it.
    KeepOrigin,
    /// A held layout's group at its canvas's right edge: in to the screen's side where that is inside the canvas.
    HeldRight,
    /// Kept, at the menus' width (a carousel cut off at its own width).
    KeepWide,
    /// Grown by the screen's extra width (the item preview's panels).
    Grow,
    /// Kept beside the map on the map page.
    KeepTab,
    /// A strip of pause menu pages.
    Strip,
    /// A pane in a strip whose children are its pages' too.
    Pages,
    /// The pages' background, drawn in pieces.
    Split,
    /// A quarter of the area title card's large frame (or its shadow) on the left: on a wider screen drawn in three
    /// strips that reach the picture's side ([`crate::title`]), on a narrower one drawn the screen's width.
    TitleFrameLeft,
    /// ... on the right.
    TitleFrameRight,
}

/// One of the HUD's groups the Custom placement moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// The hearts and magic.
    Health,
    /// The equipped items.
    Items,
    /// The action prompts.
    Action,
}

impl Group {
    /// Every group.
    pub const ALL: [Group; 3] = [Group::Health, Group::Items, Group::Action];

    /// Its index.
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }
}

/// What a pane is to the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Class {
    /// Its layout's kind.
    pub lkind: LayoutKind,
    /// Its own rule.
    pub rule: Rule,
    /// Its layout is one of the HUD's.
    pub hud: bool,
    /// Its layout is drawn over the whole picture, never made smaller.
    pub whole: bool,
    /// Its layout is the system overlay's.
    pub overlay: bool,
    /// Its layout is `MapMenu_00` (the minimap and the map page).
    pub map_layout: bool,
    /// Its layout is the loading fade's.
    pub fade: bool,
    /// Its layout is the action prompts'.
    pub action_layout: bool,
    /// The custom placement's group it heads.
    pub custom_group: Option<Group>,
    /// It heads the minimap's visible group (the map, its markers and frame).
    pub minimap_group: bool,
    /// It is the dungeon's map on the map page: made as a root of its own but drawn in the page's root pane, whose fit
    /// it takes there.
    pub fitted_inside: bool,
}

/// The names a pane is classed by: its layout's and its own.
pub trait Names {
    /// Whether its layout's name is `name`.
    fn layout_is(&self, name: &str) -> bool;
    /// Whether its own name is `name`.
    fn pane_is(&self, name: &str) -> bool;
}

/// Names as text (`None`: none read).
#[derive(Debug, Clone, Copy, Default)]
pub struct TextNames<'a> {
    /// The layout's name.
    pub layout: Option<&'a str>,
    /// The pane's name.
    pub pane: Option<&'a str>,
}

impl Names for TextNames<'_> {
    fn layout_is(&self, name: &str) -> bool {
        self.layout == Some(name)
    }
    fn pane_is(&self, name: &str) -> bool {
        self.pane == Some(name)
    }
}

/// Layouts placed by code from the world.
pub const WORLD_LAYOUTS: [&str; 3] = ["PlayerStatus3D_00", "Pointer_00", "BalloonMessage_00"];
/// The pause menu's pages.
pub const PAGE_LAYOUTS: [&str; 3] = ["PaCollectMenu_00", "PaItemMenu_00", "PaEquipmentMenu_00"];
/// Pages with a canvas of their own.
pub const CANVAS_LAYOUTS: [&str; 1] = ["PaSystemMenu_00"];
/// Layouts of screens kept whole (the item wheel's background, the event fade): nothing in them moves or widens (the
/// item wheel's background widened to 5160 units mapped its capture over 3840 / 5160 of the screen).
pub const WHOLE_LAYOUTS: [&str; 2] = ["ShortCutBG_00", "EventFade_00"];
/// Layouts held where the game puts them, at the HUD's size: the text box and its choices (fitted as a menu's, the
/// choices came out at another scale than the box).
pub const HELD_LAYOUTS: [&str; 1] = ["MessageDialog_00"];
/// The HUD's root layouts: the hearts, magic, rupees and buttons; the place's name; the minimap (the map page is the
/// same layout); the text box's button guide; and the ones placed from the world.
pub const HUD_LAYOUTS: [&str; 8] = [
    "PlayerStatus_00",
    "Location_00",
    "MapMenu_00",
    "Talk_00",
    "MessageLog_01",
    "PlayerStatus3D_00",
    "Pointer_00",
    "BalloonMessage_00",
];
/// Layouts kept the size of a picture over the whole screen: the loading fade.
pub const FULL_LAYOUTS: [&str; 1] = ["LoadingFade_00"];

/// The panes treated by name: layout, pane, rule.
pub const RULES: &[(&str, &str, Rule)] = &[
    // (the HUD: the left gauges are moved by name, their group stays where the pause menu places part of it)
    ("PlayerStatus_00", "N_ScaleL_00", Rule::KeepLook),
    ("PlayerStatus_00", "N_ScaleL_01", Rule::KeepLook),
    ("PlayerStatus_00", "Pa_HeartGauge_00", Rule::Left),
    ("PlayerStatus_00", "Pa_MpGauge_00", Rule::Left),
    ("PlayerStatus_00", "Pa_AgonyStone_00", Rule::Left),
    // (the pause menu: the page strips and the item preview's panels by hand. The game view's fades while a page
    // changes, a capture each and the picture drawing it, kept at their size)
    ("PlusMenu_00", "N_MenuChange_00", Rule::Strip),
    ("PlusMenu_00", "N_MenuChange_01", Rule::Strip),
    ("PlusMenu_00", "N_DreamInfo_00", Rule::Pages),
    ("PlusMenu_00", "P_MenuBg_00", Rule::Split),
    ("PlusMenu_00", "N_3DFade_00", Rule::Keep),
    ("PlusMenu_00", "C_3DFade_00", Rule::Keep),
    ("PlusMenu_00", "C_3DFade_01", Rule::Keep),
    ("PlusMenu_00", "P_3DFade_01", Rule::Keep),
    ("PlusMenu_00", "P_3DFade_02", Rule::Keep),
    ("PlusMenu_00", "P_InfoBg_00", Rule::Grow),
    ("PlusMenu_00", "P_InfoBg_01", Rule::Grow),
    ("PlusMenu_00", "P_InfoBg_02", Rule::Grow),
    ("PlusMenu_00", "P_InfoBg_03", Rule::Right),
    ("PlusMenu_00", "P_MenuBgAmiibo_00", Rule::Left),
    ("PlusMenu_00", "P_MenuBgArrow_00", Rule::Left),
    ("PlusMenu_00", "P_SystemBg_00", Rule::Left),
    ("PaCollectMenu_00", "N_ItemAll_00", Rule::Right),
    ("PaCollectMenu_00", "N_Arrow_00", Rule::Right),
    ("PaItemMenu_00", "N_ItemAll_00", Rule::Left),
    ("PaItemMenu_00", "N_Arrow_00", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_HeadEquip_00", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_HeadEquip_01", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_HeadEquip_02", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_HeadEquip_03", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_FootEquip_00", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_FootEquip_01", Rule::Left),
    ("PaEquipmentMenu_00", "P_AmiiboIcon_00", Rule::Left),
    ("PaEquipmentMenu_00", "N_Arrow_00", Rule::Left),
    ("PaEquipmentMenu_00", "Pa_Epuipment_00", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_01", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_02", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_03", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_04", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_05", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_06", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_07", Rule::Right),
    ("PaEquipmentMenu_00", "Pa_Epuipment_08", Rule::Right),
    ("PaEquipmentMenu_00", "N_Arrow_01", Rule::Right),
    // (the System page's controls sheet, right of the centre: kept whole)
    ("PaSystemMenu_00", "Pa_SystemController_00", Rule::Keep),
    // (the item quick select's carousel: its items scroll through the whole canvas, kept together)
    ("PaShortCutSlideList_00", "N_SlideList_00", Rule::KeepWide),
    // (an illustrated board, kept whole; a backdrop to the screen's width)
    ("ImportantMenu_01", "W_Window_00", Rule::Keep),
    ("ChallengeMenu_01", "P_TapestryMask_00", Rule::Widen),
    // (the Threads of Time and Map pages slide 20 to 80 units as they change: planned at rest)
    ("ChallengeMenu_01", "N_In_00", Rule::Slide),
    ("MapMenu_00", "N_MenuIn_00", Rule::Slide),
    ("MapMenu_00", "N_InChallenge_00", Rule::Slide),
    ("MapMenu_00", "T_MapTitle_00", Rule::KeepTab),
    ("MapMenu_00", "P_PicField_00", Rule::KeepTab),
    ("MapMenu_00", "N_Field_01", Rule::KeepTab),
    ("MapMenu_00", "Pa_Guide_01", Rule::KeepTab),
    // (the dungeon map page's floor list and its key, compass and map icons: beside the map, as the title is)
    ("MapMenu_00", "N_FloorTab_00", Rule::KeepTab),
    ("MapMenu_00", "N_ItemIcon_00", Rule::KeepTab),
    // (the map's icons, placed by code over the map, and the world map: kept whole with the map under them. On the
    // minimap the icons' group moves out with it; at the canvas's origin it tells the map page)
    ("MapMenu_00", "N_MapIcon_00", Rule::KeepOrigin),
    ("MapMenu_00", "Pa_MapIcon_00", Rule::Keep),
    ("MapMenu_00", "Pa_WorldMap_00", Rule::Keep),
    ("Location_00", "P_DecoFrameLT_00", Rule::TitleFrameLeft),
    ("Location_00", "P_DecoFrameLTSh_00", Rule::TitleFrameLeft),
    ("Location_00", "P_DecoFrameRT_00", Rule::TitleFrameRight),
    ("Location_00", "P_DecoFrameRTSh_00", Rule::TitleFrameRight),
    ("Location_00", "P_DecoFrameLB_00", Rule::TitleFrameLeft),
    ("Location_00", "P_DecoFrameLBSh_00", Rule::TitleFrameLeft),
    ("Location_00", "P_DecoFrameRB_00", Rule::TitleFrameRight),
    ("Location_00", "P_DecoFrameRBSh_00", Rule::TitleFrameRight),
    // (the text box's choices: their column, at the canvas's right edge)
    ("MessageDialog_00", "N_BtnNum_00", Rule::HeldRight),
];

fn any(n: &impl Names, list: &[&str]) -> bool {
    list.iter().any(|l| n.layout_is(l))
}

impl Class {
    /// A pane's class from its layout's name and its own (`classify`).
    #[must_use]
    pub fn of(n: &impl Names) -> Class {
        let lkind = if any(n, &WORLD_LAYOUTS) {
            LayoutKind::World
        } else if any(n, &PAGE_LAYOUTS) {
            LayoutKind::Page
        } else if any(n, &CANVAS_LAYOUTS) {
            LayoutKind::Canvas
        } else if any(n, &WHOLE_LAYOUTS) {
            LayoutKind::Whole
        } else if any(n, &HELD_LAYOUTS) {
            LayoutKind::Held
        } else {
            LayoutKind::Plain
        };
        let map_layout = n.layout_is("MapMenu_00");
        let action_layout = n.layout_is("DoCommand_00");
        let custom_group = if n.layout_is("PlayerStatus_00") {
            if n.pane_is("Pa_HeartGauge_00") || n.pane_is("Pa_MpGauge_00") {
                Some(Group::Health)
            } else if n.pane_is("Pa_SelectItem_00") {
                Some(Group::Items)
            } else {
                None
            }
        } else if action_layout && n.pane_is("N_PosType_00") {
            Some(Group::Action)
        } else {
            None
        };
        let rule = RULES
            .iter()
            .rev()
            .find(|(layout, pane, _)| n.layout_is(layout) && n.pane_is(pane))
            .map_or(Rule::None, |&(_, _, r)| r);
        Class {
            lkind,
            rule,
            hud: any(n, &HUD_LAYOUTS),
            whole: lkind == LayoutKind::Whole || any(n, &FULL_LAYOUTS),
            overlay: n.layout_is("SystemOverlay_00"),
            map_layout,
            fade: n.layout_is("LoadingFade_00"),
            action_layout,
            custom_group,
            // (the visible map, its markers and frame, the visible map's scissor too; the capture roots are its
            // siblings)
            minimap_group: map_layout && (n.pane_is("N_InOut_00") || n.pane_is("Pa_KeySmall_00")),
            fitted_inside: map_layout && n.pane_is("N_DungeonMap_00"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(layout: &str, pane: &str) -> Class {
        Class::of(&TextNames { layout: Some(layout), pane: Some(pane) })
    }

    #[test]
    fn the_hearts_are_the_huds_moved_left_in_the_health_group() {
        let c = of("PlayerStatus_00", "Pa_HeartGauge_00");
        assert!(c.hud);
        assert_eq!(c.lkind, LayoutKind::Plain);
        assert_eq!(c.rule, Rule::Left);
        assert_eq!(c.custom_group, Some(Group::Health));
        assert_eq!(of("PlayerStatus_00", "Pa_SelectItem_00").custom_group, Some(Group::Items));
        assert_eq!(of("DoCommand_00", "N_PosType_00").custom_group, Some(Group::Action));
        assert_eq!(of("DoCommand_00", "N_PosType_00").rule, Rule::None);
    }

    #[test]
    fn layouts_by_kind() {
        assert_eq!(of("Pointer_00", "x").lkind, LayoutKind::World);
        assert!(of("Pointer_00", "x").hud, "placed from the world, a HUD root still");
        assert_eq!(of("PaItemMenu_00", "x").lkind, LayoutKind::Page);
        assert_eq!(of("PaSystemMenu_00", "x").lkind, LayoutKind::Canvas);
        assert_eq!(of("EventFade_00", "x").lkind, LayoutKind::Whole);
        assert!(of("EventFade_00", "x").whole);
        assert!(of("LoadingFade_00", "x").whole && of("LoadingFade_00", "x").fade);
        assert_eq!(of("MessageDialog_00", "N_BtnNum_00").rule, Rule::HeldRight);
        assert_eq!(of("MessageDialog_00", "x").lkind, LayoutKind::Held);
        assert!(of("SystemOverlay_00", "x").overlay);
        assert_eq!(of("Something_00", "x"), Class::default());
    }

    #[test]
    fn the_map() {
        let c = of("MapMenu_00", "N_InOut_00");
        assert!(c.map_layout && c.minimap_group && c.hud && !c.fitted_inside);
        assert!(of("MapMenu_00", "N_DungeonMap_00").fitted_inside);
        assert!(!of("PauseMenu_00", "N_DungeonMap_00").fitted_inside, "another layout's pane of that name");
        assert_eq!(of("MapMenu_00", "N_MapIcon_00").rule, Rule::KeepOrigin);
        assert_eq!(of("PaItemMenu_00", "N_ItemAll_00").rule, Rule::Left, "by its layout too");
        assert_eq!(of("PaCollectMenu_00", "N_ItemAll_00").rule, Rule::Right);
    }

    #[test]
    fn no_names_no_rule() {
        let c = Class::of(&TextNames { layout: Some("PlusMenu_00"), pane: None });
        assert_eq!(c.rule, Rule::None);
        assert_eq!(Class::of(&TextNames::default()), Class::default());
    }
}
