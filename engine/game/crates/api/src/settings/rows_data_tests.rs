//! The rows' sentences as Claysong's own mods declare them (`hintWhen`, `textWhen`, `lockedWhen`, `hideWhen`,
//! `valueFrom`, `restartWhen` in game/mods/<area>/mod.toml) over the facts ([`super::facts`]): what each row says in
//! each state, as the old renderer rows said it, and that every sentence still has its translation.

use std::collections::HashMap;

use host_sys::settings_connection::{LsCapabilities, LsRendererStatus, LsSize};
use serde_json::{Value as J, json};

use super::NativeUse;
use super::facts::Ctx;
use super::when::{Names, Rule, Val};

/// The area mods whose rows carry data.
const MODS: [&str; 6] = ["graphics", "audio", "controls", "developer", "gameplay", "hdr"];

fn declared() -> HashMap<String, NativeUse> {
    use crate::manifest::{Reader, parse_toml};
    let mut all = HashMap::new();
    for m in MODS {
        let path = format!("{}/../../mods/{m}/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect(m);
        all.extend(man.settings.into_iter().map(|s| (s.id, s.native)));
    }
    all
}

fn t(s: &str) -> J {
    json!({ "key": s, "vars": [] })
}

fn with(key: &str, vars: Vec<J>) -> J {
    json!({ "key": key, "vars": vars })
}

/// A game state: the renderer's status, another setting's values, the row's value.
struct At {
    s: LsRendererStatus,
    caps: Option<LsCapabilities>,
    settings: HashMap<&'static str, i64>,
    gyro: i32,
    laptop: bool,
    missing: bool,
    hint: J,
    dynres: Option<bool>,
}

impl At {
    fn new() -> Self {
        Self {
            s: LsRendererStatus::default(),
            caps: None,
            settings: HashMap::new(),
            gyro: 0,
            laptop: false,
            missing: false,
            hint: J::Null,
            dynres: None,
        }
    }

    fn ctx<R>(&self, value: i64, f: impl FnOnce(&Ctx<'_>) -> R) -> R {
        let get = |k: &str| self.settings.get(k).copied();
        let ctx = Ctx {
            value,
            status: Some(&self.s),
            caps: self.caps.as_ref(),
            laptop: self.laptop,
            dynamic_resolution: self.dynres,
            gyro: self.gyro,
            missing: self.missing,
            hint: self.hint.clone(),
            setting: &get,
            setting_text: &|_| None,
        };
        f(&ctx)
    }

    fn hint(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].hint_when, c))
    }

    fn text(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].text_when, c))
    }

    fn note(&self, d: &HashMap<String, NativeUse>, key: &str, value: i64) -> Option<J> {
        self.ctx(value, |c| Rule::first(&d[key].note_when, c))
    }
}

/// `LsRendererStatus.fg_bits`' and the makers' numbers (`vk_framegen.h`, `vk_dlss.h`).
const STREAMLINE: u8 = 1;
const STREAMLINE_RESTART: u8 = 2;
const UPSCALER_KEEPS_OUT: u8 = 4;
const WAITS_RESTART: u8 = 8;
const AUTO_DLSS: u8 = 32;
const AUTO_NO_FIT: u8 = 64;
const AUTO_SWITCH: u8 = 128;
const BUILT_IN: u8 = 1;
const DLSS: u8 = 2;
const FSR3: u8 = 3;
const DLSS_PAUSED: u8 = 4;

#[test]
fn streamline_names_dlss_fg_and_says_its_restarts_and_its_pacing() {
    let d = declared();
    let mut a = At::new();
    let by = |a: &At, by: i64| a.text(&d, "frame_generation_by", by);
    let by_hint = |a: &At, by: i64, mode: i64| {
        let mut a2 = At { s: a.s.clone(), ..At::new() };
        a2.settings.insert("frame_generation", mode);
        a2.hint(&d, "frame_generation_by", by)
    };
    assert_eq!(by(&a, 0), None, "no Streamline: the choice's own name");
    a.s.fg_bits = STREAMLINE;
    assert_eq!(by(&a, 0), Some(t("DLSS FG (Streamline)")));
    assert_eq!(by(&a, 1), None, "Built-in FG");
    a.s.fg_unavailable = 2;
    assert_eq!(by(&a, 0), None, "DLSS FG not offered");
    a.s.fg_unavailable = 0;
    a.s.fg_bits = STREAMLINE_RESTART;
    assert!(
        by_hint(&a, 1, 2).is_some_and(|h| h["key"].as_str().unwrap().starts_with("After a restart, NVIDIA Streamline"))
    );
    a.s.fg_bits = STREAMLINE | STREAMLINE_RESTART;
    assert!(by_hint(&a, 0, 0).is_some_and(|h| h["key"].as_str().unwrap().starts_with("NVIDIA Streamline runs until")));
    a.s.fg_maker = DLSS;
    a.s.fg_bits = STREAMLINE;
    assert!(by_hint(&a, 0, 2).is_some_and(|h| h["key"].as_str().unwrap().ends_with("and shown at even times.")));
    a.s.fg_bits = UPSCALER_KEEPS_OUT;
    assert!(
        by_hint(&a, 0, 2).is_some_and(|h| h["key"].as_str().unwrap().starts_with("With this Upscaler NVIDIA's NGX"))
    );
    a.s.fg_bits = 0;
    assert_eq!(by_hint(&a, 0, 2), None, "NGX's DLSS FG: the choice's own line");
}

#[test]
fn a_change_that_waits_for_a_restart_reads_as_what_runs() {
    let d = declared();
    let mut a = At::new();
    a.s.fg_maker = BUILT_IN;
    a.s.fg_bits = WAITS_RESTART;
    a.s.fg_running = 2;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), None, "Auto chosen, 2x still running");
    a.s.fg_skip = 5;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not DLSS FG now");
    assert_eq!(now["key"], "Not DLSS FG now: %s");
    assert!(now["vars"][0]["key"].as_str().unwrap().starts_with("No picture from a temporal Upscaler"));
    a.s.fg_running = 0;
    a.settings.insert("frame_generation", 2);
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "Off chosen, nothing running yet");
    a.s.fg_bits = 0;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (Built-in FG)")), "no restart waiting: the row's value");
}

#[test]
fn the_renderer_says_the_frame_generation_rows_restarts() {
    let d = declared();
    let restarts = |bits: u8| {
        let mut a = At::new();
        a.s.fg_bits = bits;
        ["frame_generation", "frame_generation_by"]
            .into_iter()
            .filter(|k| a.ctx(0, |c| d[*k].restart_when.as_ref().is_some_and(|e| e.eval(c).truth())))
            .collect::<Vec<_>>()
    };
    assert!(restarts(0).is_empty());
    assert_eq!(restarts(WAITS_RESTART), ["frame_generation"]);
    assert_eq!(restarts(WAITS_RESTART | STREAMLINE_RESTART | STREAMLINE), ["frame_generation", "frame_generation_by"]);
    assert_eq!(d["frame_generation_by"].restart_label.as_deref(), Some("Frame generation (Streamline)"));
}

/// `LsRendererStatus.fg_bits`' `LS_FG_THROUGH_RESTART`, and `fg_through`'s `ThroughRow` (`gpu/vk/dlssg_rules.h`).
const THROUGH_RESTART: u8 = 16;
const THROUGH_HIDDEN: u8 = 0;
const THROUGH_SWITCH: u8 = 1;
const THROUGH_AUTO: u8 = 2;
const THROUGH_UPSCALER: u8 = 3;
const THROUGH_CHOICE: u8 = 4;

#[test]
fn dlss_fg_through_follows_the_renderers_row_state() {
    let d = declared();
    let mut a = At::new();
    let hidden = |a: &At| a.ctx(0, |c| d["dlss_fg_through"].hide_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    let locked = |a: &At| a.ctx(0, |c| Rule::first(&d["dlss_fg_through"].locked_when, c));
    let key = |h: Option<J>| h.and_then(|h| h["key"].as_str().map(str::to_owned)).unwrap_or_default();
    let restarts = |a: &At| a.ctx(0, |c| d["dlss_fg_through"].restart_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    a.s.fg_through = THROUGH_HIDDEN;
    assert!(hidden(&a), "nothing to choose: hidden");
    a.s.fg_through = THROUGH_CHOICE;
    assert!(!hidden(&a) && locked(&a).is_none(), "the player's choice");
    assert_eq!(a.hint(&d, "dlss_fg_through", 0), None, "the choice's own line");
    assert_eq!(a.text(&d, "dlss_fg_through", 0), None, "the choice's own name");
    a.s.fg_bits = THROUGH_RESTART;
    assert!(restarts(&a), "its own restart");
    assert!(key(a.hint(&d, "dlss_fg_through", 1)).starts_with("After a restart, NVIDIA's NGX"));
    assert!(key(a.hint(&d, "dlss_fg_through", 0)).starts_with("After a restart, NVIDIA Streamline"));
    a.s.fg_bits = STREAMLINE_RESTART;
    assert!(!restarts(&a), "the Frame generation by row's restart is that row's");
    assert!(
        key(a.hint(&d, "dlss_fg_through", 0)).starts_with("After a restart, NVIDIA Streamline"),
        "but said here too"
    );
    a.s.fg_bits = 0;
    a.s.fg_unavailable = 3;
    assert!(key(a.hint(&d, "dlss_fg_through", 1)).starts_with("DLSS FG is unavailable through NGX"));
    a.s.fg_unavailable = 0;
    a.s.fg_through = THROUGH_SWITCH;
    assert_eq!(a.text(&d, "dlss_fg_through", 0), Some(t("NGX")), "RX_VK_DLSSG=0: NGX whatever is saved");
    assert_eq!(key(locked(&a)), "%s is set: it chooses for this run.");
    a.s.fg_through = THROUGH_AUTO;
    assert!(key(locked(&a)).starts_with("NVIDIA Streamline makes a Fixed multiplier's frames only"));
    a.s.fg_through = THROUGH_UPSCALER;
    assert!(key(locked(&a)).starts_with("With this Upscaler NVIDIA's NGX"));
    assert_eq!(locked(&a), a.hint(&d, "dlss_fg_through", 0), "the lock's reason is its line");
}

#[test]
fn reflex_under_streamline_says_it_is_kept_on_and_its_limit_while_frames_are_made() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "nvidia_reflex", 0), None, "no Streamline: the choice's own");
    a.s.fg_bits = STREAMLINE;
    assert_eq!(a.hint(&d, "nvidia_reflex", 0), Some(t("NVIDIA Streamline keeps Reflex on: Off is On here.")));
    a.s.fg_maker = DLSS;
    let boost = a.hint(&d, "nvidia_reflex", 2).expect("On + Boost");
    let k = boost["key"].as_str().unwrap();
    assert!(k.starts_with("Through NVIDIA Streamline, the GPU's clocks kept up.") && k.contains("116 FPS at 120 Hz"));
}

#[test]
fn hdr_says_why_the_picture_stays_sdr() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "hdr", 1), None, "HDR runs");
    a.s.hdr_sdr_why = 2;
    assert_eq!(a.hint(&d, "hdr", 0), None, "HDR is off");
    assert_eq!(
        a.hint(&d, "hdr", 1),
        Some(t("The picture stays SDR: HDR is off for this display in Windows' display settings."))
    );
    a.s.hdr_sdr_why = 9;
    assert!(
        a.hint(&d, "hdr", 2).unwrap()["key"].as_str().unwrap().starts_with("The picture stays SDR: the display offers")
    );
}

#[test]
fn framegen_auto_names_its_maker_and_by_says_why_dlss_fg_cannot_run_or_is_paused() {
    let d = declared();
    let mut a = At::new();
    a.s.fg_maker = FSR3;
    a.settings.insert("frame_generation", 1);
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (FSR 3.1 FG)")));
    a.settings.insert("frame_generation", 2);
    assert_eq!(a.text(&d, "frame_generation", 2), None, "Fixed");
    a.s.fg_maker = DLSS;
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "DLSS FG makes them");
    a.s.fg_maker = DLSS_PAUSED;
    assert!(a.hint(&d, "frame_generation_by", 0).unwrap()["key"].as_str().unwrap().starts_with("DLSS FG paused"));
    a.s.fg_maker = FSR3;
    a.s.fg_skip = 4;
    a.s.fg_most = 3;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert_eq!(now["key"], "Not DLSS FG now: %s");
    assert_eq!(now["vars"][0]["vars"][0], json!(3));
    a.settings.insert("frame_generation", 1);
    // (Auto is the renderer's own: its 2x past the display, or the switch; else why DLSS-G made none, as at a fixed one)
    assert_eq!(a.hint(&d, "frame_generation", 1), None);
    a.s.fg_bits = AUTO_NO_FIT;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert!(now["vars"][0]["key"].as_str().unwrap().starts_with("Its 2x is more frames than this display shows"));
    a.s.fg_bits = AUTO_SWITCH;
    let now = a.hint(&d, "frame_generation_by", 0).expect("not now");
    assert!(now["vars"][0]["key"].as_str().unwrap().ends_with("(RX_VK_FG_AUTO_DLSS=0)."));
    a.s.fg_bits = AUTO_DLSS;
    assert_eq!(a.hint(&d, "frame_generation_by", 0).expect("not now")["vars"][0]["vars"][0], json!(3));
    // (Auto by DLSS FG)
    a.s.fg_maker = DLSS;
    assert_eq!(a.text(&d, "frame_generation", 1), Some(t("Auto (DLSS FG)")));
    assert!(a.hint(&d, "frame_generation", 1).unwrap()["key"].as_str().unwrap().starts_with("NVIDIA DLSS Frame Gen"));
    assert_eq!(a.hint(&d, "frame_generation", 0), None, "another choice than Auto");
    assert_eq!(a.hint(&d, "frame_generation_by", 0), None, "DLSS FG makes them");
    a.s.fg_maker = FSR3;
    a.s.fg_bits = 0;
    a.settings.insert("frame_generation", 2);
    a.s.fg_unavailable = 2;
    a.s.dlss_why = 3;
    let off = a.hint(&d, "frame_generation_by", 0).expect("cannot");
    assert_eq!(off, with("DLSS FG cannot run: %s", vec![t("DLSS and DLAA: need an NVIDIA RTX GPU.")]));
    a.s.dlss_why = 7;
    let off = a.hint(&d, "frame_generation_by", 0).expect("cannot");
    let start = "DLSS and DLAA: NVIDIA's NGX could not start DLSS (the log says why).";
    assert_eq!(off, with("DLSS FG cannot run: %s", vec![t(start)]));
    assert_eq!(a.hint(&d, "frame_generation_by", 1), None, "Built-in FG chosen");
    a.s.fg_unavailable = 1;
    assert_eq!(
        a.hint(&d, "frame_generation_by", 2).unwrap()["vars"][0],
        t("DLSS Frame Generation is turned off for this run (RX_VK_DLSS_FG=0).")
    );
    a.s.fg_unavailable = 0x80;
    assert_eq!(
        a.hint(&d, "frame_generation_by", 1),
        Some(with("%s is set: it chooses for this run.", vec![json!("RX_VK_DLSS_FG=1")]))
    );
}

#[test]
fn dynamic_resolution_says_nothing_before_the_start() {
    let d = declared();
    let a = At::new();
    assert_eq!((a.text(&d, "dynamic_resolution", 1), a.hint(&d, "dynamic_resolution", 1)), (None, None));
    let a = At { dynres: Some(true), ..At::new() };
    assert_eq!(a.text(&d, "dynamic_resolution", 1), Some(t("On")));
    assert!(a.hint(&d, "dynamic_resolution", 0).is_some_and(|h| h["key"].as_str().unwrap().starts_with("Fixed")));
}

#[test]
fn the_nfc_scan_and_the_weak_laptop_say_what_they_did() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(a.hint(&d, "scan_tag", 0), None);
    a.s.nfc_scan = 3;
    assert_eq!(
        a.hint(&d, "scan_tag", 0),
        Some(t("No tag was found in ten seconds. Hold it flat on the controller's logo and scan again."))
    );
    a.s.nfc_scan = 2;
    a.s.nfc_scan_name[..5].copy_from_slice(b"Steed");
    let saved = a.hint(&d, "scan_tag", 0).expect("saved");
    assert!(saved["key"].as_str().unwrap().starts_with("Saved as \"%s\""));
    assert_eq!(saved["vars"][0], json!("Steed"));
    assert_eq!(a.text(&d, "weak_laptop", 0), None);
    a.laptop = true;
    assert_eq!(a.text(&d, "weak_laptop", 0), Some(t("Applied")));
}

#[test]
fn the_games_upscaler_says_why_xess_is_not_offered() {
    let d = declared();
    let mut a = At::new();
    let own = t("The game's own network.");
    a.hint = own.clone();
    a.caps = Some(LsCapabilities::default());
    assert_eq!(a.hint(&d, "dlss", 0), Some(own.clone()), "every one offered");
    let xess = b"Intel XeSS: off for this run (RX_VK_XESS=0).";
    a.caps.as_mut().unwrap().upscaler_why[2][..xess.len()].copy_from_slice(xess);
    assert_eq!(
        a.hint(&d, "dlss", 0),
        Some(with("%s %s", vec![own, t("Intel XeSS: off for this run (RX_VK_XESS=0).")]))
    );
    assert_eq!(a.hint(&d, "dlss", 1), None, "another upscaler: its own line");
}

#[test]
fn the_rows_lines_by_value_are_the_old_renderers() {
    let d = declared();
    let mut a = At::new();
    assert_eq!(
        a.hint(&d, "frame_pacing", 0),
        Some(t("As soon as it is ready. Frame generation's fixed multipliers show each frame at its own time."))
    );
    assert_eq!(a.hint(&d, "invert_mouse_vertical", 0), None, "no line Off");
    a.settings.insert("dlss", 2);
    assert_eq!(
        a.hint(&d, "sharpness", 40),
        Some(t("DLSS and DLAA look softer than the game's own upscaler: around 80% suits them."))
    );
    a.settings.insert("dlss", 0);
    assert_eq!(a.hint(&d, "sharpness", 0), Some(t("Off: the picture as it is.")));
    assert_eq!(a.hint(&d, "sharpness", 30), None);
    let mult4 = a.hint(&d, "frame_generation_multiplier", 4).unwrap();
    assert_eq!(mult4["key"], "%s\n%s");
    assert_eq!(mult4["vars"][0], with("%d generated frames between each real frame.", vec![json!(3)]));
    assert_eq!(mult4["vars"][1], json!("[Real]  +  +  +  [Real]"));
    a.s.fg_maker = FSR3;
    let mult2 = a.hint(&d, "frame_generation_multiplier", 2).unwrap();
    assert_eq!(mult2["key"], "%s\n%s");
    assert_eq!(mult2["vars"][0], t("1 generated frame between each real frame (AMD FSR 3.1)."));
    assert_eq!(mult2["vars"][1], json!("[Real]  +  [Real]"));
    a.settings.insert("dlss", 3);
    assert_eq!(
        a.hint(&d, "resolution", 3),
        Some(t("FSR's Quality mode, 1.5x: the sharpest of AMD's upscaling modes."))
    );
    assert_eq!(a.hint(&d, "resolution", 7), None, "42% is no FSR step");
    a.settings.insert("dlss", 6);
    assert_eq!(
        a.hint(&d, "resolution", 2),
        Some(t("A steady size, stretched to the output: lower is faster, and blurrier."))
    );
    a.settings.insert("microphone", 1);
    a.s.mic_state = 1;
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Stop test")));
    a.settings.insert("microphone", 0);
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Microphone Off")));
    a.caps = Some(LsCapabilities::default());
    assert_eq!(a.text(&d, "test_microphone", 0), Some(t("Unavailable")), "no microphone here");
}

#[test]
fn a_list_choices_line_compares_it() {
    use super::facts::{aspect_compare, output_compare};
    let d = declared();
    struct V(i64, i64);
    impl Names for V {
        fn get(&self, k: &str) -> Option<Val> {
            Some(Val::Int(if k == "value" { self.0 } else { self.1 }))
        }
    }
    let shape = |s: &str, own: bool| Rule::first(&d["ultrawide"].hint_when, &V(2, aspect_compare(s, own)));
    assert_eq!(
        shape("21:9", false),
        Some(t("Wider than 16:9: the camera sees more at the sides. The HUD and menus keep the middle 16:9."))
    );
    assert!(shape("4:3", false).unwrap()["key"].as_str().unwrap().starts_with("Narrower than 16:9"));
    assert!(shape("32:9", true).unwrap()["key"].as_str().unwrap().starts_with("Your monitor's own shape"));
    assert_eq!(shape("", false), None);
    let size = |z: &LsSize, n: Option<&LsSize>| Rule::first(&d["output_res"].hint_when, &V(1, output_compare(z, n)));
    let native = LsSize { w: 2560, h: 1440, native: 1, ..LsSize::default() };
    assert!(size(&native, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Your screen's own size"));
    let big = LsSize { w: 3840, h: 2160, ..LsSize::default() };
    assert!(size(&big, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Larger than your screen"));
    let small = LsSize { w: 1280, h: 720, ..LsSize::default() };
    assert!(size(&small, Some(&native)).unwrap()["key"].as_str().unwrap().starts_with("Smaller than your screen"));
    assert_eq!(size(&small, None), None);
    let custom = LsSize { w: 3000, h: 1500, custom: 1, ..Default::default() };
    assert_eq!(size(&custom, None), Some(t("Your own size, from Custom output size below.")));
}

#[test]
fn the_rows_state_the_game_is_given_words_them() {
    let d = declared();
    let mut a = At::new();
    a.gyro = 2;
    assert_eq!(a.text(&d, "motion_controls", 1), Some(t("On (gyro found)")));
    a.gyro = 1;
    assert_eq!(a.text(&d, "motion_controls", 0), Some(t("Off (no gyro on this pad)")));
    a.gyro = -1;
    assert_eq!(a.text(&d, "motion_controls", 1), None, "not known: the choice's own");
    a.s.row_bits = 1 << 5;
    assert_eq!(a.text(&d, "dlss_model", 0), Some(t("CNN (E)")));
    assert!(a.hint(&d, "dlss_model", 0).is_some(), "the CNN line on a small card");
    assert_eq!(a.text(&d, "dlss_model", 1), None);
    a.s.dlss_env_preset = b'0';
    assert_eq!(a.text(&d, "dlss_model", 2), Some(t("NVIDIA default (RX_VK_DLSS_PRESET)")));
    a.s.dlss_env_preset = b'K';
    assert_eq!(a.text(&d, "dlss_model", 2), Some(with("Preset %c (RX_VK_DLSS_PRESET)", vec![json!("K")])));
    assert_eq!(a.text(&d, "pad_speaker_sync", -30), Some(with("TV waits %d ms", vec![json!(30)])));
    assert_eq!(a.text(&d, "pad_speaker_sync", 0), Some(with("%d ms", vec![json!(0)])));
    assert_eq!(a.text(&d, "pad_speaker_sync", 40), Some(with("Controller waits %d ms", vec![json!(40)])));
    assert_eq!(a.text(&d, "dlss5_skin", 74), Some(with("%d.%02d", vec![json!(0), json!(74)])));
    assert_eq!(a.text(&d, "dlss5_skin", -2), Some(t("Follows local structure")));
    a.s.vibration = 3;
    assert_eq!(a.text(&d, "test_vibration", 0), Some(t("HD rumble")));
    a.s.vibration = 15;
    assert_eq!((a.text(&d, "test_vibration", 0), a.hint(&d, "test_vibration", 0)), (Some(t("Motors")), Some(t(""))));
    a.s.pipeline_list = 3;
    assert_eq!(a.text(&d, "save_pipeline_list", 0), Some(t("Not saved")));
    a.missing = true;
    assert_eq!(a.hint(&d, "microphone", 3), Some(t("Not plugged in: Default stands in until it is back.")));
    a.s.row_bits = 1 << 3;
    assert_eq!(a.text(&d, "output_device", 0), Some(t("Overridden by HOS_AUDIO_DEVICE")));
}

#[test]
fn dlss5s_rows_hide_lock_and_show_their_preset_from_the_data() {
    let d = declared();
    let mut a = At::new();
    let hidden = |a: &At, k: &str| a.ctx(0, |c| d[k].hide_when.as_ref().is_some_and(|e| e.eval(c).truth()));
    for (dlss, hide) in [(0, true), (1, false), (5, false), (6, true), (7, true)] {
        a.settings.insert("dlss", dlss);
        assert_eq!(hidden(&a, "dlss5_preset"), hide, "Upscaler {dlss}");
        assert_eq!(hidden(&a, "dlss5_skin"), hide);
    }
    let preset = a.ctx(0, |c| c.get(d["dlss5_preset"].value_from.as_deref().unwrap()));
    assert_eq!(preset, Some(Val::Int(0)), "every row at Default");
    assert_eq!(
        a.ctx(0, |c| Rule::first(&d["dlss5_preset"].locked_when, c)),
        Some(t("Change a row below to make your Custom set."))
    );
    a.settings.insert("dlss5_detail", 3);
    assert_eq!(a.ctx(0, |c| c.get("dlss5.preset")), Some(Val::Int(1)), "a row moved: Custom");
    assert_eq!(a.ctx(1, |c| Rule::first(&d["dlss5_preset"].text_when, c)), Some(t("Custom")));
    assert!(a.ctx(0, |c| Rule::first(&d["dlss5_intensity"].locked_when, c)).is_none(), "no strengths row: Applied");
    a.settings.insert("dlss5_strengths", 1);
    assert!(a.ctx(0, |c| Rule::first(&d["dlss5_intensity"].locked_when, c)).is_some(), "strengths not Applied");
    a.settings.insert("sim_turf_actor_blades", 150);
    a.settings.insert("sim_turf_actor_reach", 100);
    a.settings.insert("sim_turf_actor_fade_start", 43);
    let p = a.ctx(0, |c| c.get("simTurf.preset"));
    assert_eq!(p, Some(Val::Int(4)));
    assert_eq!(a.ctx(4, |c| Rule::first(&d["sim_turf_actor_preset"].text_when, c)), Some(t("Max")));
}

/// Texts of the rows' data no strings file has yet (English until translated): every other sentence the data says is
/// a key of the menu's strings, so a sentence moved into the data letter for letter keeps its translations.
const UNTRANSLATED: &[&str] = &[
    "%dx%d", // (the Render resolution's 3D size: digits in every language)
    "DLSS FG (Streamline)",
    "NGX", // (the DLSS FG through row's value under RX_VK_DLSSG=0: NVIDIA's name, as its option)
    "CNN (E)",
    "Preset %c (RX_VK_DLSS_PRESET)",
    "%d.%02d",
];

#[test]
fn every_sentence_still_has_its_translation() {
    fn texts<'a>(o: &'a super::when::Out, out: &mut Vec<&'a str>) {
        o.texts(out);
    }
    let d = declared();
    let path = format!("{}/../../mods/menu/strings/de.json", env!("CARGO_MANIFEST_DIR"));
    let de: serde_json::Map<String, J> = serde_json::from_slice(&std::fs::read(path).expect("de.json")).expect("json");
    let mut said = Vec::new();
    for n in d.values() {
        for r in n.hint_when.iter().chain(&n.text_when).chain(&n.locked_when).chain(&n.note_when) {
            texts(&r.out, &mut said);
        }
    }
    let missing: Vec<&str> =
        said.iter().copied().filter(|s| !s.is_empty() && !de.contains_key(*s) && !UNTRANSLATED.contains(s)).collect();
    assert!(missing.is_empty(), "no translation, and not on UNTRANSLATED: {missing:#?}");
    let gone: Vec<&&str> = UNTRANSLATED.iter().filter(|u| !said.contains(u) || de.contains_key(**u)).collect();
    assert!(gone.is_empty(), "off UNTRANSLATED (said no more, or translated now): {gone:?}");
}

/// The Render resolution row's notes: each share's 3D size as the renderer gives it (`LsRendererStatus.render_size`,
/// `gpu/vk/upscaler_rows.h` render_size, checked by `tests/test_upscaler_rows.cpp`), none at Auto.
#[test]
fn render_resolution_says_each_shares_size() {
    let d = declared();
    let mut a = At::new();
    // (a 3840x2160 16:9 output under the game's own network, as gpu/vk/vk_menu.cpp menu_renderer_status fills it)
    for (v, p) in [(1, 12), (2, 9), (3, 8), (4, 6), (5, 7), (6, 4), (7, 5), (8, 10), (9, 11)] {
        a.s.render_size[v] = [u16::try_from((3840 * p + 11) / 12).unwrap(), u16::try_from(2160 * p / 12).unwrap()];
    }
    assert_eq!(a.note(&d, "resolution", 4), Some(with("%dx%d", vec![json!(1920), json!(1080)])), "4K 16:9 at 50%");
    assert_eq!(a.note(&d, "resolution", 1), Some(with("%dx%d", vec![json!(3840), json!(2160)])), "100%");
    assert_eq!(a.note(&d, "resolution", 0), None, "Auto: its size moves as it runs");
    assert_eq!(a.note(&d, "resolution", 10), None, "past the row");
}

/// Frame generation by shows only while Frame generation makes frames (its `shownIf`).
#[test]
fn frame_generation_by_hides_with_frame_generation_off() {
    use crate::manifest::{Reader, parse_toml};
    let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
    let man = parse_toml(&std::fs::read(path).expect("mod.toml"), Reader::System).expect("graphics");
    let by = man.settings.iter().find(|s| s.id == "frame_generation_by").expect("frame_generation_by");
    assert_eq!(by.shown_if.as_deref(), Some("frame_generation"));
}

#[test]
fn framegen_rows_wire_live_ux_and_display_hz_hints() {
    let d = declared();
    assert_eq!(d["frame_rate_cap"].first, -2, "frame_rate_cap choice index 2 (default 60 FPS) is INI 0");

    let mut a = At::new();
    a.caps = Some(LsCapabilities { refresh_mhz: 120_000, ..LsCapabilities::default() });
    a.settings.insert("frame_generation", 1); // Auto
    a.settings.insert("frame_generation_target", 0); // Display Hz (120)
    a.settings.insert("frame_generation_multiplier", 2);
    a.settings.insert("frame_rate_cap", 0); // default 60 FPS (choice index 2 + first -2 = 0)

    assert_eq!(a.text(&d, "frame_generation_target", 0), Some(with("%s (%d)", vec![t("Display Hz"), json!(120)])));
    let expected_60_to_120 = with(
        "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
        vec![json!(60), json!(120), json!(2), json!(2), json!(60)],
    );
    assert_eq!(a.hint(&d, "frame_generation", 1), Some(expected_60_to_120.clone()));
    assert_eq!(a.hint(&d, "frame_generation_target", 0), Some(expected_60_to_120.clone()));
    assert_eq!(a.hint(&d, "frame_rate_cap", 0), Some(expected_60_to_120));

    // Uneven ratio (45 FPS = choice 0 + first -2 = -2 -> 120 Hz) warns with divisors "30, 40, 60".
    a.settings.insert("frame_rate_cap", -2);
    let expected_warn = with(
        "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
        vec![json!(45), json!(120), json!(120), json!("30, 40, 60")],
    );
    assert_eq!(a.hint(&d, "frame_generation", 1), Some(expected_warn.clone()));
    assert_eq!(a.hint(&d, "frame_rate_cap", -2), Some(expected_warn));

    // Frame generation Off + handheld: capHint shows handheld callout, frame_generation keeps its own hint.
    a.settings.insert("frame_generation", 0);
    a.caps = Some(LsCapabilities { refresh_mhz: 90_000, ..LsCapabilities::default() });
    a.s.row_bits = host_sys::settings_connection::ROW_HANDHELD;
    assert_eq!(a.hint(&d, "frame_generation", 0), None);
    assert_eq!(
        a.hint(&d, "frame_rate_cap", 0),
        Some(t("> 90 Hz handheld: 30, 45, or 90 FPS divides evenly for smooth pacing."))
    );
}
