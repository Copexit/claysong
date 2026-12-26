//! `claysong/mods-host`: the Mods tab's data and edits, for the system mod that draws the tab (`system/mods-tab`,
//! TypeScript), over the loader's tab ([`crate::loader::TabSnapshot`], its edits) through the host part
//! [`ModsTabHost`] that `longshot-game` gives. Data only: the mod draws everything. Its permission, `mods.host`, is a
//! system mod's alone.
//!
//! An edit is queued for the loader and its Promise settles at once (the engine hands it to the mod at the next
//! acquire phase); the loader makes it at that phase, and the next snapshot shows it. While the tab is read-only
//! (`state().channel` false: a Safe start, no loader) an edit rejects with `ModsHostError` `read_only`. `restartToApply`
//! is always posted. `profileChanged` and `stateChanged` fire at the acquire phase, to `mods.host`'s holders alone.
//!
//! (The modtool's Get mods adds `search`, `details`, `installed`, `install`, `update`, `remove`, `requestTrust` and the
//! `progress` and `done` events to this module later.)

use std::sync::Arc;

use game_sites::MainThread;
use serde_json::{Value as J, json};

use crate::bindings::{ModsHostApi, ModsHostProfileChanged, ModsHostStateChanged, Permission};
use crate::call::{CallCx, Promise};
use crate::error::{ApiError, ApiResult};
use crate::loader::{ACCEPT_ELSEWHERE, Edit, PageStatus, TabRow, TabSnapshot};
use crate::manifest::SettingType;
use crate::perms::{PermissionRow, PromptKind};
use crate::script::ScriptHost;
use crate::services::host::{CheatLine, ModsTabHost};
use crate::services::shared::{ArgKind, HudPlace, REGION_NAMES};
use crate::settings::SettingRow;
use crate::value::{Json, ToValue, Value};

use super::Services;

/// Mods one `setMods` switches, at most.
pub const SET_MODS_MAX: usize = 256;
/// What the tab says when this start is a Safe start: it is read-only.
pub const SAFE_START_WHY: &str = "Started without mods (safe start)";
/// What it says before the loader is there.
pub const CLOSED_WHY: &str = "The Mods tab is not ready: the game has no list of mods yet.";

/// What the service remembers between frames: the snapshot and the channel last told.
#[derive(Default)]
pub(crate) struct ModsHostService {
    seen: Option<Arc<TabSnapshot>>,
    changed: u64,
    rebuild: Vec<String>,
    channel: Option<bool>,
    /// The last `tab()` answer and what it was made from: asked again with nothing changed, it is given again (the
    /// Mods tab reads it on every change of the list, and making it is the most a frame of the tab's script costs).
    tab: Option<TabMemo>,
}

/// A `tab()` answer and what it was made from.
pub(crate) struct TabMemo {
    snap: Arc<TabSnapshot>,
    builder: bool,
    safe_start: u8,
    cheats: Vec<CheatLine>,
    /// The tab without its pages' screen effects, and each mod's page's id (none: no page).
    base: J,
    pages: Vec<Option<String>>,
    effects: Vec<Vec<J>>,
    out: Json,
}

/// A page's status by its name.
#[must_use]
pub fn status_name(s: PageStatus) -> &'static str {
    match s {
        PageStatus::Off => "off",
        PageStatus::Starting => "starting",
        PageStatus::Running => "running",
        PageStatus::Waiting => "waiting",
        PageStatus::Stopped => "stopped",
        PageStatus::Failed => "failed",
        PageStatus::NotLoaded => "notLoaded",
        PageStatus::Cannot => "cannot",
        PageStatus::Files => "files",
    }
}

/// A setting's row as the mod reads it.
#[must_use]
pub fn setting_json(r: &SettingRow) -> J {
    let s = &r.spec;
    let value: J = serde_json::from_str(&r.value).unwrap_or(J::Null);
    let (ty, options, min, max, step, unit, max_length, secret) = match &s.kind {
        SettingType::Toggle => ("toggle", Vec::new(), None, None, None, None, None, false),
        SettingType::Choice { options } => ("choice", options.clone(), None, None, None, None, None, false),
        SettingType::Slider { min, max, step, unit } => {
            ("slider", Vec::new(), Some(*min), Some(*max), Some(*step), unit.clone(), None, false)
        }
        SettingType::Number { min, max, step, unit } => {
            ("number", Vec::new(), *min, *max, Some(*step), unit.clone(), None, false)
        }
        SettingType::Text { max_length, secret } => {
            ("text", Vec::new(), None, None, None, None, Some(*max_length), *secret)
        }
        SettingType::Color => ("color", Vec::new(), None, None, None, None, None, false),
        SettingType::Keybind => ("keybind", Vec::new(), None, None, None, None, None, false),
        SettingType::Button => ("button", Vec::new(), None, None, None, None, None, false),
        SettingType::Binding { .. } => ("binding", Vec::new(), None, None, None, None, None, false),
    };
    // (a secret's value never leaves: the page shows it empty)
    let value = if secret { J::String(String::new()) } else { value };
    json!({
        "id": s.id, "label": s.label, "help": s.help, "type": ty, "options": options, "min": min, "max": max,
        "step": step, "unit": unit, "maxLength": max_length, "secret": secret, "value": value,
        "isDefault": r.is_default, "editable": r.editable,
    })
}

fn permission_json(p: &PermissionRow) -> J {
    json!({ "name": p.name, "told": p.told, "risk": p.risk, "optional": p.optional, "granted": p.granted,
        "switchable": p.switchable, "names": p.names })
}

/// A row of the list as the mod reads it.
#[must_use]
pub fn row_json(r: &TabRow) -> J {
    let page = r.page.as_ref().map(|p| {
        json!({
            "id": p.id, "name": p.name, "version": p.version, "author": p.author, "state": p.state,
            "status": status_name(p.status), "live": p.live, "canRestart": p.can_restart,
            "settings": p.settings.iter().map(setting_json).collect::<Vec<_>>(),
            "debugKey": p.debug_key.as_ref().map(setting_json),
            "permissions": p.permissions.iter().map(permission_json).collect::<Vec<_>>(),
            "changes": p.changes,
        })
    });
    json!({
        "id": r.id, "detail": r.detail, "note": r.note, "listNoted": r.list_noted, "folder": r.folder, "enabled": r.enabled, "live": r.live, "system": r.system,
        "required": r.required, "asks": r.asks, "warning": r.warning,
        "acceptElsewhere": r.warning.ends_with(ACCEPT_ELSEWHERE), "build": r.build, "dependents": r.dependents,
        "modules": r.modules, "cheatsFolder": r.cheats_folder, "page": page,
    })
}

/// A HUD place by its name: `own`, a region's, `hidden`.
#[must_use]
pub fn place_name(p: HudPlace) -> &'static str {
    if p.hidden { "hidden" } else { p.region.and_then(|r| REGION_NAMES.get(usize::from(r)).copied()).unwrap_or("own") }
}

/// The place of a name [`place_name`] gives.
#[must_use]
pub fn place_of(name: &str) -> Option<HudPlace> {
    match name {
        "own" => Some(HudPlace { region: None, hidden: false }),
        "hidden" => Some(HudPlace { region: None, hidden: true }),
        r => REGION_NAMES
            .iter()
            .position(|n| *n == r)
            .and_then(|i| u8::try_from(i).ok())
            .map(|i| HudPlace { region: Some(i), hidden: false }),
    }
}

fn cheat_json(i: usize, c: &CheatLine) -> J {
    let kind = match c.kind {
        0 => "heading",
        1 => "data",
        2 => "master",
        _ => "unsupported",
    };
    json!({ "index": i, "name": c.name, "folder": c.folder, "note": c.note, "kind": kind, "on": c.on })
}

/// The whole tab as the mod reads it.
#[must_use]
pub fn tab_json(s: &TabSnapshot, builder: bool, safe_start: u8, sandbox: &str, cheats: &[CheatLine]) -> J {
    let keybinds: Vec<J> = s
        .shared
        .keybinds
        .iter()
        .map(|k| {
            json!({ "modId": k.mod_id, "action": k.action, "label": k.label, "key": k.key, "pad": k.pad,
                "setting": k.setting, "clashes": k.clashes })
        })
        .collect();
    let commands: Vec<J> = s
        .shared
        .commands
        .iter()
        .map(|c| {
            let args: Vec<J> = c
                .args
                .iter()
                .map(|a| {
                    let (kind, options, min, max, step) = match &a.kind {
                        ArgKind::Toggle => ("toggle", Vec::new(), None, None, None),
                        ArgKind::Choice(o) => ("choice", o.clone(), None, None, None),
                        ArgKind::Number { min, max, step } => {
                            ("number", Vec::new(), Some(*min), Some(*max), Some(*step))
                        }
                        ArgKind::Text => ("text", Vec::new(), None, None, None),
                    };
                    json!({ "name": a.name, "label": a.label, "kind": kind, "options": options, "min": min,
                        "max": max, "step": step, "default": a.default })
                })
                .collect();
            json!({ "modId": c.mod_id, "id": c.id, "label": c.label, "help": c.help, "args": args })
        })
        .collect();
    let hud: Vec<J> = s
        .shared
        .hud
        .iter()
        .map(|h| json!({ "modId": h.mod_id, "key": h.key, "label": h.label, "place": place_name(h.place) }))
        .collect();
    let mut places = vec!["own"];
    places.extend(REGION_NAMES);
    places.push("hidden");
    let prompt = s.prompt.as_ref().map(|p| {
        let kind = match p.kind {
            PromptKind::Enable => "enable",
            PromptKind::Start => "start",
            PromptKind::Update => "update",
            PromptKind::Request => "request",
        };
        let asked: Vec<J> = p
            .asked
            .iter()
            .map(|a| json!({ "name": a.name, "told": a.told, "risk": a.risk, "names": a.names }))
            .collect();
        json!({ "serial": p.serial, "kind": kind, "modId": p.mod_id, "modName": p.mod_name, "version": p.version,
            "asked": asked })
    });
    json!({
        "mods": s.rows.iter().map(row_json).collect::<Vec<_>>(),
        "changed": s.changed, "rebuild": s.rebuild, "listBad": s.list_bad, "unsaved": s.unsaved,
        "builder": builder, "safeStart": safe_start, "sandbox": sandbox,
        "reload": { "paths": s.reload.paths, "busy": s.reload.busy, "why": s.reload.why },
        "keybinds": keybinds, "commands": commands, "hud": hud, "hudPlaces": places,
        "cheats": cheats.iter().enumerate().map(|(i, c)| cheat_json(i, c)).collect::<Vec<_>>(),
        "prompt": prompt,
    })
}

/// A mod's screen effects as the renderer runs them (`host_sys::settings_connection::effects`), each
/// `{ index, point, on, playerOn, state, gpuMs, why }`; none with no renderer.
#[must_use]
pub fn effects_of(mod_id: &str) -> Vec<J> {
    effects_in(&host_sys::settings_connection::effects(mod_id))
}

/// The screen effects of every page (a mod's manifest id, `None` none), in order.
fn effects_all(pages: &[Option<String>]) -> Vec<Vec<J>> {
    pages.iter().map(|p| p.as_deref().map_or_else(Vec::new, effects_of)).collect()
}

/// The effects the renderer lists, as the tab's JSON.
fn effects_in(list: &[host_sys::settings_connection::LsEffectStatus]) -> Vec<J> {
    list.iter()
        .enumerate()
        .map(|(i, e)| {
            let point = match e.point {
                0 => "beforeUpscale",
                1 => "afterUpscale",
                _ => "beforeHud",
            };
            let state = match e.state {
                1 => "running",
                2 => "stopped",
                3 => "unsupported",
                _ => "waiting",
            };
            json!({ "index": i, "point": point, "on": e.on != 0, "playerOn": e.player_on != 0, "state": state,
                "gpuMs": f64::from(e.gpu_us) / 1000.0, "why": e.why() })
        })
        .collect()
}

/// The ops an open channel takes.
pub const OPS: [&str; 4] = ["tab", "setMods", "edit", "restartToApply"];

/// Why the tab is read-only now (`None`: it is not): a Safe start, or no host.
fn read_only_why(host: Option<&Arc<dyn ModsTabHost>>) -> Option<&'static str> {
    match host {
        None => Some(CLOSED_WHY),
        Some(h) if h.safe_start() != 0 => Some(SAFE_START_WHY),
        Some(_) => None,
    }
}

/// A field of an edit's arguments.
fn field<'a>(a: &'a J, name: &str, op: &str) -> ApiResult<&'a J> {
    a.get(name).ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op} needs its {name}.")))
}

fn text_field(a: &J, name: &str, op: &str) -> ApiResult<String> {
    field(a, name, op)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op}'s {name} is a text.")))
}

fn bool_field(a: &J, name: &str, op: &str) -> ApiResult<bool> {
    field(a, name, op)?
        .as_bool()
        .ok_or_else(|| ApiError::mods_host("bad_edit", format!("The edit {op}'s {name} is true or false.")))
}

/// A command's arguments as an edit gives them: an object, or none (`null`, left out: each its default). A JSON
/// object's text is read as that object; text that is not one, or a value of another kind, is refused, never run
/// as if no argument was given.
fn command_args(v: Option<&J>) -> ApiResult<J> {
    let bad = |why: String| ApiError::mods_host("bad_edit", format!("The edit command's args {why}."));
    let v = match v {
        None | Some(J::Null) => return Ok(J::Null),
        Some(J::String(text)) => {
            serde_json::from_str(text).map_err(|e| bad(format!("are text that is not JSON ({e})")))?
        }
        Some(v) => v.clone(),
    };
    if v.is_object() || v.is_null() { Ok(v) } else { Err(bad("are an object of its arguments, or null".into())) }
}

/// An edit of `op` with its arguments, checked against the snapshot: the loader's [`Edit`] (`None` for the tab's
/// own: the reload of the map, a cheat's switch, which the caller makes).
fn edit_of(snap: &TabSnapshot, op: &str, a: &J) -> ApiResult<Option<Edit>> {
    let known = |id: &str| {
        if snap.rows.iter().any(|r| r.id == id) {
            Ok(id.to_owned())
        } else {
            Err(ApiError::mods_host("unknown_mod", format!("No mod \"{id}\" is in the list.")))
        }
    };
    Ok(Some(match op {
        "move" => Edit::Move { id: known(&text_field(a, "id", op)?)?, up: bool_field(a, "up", op)? },
        "accept" => Edit::Accept { id: known(&text_field(a, "id", op)?)? },
        "restart" => Edit::Restart { id: known(&text_field(a, "id", op)?)? },
        "setting" => {
            let id = known(&text_field(a, "id", op)?)?;
            let key = text_field(a, "key", op)?;
            let v = field(a, "value", op)?;
            Edit::Setting { id, key, json: (!v.is_null()).then(|| v.to_string()) }
        }
        "permission" => Edit::Permission {
            id: known(&text_field(a, "id", op)?)?,
            name: text_field(a, "name", op)?,
            on: bool_field(a, "on", op)?,
        },
        "command" => {
            let id = text_field(a, "id", op)?;
            let command = text_field(a, "command", op)?;
            Edit::Command { id, command, args: command_args(a.get("args"))? }
        }
        "hud" => {
            let place = text_field(a, "place", op)?;
            let place = place_of(&place)
                .ok_or_else(|| ApiError::mods_host("bad_edit", format!("\"{place}\" is no HUD place.")))?;
            Edit::Hud { id: text_field(a, "id", op)?, key: text_field(a, "key", op)?, place }
        }
        "answer" => {
            let serial = field(a, "serial", op)?
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| ApiError::mods_host("bad_edit", "The prompt's serial is a whole number."))?;
            Edit::Answer { serial, allow: bool_field(a, "allow", op)? }
        }
        "cheat" | "reloadMap" | "effect" | "debug" => return Ok(None),
        other => {
            let shown: String = other.chars().take(40).collect();
            return Err(ApiError::mods_host("bad_edit", format!("\"{shown}\" is no edit of the Mods tab.")));
        }
    }))
}

impl Services {
    fn mods_tab_host(&self) -> Option<Arc<dyn ModsTabHost>> {
        self.hosts.borrow().mods_tab.clone()
    }

    /// The host when the tab can be changed now, else the `read_only` (or `closed`) rejection.
    fn mods_tab_writable(&self) -> Result<Arc<dyn ModsTabHost>, ApiError> {
        let host = self.mods_tab_host();
        match (read_only_why(host.as_ref()), host) {
            (None, Some(h)) => Ok(h),
            (_, None) => Err(ApiError::mods_host("closed", CLOSED_WHY)),
            (Some(why), Some(_)) => Err(ApiError::mods_host("read_only", why)),
        }
    }

    /// Whether a holder of `mods.host` may show its tab.
    fn mods_tab_shown(&self) -> bool {
        let perms = self.perms.borrow();
        self.running.borrow().keys().any(|id| perms.has(id.as_str(), "mods.host"))
    }

    /// `tab()`'s answer: the memo's when nothing it was made from changed, else made again (and remembered).
    fn mods_tab_json(&self) -> ApiResult<Json> {
        let Some(h) = self.mods_tab_host() else {
            return Json::from_value(&tab_json(&TabSnapshot::default(), false, 0, "", &[]));
        };
        let snap = h.snapshot(host_sys::settings_connection::menu_open());
        let (builder, safe_start, cheats) = (h.builder(), h.safe_start(), h.cheats());
        let mut sv = self.mods_host.borrow_mut();
        let memo = sv.tab.take().filter(|m| {
            (Arc::ptr_eq(&m.snap, &snap) || *m.snap == *snap)
                && m.builder == builder
                && m.safe_start == safe_start
                && m.cheats == cheats
        });
        let (base, pages) = match memo {
            Some(m) => {
                // (each page's screen effects: the renderer's, by the mod's manifest id; they change as it runs)
                let effects = effects_all(&m.pages);
                if effects == m.effects {
                    let out = m.out.clone();
                    sv.tab = Some(m);
                    return Ok(out);
                }
                (m.base, m.pages)
            }
            None => {
                let base = tab_json(&snap, builder, safe_start, &h.sandbox(), &cheats);
                let pages = base.get("mods").and_then(J::as_array).map_or_else(Vec::new, |mods| {
                    mods.iter()
                        .map(|m| m.get("page").and_then(|p| p.get("id")).and_then(J::as_str).map(str::to_owned))
                        .collect()
                });
                (base, pages)
            }
        };
        let effects = effects_all(&pages);
        let mut t = base.clone();
        if let Some(mods) = t.get_mut("mods").and_then(J::as_array_mut) {
            for (m, e) in mods.iter_mut().zip(&effects) {
                if let Some(page) = m.get_mut("page").and_then(J::as_object_mut) {
                    page.insert("effects".into(), J::Array(e.clone()));
                }
            }
        }
        let out = Json::from_value(&t)?;
        sv.tab = Some(TabMemo { snap, builder, safe_start, cheats, base, pages, effects, out: out.clone() });
        Ok(out)
    }

    /// `modsHost.profileChanged` and `stateChanged` (the acquire phase, after the game's moments), when a mod holds
    /// `mods.host`: the snapshot moved on, its channel, the start's order or switches, the code waiting for a build.
    pub(crate) fn mods_host_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        if !self.held_by_any_p(Permission::ModsHost) {
            return;
        }
        let Some(host) = self.mods_tab_host() else { return };
        // (the tab is read while it is shown: the Insert menu open, a holder's root in the menu's slot for it not left
        // out of the drawing, as the old drawing read it while its tab was drawn. Else nothing is built a frame and nothing fires but a
        // channel's change: the Mods tab's data is built when it is first shown, not when the menu opens on another
        // tab, nor at every frame of a menu showing another)
        let open = host_sys::settings_connection::menu_open() && self.mods_tab_shown();
        let channel_now = read_only_why(Some(&host)).is_none();
        if !open && self.mods_host.get_mut().channel == Some(channel_now) {
            return;
        }
        let snap = host.snapshot(open);
        let channel = channel_now;
        let st = self.mods_host.get_mut();
        // (moved: its content, not only a new snapshot: the loader builds one at every frame the tab is read, and a
        // stateChanged a frame had the tab read and drawn again at every frame, 2 ms of its script each)
        let moved =
            st.seen.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &snap) && **s != *snap) || st.channel != Some(channel);
        let code = snap.rebuild != st.rebuild;
        let profile = st.seen.is_some() && (snap.changed != st.changed || code);
        st.changed = snap.changed;
        st.rebuild.clone_from(&snap.rebuild);
        st.seen = Some(snap);
        st.channel = Some(channel);
        // (the tab's answer made here, outside the scripts' CPU budget, while the tab is shown or before its first
        // read: the Mods tab's script asks for it as it draws, and made there its first answer (every mod's rows,
        // settings and pages, into fresh memory) cost the script up to 5.6 ms of its 5 ms a frame at boot)
        if open || self.mods_host.get_mut().tab.is_none() {
            let _ = self.mods_tab_json();
        }
        if profile && let Some(n) = super::event_number("modsHost.profileChanged") {
            scripts.fire(main, self, n, &ModsHostProfileChanged { code_changed: code }.to_value(), None);
        }
        if moved && let Some(n) = super::event_number("modsHost.stateChanged") {
            scripts.fire(main, self, n, &ModsHostStateChanged { channel }.to_value(), None);
        }
    }
}

impl ModsHostApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        let host = self.mods_tab_host();
        let why = read_only_why(host.as_ref());
        let ops: &[&str] = match (&host, why) {
            (None, _) => &[],
            (Some(_), Some(_)) => &["tab", "restartToApply"],
            (Some(_), None) => &OPS,
        };
        Json::from_value(&json!({ "channel": why.is_none(), "why": why, "ops": ops }))
    }

    fn tab(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        self.mods_tab_json()
    }

    fn set_mods(&self, _cx: &mut CallCx<'_>, mods: &Json, promise: Promise) -> ApiResult<()> {
        let list = match mods.to_value()? {
            J::Array(a) if a.len() <= SET_MODS_MAX => a,
            _ => return Err(ApiError::argument(format!("mods: a list of {{ id, on }}, at most {SET_MODS_MAX}"))),
        };
        let host = match self.mods_tab_writable() {
            Ok(h) => h,
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        };
        let snap = host.snapshot(false);
        let mut edits = Vec::with_capacity(list.len());
        for m in &list {
            let id = text_field(m, "id", "setMods");
            let on = bool_field(m, "on", "setMods");
            let (id, on) = match (id, on) {
                (Ok(id), Ok(on)) => (id, on),
                (Err(e), _) | (_, Err(e)) => return Err(ApiError::argument(e.message)),
            };
            let Some(r) = snap.rows.iter().find(|r| r.id == id) else {
                promise.reject(ApiError::mods_host("unknown_mod", format!("No mod \"{id}\" is in the list.")));
                return Ok(());
            };
            if !on && r.required {
                promise.reject(ApiError::mods_host("refused", format!("{id} cannot be turned off.")));
                return Ok(());
            }
            edits.push(Edit::Switch { id, on });
        }
        for e in edits {
            host.edit(e);
        }
        promise.resolve(Value::Bool(true));
        Ok(())
    }

    fn edit(&self, _cx: &mut CallCx<'_>, op: &str, args: &Json, promise: Promise) -> ApiResult<()> {
        let a = args.to_value()?;
        let host = match self.mods_tab_writable() {
            Ok(h) => h,
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        };
        let snap = host.snapshot(false);
        match edit_of(&snap, op, &a) {
            Ok(Some(e)) => host.edit(e),
            Ok(None) if op == "effect" => {
                // (a mod's screen effect's player switch: the renderer's, by its index among the mod's)
                let id = text_field(&a, "id", op);
                let index = field(&a, "index", op).ok().and_then(J::as_u64).and_then(|i| i32::try_from(i).ok());
                let on = bool_field(&a, "on", op);
                let set = match (id, index, on) {
                    (Ok(id), Some(index), Ok(on)) => Some(
                        host_sys::settings_connection::action(host_sys::settings_connection::Action::Effect {
                            mod_id: id.as_str(),
                            index,
                            on,
                        }) == 1,
                    ),
                    _ => None,
                };
                if set != Some(true) {
                    promise.reject(ApiError::mods_host("bad_edit", "The edit effect names a mod's effect and on."));
                    return Ok(());
                }
            }
            Ok(None) if op == "debug" => {
                // (the Mods tab's Open debug page: the renderer closes the menu and hosts the page in play)
                let opened = text_field(&a, "id", op)
                    .ok()
                    .filter(|id| self.ui_has_debug(&crate::call::ModId::new(id.as_str())))
                    .is_some_and(|id| {
                        host_sys::settings_connection::action(host_sys::settings_connection::Action::Debug(id.as_str())) == 1
                    });
                if !opened {
                    promise.reject(ApiError::mods_host("refused", "No debug page of that mod can be opened now."));
                    return Ok(());
                }
            }
            Ok(None) if op == "reloadMap" => {
                if !host.reload_map() {
                    promise.reject(ApiError::mods_host("refused", "No reload of the map is offered now."));
                    return Ok(());
                }
            }
            Ok(None) => {
                let index = field(&a, "index", op).ok().and_then(J::as_u64).and_then(|i| usize::try_from(i).ok());
                let on = bool_field(&a, "on", op);
                match (index, on) {
                    (Some(i), Ok(on)) if host.cheats().get(i).is_some_and(|c| c.kind == 1) => host.cheat_set(i, on),
                    _ => {
                        promise.reject(ApiError::mods_host("bad_edit", "The edit cheat names a data cheat and on."));
                        return Ok(());
                    }
                }
            }
            Err(e) => {
                promise.reject(e);
                return Ok(());
            }
        }
        promise.resolve(Value::Bool(true));
        Ok(())
    }

    fn restart_to_apply(&self, _cx: &mut CallCx<'_>, promise: Promise) -> ApiResult<()> {
        // (always posted: a Safe start's tab restarts too, to have the mods again)
        match self.mods_tab_host() {
            Some(h) => {
                h.restart();
                promise.resolve(Value::Bool(true));
            }
            None => promise.reject(ApiError::mods_host("closed", CLOSED_WHY)),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pages_effects_are_read_each_by_its_mod() {
        use host_sys::settings_connection::{LsEffectStatus, fake_set_effects};
        host_sys::fake::reset();
        let fx = |point: u8, on: u8, state: u8, gpu_us: u32, why: &str| {
            let mut e = LsEffectStatus { point, on, player_on: 1, state, gpu_us, ..LsEffectStatus::default() };
            e.why[..why.len()].copy_from_slice(why.as_bytes());
            e
        };
        fake_set_effects(vec![
            ("a".into(), fx(0, 1, 1, 1500, "")),
            ("b".into(), fx(2, 0, 3, 0, "no compute")),
            ("b".into(), fx(1, 1, 2, 0, "faulted")),
        ]);
        let pages = [Some("a".to_owned()), None, Some("missing".to_owned()), Some("b".to_owned())];
        let got = effects_all(&pages);
        assert_eq!(got.len(), 4, "one list a page, in order");
        assert_eq!(
            got[0],
            vec![json!({ "index": 0, "point": "beforeUpscale", "on": true, "playerOn": true,
            "state": "running", "gpuMs": 1.5, "why": "" })]
        );
        assert!(got[1].is_empty() && got[2].is_empty(), "no page, and a mod the renderer has no effect of");
        assert_eq!(got[3].len(), 2);
        assert_eq!(got[3][0]["state"], "unsupported");
        assert_eq!(got[3][1]["why"], "faulted");
        assert!(effects_all(&[None, None]).iter().all(Vec::is_empty), "no read with no page");
        fake_set_effects(Vec::new());
    }

    #[test]
    fn a_hud_place_round_trips_by_its_name() {
        for name in ["own", "hidden", "top-left", "bottom-right"] {
            assert_eq!(place_name(place_of(name).expect("a place")), name);
        }
        assert!(place_of("middle").is_none());
    }

    #[test]
    fn an_edit_is_checked_against_the_list() {
        let snap = TabSnapshot {
            rows: vec![TabRow {
                id: "local/a".into(),
                detail: String::new(),
                note: String::new(),
                list_noted: false,
                folder: "a".into(),
                enabled: true,
                live: true,
                system: false,
                required: false,
                asks: false,
                warning: String::new(),
                build: false,
                dependents: Vec::new(),
                page: None,
                modules: String::new(),
                cheats_folder: String::new(),
            }],
            ..TabSnapshot::default()
        };
        let e = edit_of(&snap, "move", &json!({ "id": "local/a", "up": true })).expect("ok");
        assert_eq!(e, Some(Edit::Move { id: "local/a".into(), up: true }));
        let e = edit_of(&snap, "accept", &json!({ "id": "local/b" })).expect_err("unknown");
        assert_eq!(e.fields[0].as_deref(), Some("unknown_mod"));
        let e = edit_of(&snap, "fly", &json!({})).expect_err("no such op");
        assert_eq!(e.fields[0].as_deref(), Some("bad_edit"));
        let command = |args: J| edit_of(&snap, "command", &json!({ "id": "local/a", "command": "c", "args": args }));
        let ran = |args: J| Some(Edit::Command { id: "local/a".into(), command: "c".into(), args });
        assert_eq!(command(json!({ "n": 2 })).expect("ok"), ran(json!({ "n": 2 })), "an object as it is");
        assert_eq!(command(json!("{\"n\":2}")).expect("ok"), ran(json!({ "n": 2 })), "an object's text read");
        assert_eq!(command(J::Null).expect("ok"), ran(J::Null), "null: each its default");
        for bad in [json!("{n:2"), json!("[1]"), json!(3), json!([1])] {
            let e = command(bad.clone()).expect_err("refused");
            assert!(e.to_string().contains("args"), "{bad}: {e}");
        }
        let e = edit_of(&snap, "setting", &json!({ "id": "local/a", "key": "k", "value": null })).expect("ok");
        assert_eq!(e, Some(Edit::Setting { id: "local/a".into(), key: "k".into(), json: None }));
        assert_eq!(edit_of(&snap, "reloadMap", &json!({})).expect("the tab's own"), None);
    }

    #[test]
    fn a_safe_start_is_read_only_and_says_so() {
        assert_eq!(read_only_why(None), Some(CLOSED_WHY));
    }
}
