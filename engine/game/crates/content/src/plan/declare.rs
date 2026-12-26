//! Each kind's checks: what a declaration may hold, with the C's messages (the mod's author sees them), and the name
//! it gets. Ported from the `*_ok` functions of `host/mod_content.c`.

use super::curve::{self, Knot};
use super::raw::Src;
use super::{
    Content, Decl, DeclareError, ID, Kind, NAME, PATH_POINTS, PATH_SPACING, PATH_WAIT, SCHEDULE_ACTIONS,
    SCHEDULE_PLACES, count, cut, path_hash, place_hash, str_field,
};
use crate::json::Json;

/// What a declaration that passed its checks is named.
pub(super) struct Checked {
    /// Its result.
    pub(super) name: String,
    /// The stage's own id for it (a changed actor's), "" for the others.
    pub(super) own_id: String,
}

/// A check's refusal: the message, which [`check`] makes a [`DeclareError::Invalid`].
type R<T = ()> = Result<T, String>;

macro_rules! bail {
    ($($t:tt)*) => { return Err(format!($($t)*)) };
}

/// The actor tables a declaration's rows go into.
pub(super) const TABLES: [&str; 3] = ["ActorInfo", "GameActorInfo", "PouchActorInfo"];

/// The checks of a declaration of kind `k` (its id is checked already), and its name.
pub(super) fn check(c: &Content, k: Kind, src: Src<'_>) -> Result<Checked, DeclareError> {
    let d = src.json;
    let mut own_id = String::new();
    let name = match k {
        Kind::Item => actor_ok(c, d, true),
        Kind::Actor => actor_ok(c, d, false),
        Kind::Model => model_ok(c, d),
        Kind::Place => place_ok(c, d),
        Kind::Flag => return flag_ok(c, src).map(|name| Checked { name, own_id }),
        Kind::Tree => tree_ok(c, d),
        Kind::Change => change_ok(d),
        Kind::ModelOf => modelof_ok(d),
        Kind::ChangeActor => change_actor_ok(c, d, &mut own_id),
        Kind::Patch => {
            let def = src.text.as_bytes();
            crate::patch::check(def).map_err(|e| DeclareError::Invalid { why: format!("a patch: {e}") })?;
            if !c.saved_allowed && crate::patch::saved_flags(def) > 0 {
                return Err(DeclareError::NeedsSaveFlags { patch: true });
            }
            Ok(String::new())
        }
        Kind::Messages => messages_ok(c, d),
        Kind::Sound => sound_ok(c, d),
        Kind::Text => text_ok(d),
        Kind::Path => path_ok(c, d),
        Kind::Patrol => patrol_ok(c, d),
        Kind::Schedule => schedule_ok(c, d),
    };
    name.map(|name| Checked { name, own_id }).map_err(|why| DeclareError::Invalid { why })
}

// ---- the names' rules

/// A game actor's or file's name part: letters, digits and '_', 1 to 63 bytes.
pub(super) fn game_name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < NAME && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// A path inside the mod's folder: parts between '/', none empty, "." or "..", no control character, '\\', ':' or '"',
/// at most 400 bytes.
pub(super) fn file_ok(f: &str) -> bool {
    !f.is_empty()
        && f.len() <= 400
        && f.split('/').all(|p| {
            !p.is_empty() && p != "." && p != ".." && p.bytes().all(|c| c >= 0x20 && !matches!(c, b'\\' | b':' | b'"'))
        })
}

/// A path's last part.
pub(super) fn leaf(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// A component's name as written ("Life", "LifeRef") without its "Ref", for telling one named twice.
pub(super) fn ref_stem(k: &str) -> &str {
    if k.len() > 3 { k.strip_suffix("Ref").unwrap_or(k) } else { k }
}

fn ref_ok(k: &str) -> bool {
    game_name_ok(k) && !k.contains('_')
}

/// A scripted component's name: two parts or more between '.', each a letter then letters, digits, '_' and '-'; 3 to
/// 64 bytes ("mymod.Flee").
fn script_name_ok(s: &str) -> bool {
    (3..=64).contains(&s.len())
        && s.contains('.')
        && s.split('.').all(|p| {
            let b = p.as_bytes();
            !b.is_empty()
                && b[0].is_ascii_alphabetic()
                && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        })
}

/// A game texture's name: letters, digits, '_', '.' and '-', 1 to 127 bytes, not digits alone (the fake game's skin
/// is a JavaScript object, whose keys of digits alone come first).
fn texture_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 127
        && !s.bytes().all(|c| c.is_ascii_digit())
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// A part "M" and 8 lower-case hex digits between '_' or '.' (or at an end): a mod's word, so a name of a mod's own.
fn names_a_word(s: &str) -> bool {
    let b = s.as_bytes();
    (0..b.len()).any(|p| {
        b[p] == b'M'
            && (p == 0 || matches!(b[p - 1], b'_' | b'.'))
            && b.len() >= p + 9
            && b[p + 1..p + 9].iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            && b.get(p + 9).is_none_or(|c| matches!(c, b'_' | b'.'))
    })
}

/// A label of a message file: 1 to 255 bytes, no control character, '"' or '\\'.
fn label_ok(label: &str) -> bool {
    !label.is_empty() && label.len() <= 255 && label.bytes().all(|c| c >= 0x20 && c != b'"' && c != b'\\')
}

// ---- the shapes several kinds share

/// Every key of `obj` one of `known`.
fn only(obj: &Json, known: &[&str], what: &str) -> R {
    for (k, _) in obj.as_object().unwrap_or_default() {
        if !known.contains(&k.as_str()) {
            bail!("{what} has the field \"{}\", which it does not take", cut(k, 40));
        }
    }
    Ok(())
}

/// A text with control tags (`{color:red}`, `{tag:2.1:0a00}`, `{{` and `}}`).
fn tags_ok(t: &str, what: &str) -> R {
    crate::text::tagged_check(t).map_err(|e| format!("{what}: {e}"))
}

/// A localized text: a string, or an object of language: string, each a text with control tags.
fn localized_ok(v: Option<&Json>, what: &str) -> R {
    let Some(v) = v else { return Ok(()) };
    if v.as_str().is_some_and(|s| s.len() > 16384) {
        bail!("{what} is at most 16384 bytes");
    }
    if v.as_str().is_none() && (v.as_object().is_none() || count(v) == 0) {
        bail!("{what} is a string, or an object of language: string");
    }
    let members = v.as_object().unwrap_or_default();
    for (k, m) in members {
        if m.as_str().is_none_or(|s| s.len() > 16384) {
            bail!("{what}'s \"{}\" is not a string of at most 16384 bytes", cut(k, 20));
        }
        if k.is_empty() || k.len() > 16 {
            bail!("{what} has a language \"{}\" that is no language's code", cut(k, 20));
        }
    }
    let texts: Vec<&str> = match v.as_str() {
        Some(s) => vec![s],
        None => members.iter().filter_map(|(_, m)| m.as_str()).collect(),
    };
    if texts.iter().any(|t| t.bytes().any(|c| c < 0x20 && c != b'\n')) {
        bail!("{what} holds a control character");
    }
    texts.iter().try_for_each(|t| tags_ok(t, what))
}

/// An object of path: value (a component's, a row's): each path a JSON pointer's parts.
fn paths_ok(v: Option<&Json>, what: &str) -> R {
    let Some(v) = v else { return Ok(()) };
    let Some(members) = v.as_object() else { bail!("{what} is an object of paths and values") };
    for (key, _) in members {
        let k = key.strip_prefix('/').unwrap_or(key);
        if k.is_empty() || k.contains("//") || k.ends_with('/') || k.len() > 256 {
            bail!("{what}'s path \"{}\" is not a path (parts between '/')", cut(key, 60));
        }
        if k.bytes().any(|c| c < 0x20 || c == b'"' || c == b'\\') {
            bail!("{what}'s path \"{}\" holds a character a path does not", cut(key, 60));
        }
    }
    Ok(())
}

/// The components an actor changes, adds and removes: each once, by its name without "Ref".
#[derive(Default)]
struct Seen(Vec<String>);

impl Seen {
    fn once(&mut self, r: &str, what: &str) -> R {
        let stem = ref_stem(r);
        if self.0.iter().any(|s| s == stem) {
            bail!("{what} names the component {stem} twice");
        }
        self.0.push(stem.to_owned());
        Ok(())
    }
}

/// An actor's components (and params), add, remove and scripts (`docs/modding/content.md#components`).
fn kit_ok(d: &Json, what: &str) -> R {
    let mut seen = Seen::default();
    for list in ["params", "components"] {
        let Some(v) = d.get(list) else { continue };
        let Some(members) = v.as_object() else { bail!("{what}'s \"{list}\" is an object of components") };
        if members.len() > 64 {
            bail!("{what}'s \"{list}\" changes at most 64 components");
        }
        for (k, m) in members {
            if !ref_ok(k) {
                bail!("{what}'s {list}: \"{}\" is no component's reference (PouchContentRef)", cut(k, 40));
            }
            paths_ok(Some(m), &format!("{what}'s {list}.{}", cut(k, 40)))?;
            seen.once(k, what)?;
        }
    }
    let add = d.get("add");
    if add.is_some_and(|a| a.as_array().is_none_or(|v| v.len() > 32)) {
        bail!("{what}'s \"add\" is a list of at most 32 components");
    }
    for a in add.and_then(Json::as_array).unwrap_or_default() {
        if a.as_object().is_none() {
            bail!("{what}'s \"add\" holds {{ ref, file }} or {{ ref, from }}");
        }
        only(a, &["ref", "file", "from"], "a component added")?;
        let Some(r) = str_field(a, "ref").filter(|r| ref_ok(r)) else {
            bail!("{what}'s \"add\": \"ref\" is the component's reference (LiftableRef)");
        };
        if a.get("file").is_some() == a.get("from").is_some() {
            bail!(
                "{what}'s \"add\" of {r} has \"file\" (a component file of its pack) or \"from\" (an actor whose \
                 component it copies), one of them"
            );
        }
        if a.get("file").is_some() && !str_field(a, "file").is_some_and(|f| file_ok(f) && f.ends_with(".bgyml")) {
            bail!("{what}'s \"add\" of {r}: \"file\" is a .bgyml file of the pack (Component/...)");
        }
        if a.get("from").is_some() && !str_field(a, "from").is_some_and(game_name_ok) {
            bail!("{what}'s \"add\" of {r}: \"from\" is an actor's name");
        }
        seen.once(r, what)?;
    }
    let rem = d.get("remove");
    if rem.is_some_and(|a| a.as_array().is_none_or(|v| v.len() > 32)) {
        bail!("{what}'s \"remove\" is a list of at most 32 components");
    }
    for r in rem.and_then(Json::as_array).unwrap_or_default() {
        let Some(r) = r.as_str().filter(|r| ref_ok(r)) else {
            bail!("{what}'s \"remove\" holds components' references (LiftableRef)");
        };
        seen.once(r, what)?;
    }
    let scripts = d.get("scripts");
    if scripts.is_some_and(|a| a.as_array().is_none_or(|v| v.len() > 16)) {
        bail!("{what}'s \"scripts\" is a list of at most 16 names");
    }
    let scripts = scripts.and_then(Json::as_array).unwrap_or_default();
    for (i, s) in scripts.iter().enumerate() {
        let Some(s) = s.as_str().filter(|s| script_name_ok(s)) else {
            bail!("{what}'s \"scripts\" holds scripted components' names (\"mymod.Flee\": parts between '.')");
        };
        if scripts[..i].iter().any(|t| t.as_str() == Some(s)) {
            bail!("{what}'s \"scripts\" names {s} twice");
        }
    }
    Ok(())
}

/// A skin's image: a .png file of the mod's (its value, or its "file").
pub(super) fn skin_file(v: &Json) -> Option<&str> {
    v.as_str().or_else(|| str_field(v, "file"))
}

/// How a skin's image is encoded ("format"; "auto" when left out).
pub(super) fn skin_format(v: &Json) -> &str {
    if v.as_object().is_some() { str_field(v, "format").unwrap_or("auto") } else { "auto" }
}

/// An actor's "skin": an object of texture name: image, at most 32 (`docs/modding/assets.md`); its model's
/// project is `<word>_<id>`, which no model of the mod's may be named.
fn skin_ok(c: &Content, d: &Json, what: &str, id: &str) -> R {
    let Some(skin) = d.get("skin") else { return Ok(()) };
    let members = skin.as_object().unwrap_or_default();
    if skin.as_object().is_none() || members.is_empty() || members.len() > 32 {
        bail!("{what}'s \"skin\" is an object of 1 to 32 textures: {{ \"<texture name>\": \"<image>.png\" }}");
    }
    if d.get("model").is_some() {
        bail!("{what} has a \"model\" or a \"skin\", not both");
    }
    for (i, (k, m)) in members.iter().enumerate() {
        if !texture_name_ok(k) {
            bail!("{what}'s skin: \"{}\" is no texture's name (letters, digits, _ . and -)", cut(k, 60));
        }
        if m.as_object().is_some() {
            only(m, &["file", "format"], "a skin's texture")?;
        }
        let file = if m.as_str().is_some() || m.as_object().is_some() { skin_file(m) } else { None };
        if !file.is_some_and(|f| file_ok(f) && f.ends_with(".png")) {
            bail!("{what}'s skin of {} is a .png file in the mod's folder, or {{ file, format }}", cut(k, 60));
        }
        let f = skin_format(m);
        let bad_type = m.as_object().is_some() && m.get("format").is_some() && str_field(m, "format").is_none();
        if bad_type || !matches!(f, "auto" | "bc7" | "rgba8") {
            bail!("{what}'s skin of {}: \"format\" is \"auto\", \"bc7\" or \"rgba8\"", cut(k, 60));
        }
        if members[..i].iter().any(|(o, _)| o == k) {
            bail!("{what}'s skin names {} twice", cut(k, 60));
        }
    }
    let project = format!("{}_{id}", c.word);
    if c.decls.iter().any(|e| e.kind == Kind::Model && e.name == project) {
        bail!("{what}'s skin would be the model {project}, a model of this mod's: another id");
    }
    Ok(())
}

/// An animation's file (its value, or its "file").
pub(super) fn anim_file(v: &Json) -> Option<&str> {
    v.as_str().or_else(|| if v.as_object().is_some() { str_field(v, "file") } else { None })
}

/// Whether an animation goes after the game's ("order": "last").
pub(super) fn anim_last(v: &Json) -> bool {
    v.as_object().is_some() && str_field(v, "order") == Some("last")
}

/// An actor's "animations": animation files of the mod's (.anim.bfres or .anim.bfres.zs, or `{ file, order }`), at
/// most 8, each served as `Model/<word>_<id>_A<n>.anim.bfres.zs` and put in its AnimationParam's AnimationResources,
/// before the game's ("first", when left out) or after them ("last").
fn anims_ok(d: &Json, what: &str) -> R {
    let Some(a) = d.get("animations") else { return Ok(()) };
    let list = a.as_array().unwrap_or_default();
    if a.as_array().is_none() || list.is_empty() || list.len() > 8 {
        bail!("{what}'s \"animations\" is a list of 1 to 8 animation files");
    }
    for l in ["params", "components"] {
        for (k, _) in d.get(l).and_then(Json::as_object).unwrap_or_default() {
            if ref_stem(k) == "Animation" {
                bail!(
                    "{what} changes its Animation component and has \"animations\": the animations go into that \
                     component, so one of them"
                );
            }
        }
    }
    for m in list {
        if m.as_object().is_some() {
            only(m, &["file", "order"], "an animation")?;
        }
        let Some(f) =
            anim_file(m).filter(|f| file_ok(f) && (f.ends_with(".anim.bfres") || f.ends_with(".anim.bfres.zs")))
        else {
            bail!(
                "{what}'s animations are .anim.bfres (or .anim.bfres.zs) files in the mod's folder, or {{ file, order }}"
            );
        };
        let o = if m.as_object().is_some() { str_field(m, "order") } else { None };
        if m.as_object().is_some() && m.get("order").is_some() && !matches!(o, Some("first" | "last")) {
            bail!("{what}'s animation {}: \"order\" is \"first\" (before the game's) or \"last\"", cut(leaf(f), 60));
        }
    }
    Ok(())
}

/// An item's icon file: its value, or its "file" (`shadow`: its "shadow", else its "file").
pub(super) fn icon_file(v: &Json, shadow: bool) -> Option<&str> {
    if let Some(s) = v.as_str() {
        return Some(s);
    }
    let s = if shadow { str_field(v, "shadow") } else { None };
    s.or_else(|| str_field(v, "file"))
}

/// An item's icon in the pause menu: a .png of the mod's, or `{ file, shadow }` (its shadow's image; the icon's own
/// when left out).
fn icon_ok(v: Option<&Json>) -> R {
    let Some(v) = v else { return Ok(()) };
    if v.as_object().is_some() {
        only(v, &["file", "shadow"], "an item's icon")?;
    }
    let sh = if v.as_object().is_some() { v.get("shadow") } else { None };
    for k in [false, true] {
        let f = icon_file(v, k);
        if (v.as_str().is_none() && v.as_object().is_none())
            || !f.is_some_and(|f| file_ok(f) && f.ends_with(".png"))
            || (k && sh.is_some_and(|s| s.as_str().is_none()))
        {
            bail!("an item's \"icon\" is a .png image in the mod's folder (\"icons/x.png\"), or {{ file, shadow }}");
        }
    }
    Ok(())
}

/// An item can share a native slot or name an independent slot within its mod.
fn slot_ok(v: Option<&Json>) -> R {
    let Some(v) = v else { return Ok(()) };
    if let Some(id) = v.get("id") {
        only(v, &["id"], "an item's slot")?;
        if !id.as_str().is_some_and(super::id_ok) {
            bail!("a slot id starts with a letter and contains up to 24 letters and digits");
        }
        return Ok(());
    }
    if v.as_object().is_some() && (v.get("page").is_some() || v.get("index").is_some()) {
        bail!(
            "an item's \"slot\": a new slot of the pause menu is not yet (its layout's panes are the game's): \
             {{ with: <an actor of a slot> }} puts the item in that slot"
        );
    }
    // (another field gets this message, not only()'s, as the C's did)
    if v.as_object().is_none()
        || only(v, &["with"], "an item's slot").is_err()
        || !str_field(v, "with").is_some_and(game_name_ok)
    {
        bail!("an item's \"slot\" is {{ with: <an actor of a slot of the pause menu> }} (\"Item_X\")");
    }
    Ok(())
}

/// The "model" an item, actor or changed actor names: one content.model or content.modelOf gave, declared before.
fn model_named_ok(c: &Content, d: &Json, what: &str) -> R {
    if d.get("model").is_some()
        && !str_field(d, "model")
            .is_some_and(|m| c.decls.iter().any(|e| matches!(e.kind, Kind::Model | Kind::ModelOf) && e.name == m))
    {
        bail!("{what}'s \"model\" is a model's name that content.model or content.modelOf gave, declared before it");
    }
    Ok(())
}

/// An actor's "rows": an object of tables, each an object of paths (PouchActorInfo only when `pouch`).
fn rows_ok(d: &Json, what: &str, pouch: bool, names: &str) -> R {
    let Some(rows) = d.get("rows") else { return Ok(()) };
    let Some(members) = rows.as_object() else { bail!("{what}'s \"rows\" is an object of tables") };
    for (k, m) in members {
        if !TABLES.contains(&k.as_str()) || (!pouch && k == "PouchActorInfo") {
            bail!("{what}'s rows: \"{}\" is not {names}", cut(k, 40));
        }
        paths_ok(Some(m), &format!("{what}'s rows.{}", cut(k, 40)))?;
    }
    Ok(())
}

// ---- the kinds

fn actor_ok(c: &Content, d: &Json, item: bool) -> R<String> {
    const ACTOR: &[&str] =
        &["id", "from", "params", "rows", "model", "skin", "animations", "components", "add", "remove", "scripts"];
    const ITEM: &[&str] = &[
        "id",
        "from",
        "params",
        "rows",
        "model",
        "skin",
        "animations",
        "components",
        "add",
        "remove",
        "scripts",
        "name",
        "description",
        "getMessage",
        "pouch",
        "icon",
        "slot",
    ];
    let what = if item { "an item" } else { "an actor" };
    only(d, if item { ITEM } else { ACTOR }, what)?;
    let id = str_field(d, "id").unwrap_or_default();
    let Some(from) = str_field(d, "from").filter(|f| game_name_ok(f)) else {
        bail!("{what}'s \"from\" names the actor it copies (letters, digits and _)");
    };
    model_named_ok(c, d, what)?;
    // (its category: what it copies' first part)
    let cat = match from.find('_') {
        Some(at) if at > 0 => &from[..at],
        _ => "Mod",
    };
    if cat.len() + 1 + 9 + 1 + id.len() >= NAME {
        bail!("{what}'s name would be over 63 bytes: a shorter id (the actor it copies starts \"{cat}_\")");
    }
    let name = format!("{cat}_{}_{id}", c.word);
    kit_ok(d, what)?;
    skin_ok(c, d, what, id)?;
    anims_ok(d, what)?;
    let names = if item { "ActorInfo or GameActorInfo or PouchActorInfo" } else { "ActorInfo or GameActorInfo" };
    rows_ok(d, what, item, names)?;
    if item {
        localized_ok(d.get("name"), "an item's name")?;
        localized_ok(d.get("description"), "an item's description")?;
        localized_ok(d.get("getMessage"), "an item's getMessage")?;
        paths_ok(d.get("pouch"), "an item's pouch")?;
        if d.get("rows").and_then(|r| r.get("PouchActorInfo")).is_some() && d.get("pouch").is_some() {
            bail!("an item's pouch row is \"pouch\" or rows.PouchActorInfo, not both");
        }
        icon_ok(d.get("icon"))?;
        slot_ok(d.get("slot"))?;
        if let Some(id) = d.get("slot").and_then(|s| str_field(s, "id"))
            && c.decls
                .iter()
                .any(|e| e.kind == Kind::Item && e.json.get("slot").and_then(|s| str_field(s, "id")) == Some(id))
        {
            bail!("the item slot {id} is already assigned in this mod");
        }
    }
    Ok(name)
}

/// A model's texture: its file (a string, or `{ file, format, srgb }`).
pub(super) fn model_texture_file(t: &Json) -> Option<&str> {
    t.as_str().or_else(|| if t.as_object().is_some() { str_field(t, "file") } else { None })
}

/// The texture a model's texture file is: its file name without .bntx.zs or .png.
pub(super) fn texture_name_of(f: &str) -> &str {
    let l = leaf(f);
    l.strip_suffix(".bntx.zs").or_else(|| l.strip_suffix(".png")).unwrap_or(l)
}

fn model_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["id", "file", "textures"], "a model")?;
    if !str_field(d, "file").is_some_and(|f| file_ok(f) && f.ends_with(".bfres.zs")) {
        bail!("a model's \"file\" is its .bfres.zs file in the mod's folder (\"models/x.bfres.zs\")");
    }
    let tex = d.get("textures");
    if tex.is_some_and(|t| t.as_array().is_none_or(|v| v.len() > 64)) {
        bail!("a model's \"textures\" is a list of at most 64 files");
    }
    let list = tex.and_then(Json::as_array).unwrap_or_default();
    for (i, t) in list.iter().enumerate() {
        let f = model_texture_file(t);
        let png = f.is_some_and(|f| f.ends_with(".png"));
        if t.as_object().is_some() {
            only(t, &["file", "format", "srgb"], "a model's texture")?;
        }
        let Some(f) = f.filter(|f| file_ok(f) && (png || (t.as_str().is_some() && f.ends_with(".bntx.zs")))) else {
            bail!(
                "a model's textures are .bntx.zs files in the mod's folder, or .png images (\"x.png\" or {{ file, \
                 format, srgb }})"
            );
        };
        let l = leaf(f);
        if !(l.starts_with(c.word.as_str()) && l.as_bytes().get(9) == Some(&b'_')) {
            bail!(
                "a model's texture file is named {}_<name>{}, so it is no game texture and no other mod's (\"{}\")",
                c.word,
                if png { ".png" } else { ".bntx.zs" },
                cut(l, 60)
            );
        }
        let obj = t.as_object().is_some();
        if let Some(fmt) = t.get("format").filter(|_| obj)
            && !matches!(fmt.as_str(), Some("bc7" | "rgba8"))
        {
            bail!("a model's texture {}: \"format\" is \"bc7\" or \"rgba8\"", cut(l, 60));
        }
        if let Some(srgb) = t.get("srgb").filter(|_| obj)
            && srgb.as_bool().is_none()
        {
            bail!("a model's texture {}: \"srgb\" is true (colour) or false (data: normals, masks)", cut(l, 60));
        }
        let a = texture_name_of(f);
        if list[..i].iter().filter_map(model_texture_file).any(|u| texture_name_of(u) == a) {
            bail!("a model names the texture {} twice", cut(a, 60));
        }
    }
    let id = str_field(d, "id").unwrap_or_default();
    let name = format!("{}_{id}", c.word);
    if let Some(e) = c.decls.iter().find(|e| e.kind.packed() && e.json.get("skin").is_some() && e.id == id) {
        bail!("a model's name {name} is the skin of this mod's {} {} already: another id", e.kind.name(), e.id);
    }
    Ok(name)
}

/// A game model by name: `{"of": an actor's name, or a model's "<project>" or "<project>.<fmdb>"}`; read from the
/// player's copy when the outputs are made.
fn modelof_ok(d: &Json) -> R<String> {
    only(d, &["of"], "a modelOf")?;
    let of = str_field(d, "of");
    let ok = of.is_some_and(|of| {
        of.len() < NAME && {
            let (a, b) = of.split_once('.').unwrap_or((of, of));
            game_name_ok(a) && game_name_ok(b)
        }
    });
    let Some(of) = of.filter(|_| ok) else {
        bail!(
            "content.modelOf takes an actor's name (Enemy_Octorok) or a model's (Octorok, or <project>.<fmdb>): \
             letters, digits and _, at most 63 bytes"
        );
    };
    if names_a_word(of) {
        bail!("content.modelOf(\"{of}\") names a mod's own: it takes the game's actors and models");
    }
    Ok(of.to_owned())
}

/// A changed game actor (`{ actor, model, skin, components, add, remove, rows, animations }`: actor()'s kit on the
/// game's own actor's pack, under its own name); `own_id`: the stage's own for it, "C" and the FNV-1a 32 of the actor's
/// name.
fn change_actor_ok(c: &Content, d: &Json, own_id: &mut String) -> R<String> {
    const KNOWN: &[&str] = &["actor", "model", "skin", "components", "add", "remove", "rows", "animations"];
    let what = "a changed actor";
    only(d, KNOWN, what)?;
    let Some(actor) = str_field(d, "actor").filter(|a| game_name_ok(a)) else {
        bail!("a changed actor's \"actor\" is the game's actor it changes (letters, digits and _)");
    };
    if names_a_word(actor) {
        bail!(
            "content.changeActor changes the game's own actors: {actor} is a mod's (a mod's own is changed in its \
             actor())"
        );
    }
    if c.decls.iter().any(|e| e.kind == Kind::ChangeActor && e.name == actor) {
        bail!("{actor} is changed by this mod already: one changeActor an actor, with all its changes");
    }
    if count(d) < 2 {
        bail!(
            "a changed actor changes something: \"model\", \"skin\", \"components\", \"add\", \"remove\", \"rows\" or \
             \"animations\""
        );
    }
    model_named_ok(c, d, what)?;
    let id = format!("C{:08x}", super::fnv32(actor.as_bytes()));
    kit_ok(d, what)?;
    skin_ok(c, d, what, &id)?;
    anims_ok(d, what)?;
    rows_ok(d, what, true, "ActorInfo, GameActorInfo or PouchActorInfo")?;
    *own_id = id;
    Ok(actor.to_owned())
}

fn number_list(v: Option<&Json>, n: usize) -> bool {
    v.and_then(Json::as_array)
        .is_some_and(|a| a.len() == n && a.iter().all(|m| m.as_f64().is_some_and(|x| (-1e7..=1e7).contains(&x))))
}

/// The map file a placement goes into, for its age (`adult`) and layer.
pub(super) fn place_file(map: &str, adult: bool, layer: Option<&str>) -> String {
    let age = if adult { "Adult" } else { "Child" };
    let layer = if layer == Some("static") { "Static" } else { "Dynamic" };
    format!("Banc/{map}/{map}_{age}_{layer}.bcett.byml.zs")
}

fn place_ok(c: &Content, d: &Json) -> R<String> {
    const KNOWN: &[&str] = &["id", "map", "actor", "position", "rotation", "scale", "params", "age", "layer"];
    only(d, KNOWN, "a placement")?;
    let (age, layer) = (str_field(d, "age"), str_field(d, "layer"));
    let Some(map) = str_field(d, "map").filter(|m| game_name_ok(m)) else {
        bail!("a placement's \"map\" is a map's name (SomeField)");
    };
    let Some(actor) = str_field(d, "actor").filter(|a| game_name_ok(a)) else {
        bail!("a placement's \"actor\" is an actor's game name");
    };
    if let Some(at) = actor.find("_M")
        && !c.decls.iter().any(|e| e.kind.is_actor() && e.name == actor)
    {
        // (a name with another mod's word after its category: "<cat>_M<8 hex>_...")
        let rest = &actor.as_bytes()[at..];
        let hex =
            rest.len() >= 11 && rest[10] == b'_' && rest[2..10].iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
        if hex && actor[at + 1..at + 10] != c.word {
            bail!("a placement's actor \"{}\" is another mod's: a mod places its own and the game's", cut(actor, 63));
        }
    }
    if !number_list(d.get("position"), 3) {
        bail!("a placement's \"position\" is [x, y, z]");
    }
    if d.get("rotation").is_some() && !number_list(d.get("rotation"), 3) {
        bail!("a placement's \"rotation\" is [x, y, z] in degrees");
    }
    if d.get("scale").is_some() && !number_list(d.get("scale"), 3) {
        bail!("a placement's \"scale\" is [x, y, z]");
    }
    if d.get("params").is_some_and(|p| p.as_object().is_none()) {
        bail!("a placement's \"params\" is an object (its Dynamic)");
    }
    if d.get("age").is_some() && !matches!(age, Some("child" | "adult" | "both")) {
        bail!("a placement's \"age\" is \"child\", \"adult\" or \"both\"");
    }
    if d.get("layer").is_some() && !matches!(layer, Some("dynamic" | "static")) {
        bail!("a placement's \"layer\" is \"dynamic\" or \"static\"");
    }
    let file = place_file(map, age == Some("adult"), layer);
    Ok(format!("0x{:016x}", place_hash(&c.mod_id, &file, str_field(d, "id").unwrap_or_default())))
}

/// A placement's id as items.checked and content.read.placements give it: 16 hex digits, "0x" before them or not;
/// `None` when not (or 0).
fn placement_id(s: &str) -> Option<u64> {
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    if h.len() != 16 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(h, 16).ok().filter(|&v| v != 0)
}

/// A map's file of placements as the host's reader names it: `Banc/<folder>/<map>_Dynamic.bcett.byml.zs` or
/// `_Static`.
fn change_file_ok(f: &str) -> bool {
    let Some(rest) = f.strip_prefix("Banc/") else { return false };
    let Some((folder, base)) = rest.split_once('/') else { return false };
    if folder.is_empty()
        || folder.len() > 63
        || base.contains('/')
        || !folder.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return false;
    }
    ["_Dynamic.bcett.byml.zs", "_Static.bcett.byml.zs"].iter().any(|end| {
        base.strip_suffix(end).is_some_and(|stem| {
            !stem.is_empty() && stem.len() <= 63 && stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
    })
}

/// A change of one of the game's placements: its actor (Gyaml) and some of its parameters (Dynamic).
fn change_ok(d: &Json) -> R<String> {
    only(d, &["file", "placement", "actor", "params"], "a change")?;
    if !str_field(d, "file").is_some_and(change_file_ok) {
        bail!(
            "a change's \"file\" is the placement's map file, as read.placements gives it \
             (Banc/<folder>/<map>_Dynamic.bcett.byml.zs or _Static)"
        );
    }
    let Some(id) = str_field(d, "placement").and_then(placement_id) else {
        bail!("a change's \"placement\" is the placement's id: 16 hex digits (as content.read.placements gives it)");
    };
    let actor = str_field(d, "actor");
    if d.get("actor").is_some() && !actor.is_some_and(game_name_ok) {
        bail!("a change's \"actor\" is an actor's game name");
    }
    let params = d.get("params");
    if params.is_some_and(|p| p.as_object().is_none()) {
        bail!("a change's \"params\" is an object (keys of its Dynamic)");
    }
    for (k, m) in params.and_then(Json::as_object).unwrap_or_default() {
        if !game_name_ok(k) {
            bail!("a change's params are keys of letters, digits and _ (\"{}\" is not)", cut(k, 40));
        }
        if !matches!(m, Json::String(_) | Json::Number(_) | Json::Bool(_)) {
            bail!("a change's param \"{}\" is a string, a number or a boolean", cut(k, 40));
        }
    }
    if actor.is_none() && params.is_none_or(|p| count(p) == 0) {
        bail!("a change changes something: \"actor\", \"params\" or both");
    }
    Ok(format!("0x{id:016x}"))
}

/// What a walker does at a path's point before it walks on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stop<'a> {
    /// Seconds it waits.
    pub(super) wait: f64,
    /// The animation it plays meanwhile (its actor's own name for one).
    pub(super) animation: Option<&'a str>,
    /// Degrees about y it turns to, standing on the point.
    pub(super) face: Option<f64>,
}

/// A path's points' stops, a point each (checked by [`path_ok`]): `None` where the walker walks through.
pub(super) fn path_stops(d: &Json) -> Vec<Option<Stop<'_>>> {
    fn stop(p: &Json) -> Option<Stop<'_>> {
        let wait = p.get("wait")?.as_f64()?;
        Some(Stop { wait, animation: str_field(p, "animation"), face: p.get("face").and_then(Json::as_f64) })
    }
    d.get("points").and_then(Json::as_array).unwrap_or_default().iter().map(stop).collect()
}

/// An angle about y in degrees, as a placement's rotation has one.
fn degrees_ok(v: &Json) -> bool {
    v.as_f64().is_some_and(|a| (-360.0..=360.0).contains(&a))
}

/// A path's point: `[x, y, z]`, or `{ at: [x, y, z], corner, wait, animation, face }`.
fn path_point(v: &Json) -> Option<Knot> {
    let (at, corner) = match v {
        Json::Object(_) => (v.get("at"), v.get("corner") == Some(&Json::Bool(true))),
        _ => (Some(v), false),
    };
    if !number_list(at, 3) {
        return None;
    }
    let a = at?.as_array()?;
    Some(Knot { at: [a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?], corner })
}

/// A path's points (checked by [`path_ok`]; a point that is not one is left out).
pub(super) fn path_knots(d: &Json) -> Vec<Knot> {
    d.get("points").and_then(Json::as_array).unwrap_or_default().iter().filter_map(path_point).collect()
}

/// Whether a path is a circuit ("closed": true).
pub(super) fn path_closed(d: &Json) -> bool {
    d.get("closed") == Some(&Json::Bool(true))
}

/// The map files a path's rail goes into, for its age: the static ones (where the game keeps its rails), a child's
/// first.
pub(super) fn path_files(d: &Json) -> Vec<String> {
    let (map, age) = (str_field(d, "map").unwrap_or_default(), str_field(d, "age"));
    let mut v = Vec::new();
    if age != Some("adult") {
        v.push(place_file(map, false, Some("static")));
    }
    if age != Some("child") {
        v.push(place_file(map, true, Some("static")));
    }
    v
}

/// A path through a map (`{ id, map, age, points, closed, curve }`): one of the game's Guide rails, made of the mod's
/// waypoints.
fn path_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["id", "map", "age", "points", "closed", "curve"], "a path")?;
    const POINT: &str = "[x, y, z], or { at: [x, y, z], corner, wait, animation, face }";
    if !str_field(d, "map").is_some_and(game_name_ok) {
        bail!("a path's \"map\" is a map's name (SomeVillage)");
    }
    if d.get("age").is_some() && !matches!(str_field(d, "age"), Some("child" | "adult" | "both")) {
        bail!("a path's \"age\" is \"child\", \"adult\" or \"both\"");
    }
    if d.get("closed").is_some_and(|c| c.as_bool().is_none()) {
        bail!("a path's \"closed\" is true (a circuit: its last point leads back to its first) or false");
    }
    if d.get("curve").is_some() && !matches!(str_field(d, "curve"), Some("smooth" | "straight")) {
        bail!("a path's \"curve\" is \"smooth\" (a curve through its points) or \"straight\"");
    }
    let closed = path_closed(d);
    let Some(list) = d.get("points").and_then(Json::as_array) else {
        bail!("a path's \"points\" is a list of points: {POINT}");
    };
    if list.len() < if closed { 3 } else { 2 } || list.len() > PATH_POINTS {
        bail!("a path has 2 to {PATH_POINTS} points (a closed one 3 or more)");
    }
    let mut knots = Vec::with_capacity(list.len());
    for (i, p) in list.iter().enumerate() {
        if p.as_object().is_some() {
            only(p, &["at", "corner", "wait", "animation", "face"], "a path's point")?;
            if p.get("corner").is_some_and(|c| c.as_bool().is_none()) {
                bail!("a path's point {}: \"corner\" is true (the curve does not round it) or false", i + 1);
            }
            if p.get("wait").is_some_and(|w| !w.as_f64().is_some_and(|w| w > 0.0 && w <= PATH_WAIT)) {
                bail!(
                    "a path's point {}: \"wait\" is the seconds a walker stands there, above 0 to {PATH_WAIT}",
                    i + 1
                );
            }
            if p.get("animation").is_some_and(|a| !a.as_str().is_some_and(game_name_ok)) {
                bail!(
                    "a path's point {}: \"animation\" is the walker's own name for what it does while it waits \
                     (letters, digits and _)",
                    i + 1
                );
            }
            if p.get("face").is_some_and(|a| !degrees_ok(a)) {
                bail!(
                    "a path's point {}: \"face\" is the way it stands there, in degrees about y (-360 to 360)",
                    i + 1
                );
            }
            if p.get("wait").is_none() && (p.get("animation").is_some() || p.get("face").is_some()) {
                bail!("a path's point {}: \"animation\" and \"face\" go with \"wait\"", i + 1);
            }
        }
        let Some(k) = path_point(p) else {
            bail!("a path's point {} is {POINT}", i + 1);
        };
        knots.push(k);
    }
    let n = knots.len();
    for i in 0..if closed { n } else { n - 1 } {
        let j = (i + 1) % n;
        let apart = curve::distance(knots[i].at, knots[j].at);
        if apart < PATH_SPACING {
            bail!(
                "a path's points {} and {} are {:.2} apart: two points that follow each other are at least \
                 {PATH_SPACING} apart",
                i + 1,
                j + 1,
                apart
            );
        }
    }
    let files = path_files(d);
    let id = str_field(d, "id").unwrap_or_default();
    Ok(format!("0x{:016x}", path_hash(&c.mod_id, files.first().map_or("", String::as_str), id)))
}

/// A patrol's gait: "walk" when left out.
pub(super) fn patrol_gait(d: &Json) -> &str {
    str_field(d, "gait").unwrap_or("walk")
}

/// One thing a routine's walker does: a path walked, or a place gone to, from an hour on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Action<'a> {
    /// When it starts, hour and minute (`None`: the one action of a routine, at every hour).
    pub(super) at: Option<(u32, u32)>,
    /// The path walked (its id).
    pub(super) walk: Option<&'a str>,
    /// The place gone to.
    pub(super) go: Option<[f64; 3]>,
    /// How it stands at the place, in degrees about y.
    pub(super) face: Option<f64>,
    /// What it does at the place.
    pub(super) animation: Option<&'a str>,
    /// At a run.
    pub(super) run: bool,
}

/// A time of day: `"6:30"`, `"18:00"` or `"7"`, or a whole number of hours.
fn clock(v: &Json) -> Option<(u32, u32)> {
    if let Some(h) = v.as_f64() {
        return (h.fract() == 0.0 && (0.0..24.0).contains(&h)).then_some((h as u32, 0));
    }
    let (h, m) = v.as_str()?.split_once(':').unwrap_or((v.as_str()?, "0"));
    let digits = |s: &str, max: usize| (1..=max).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit());
    if !digits(h, 2) || !digits(m, 2) {
        return None;
    }
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// A routine's actions in their order (a patrol's one walk, a schedule's `actions`), checked by its declaration.
pub(super) fn routine_actions(kind: Kind, d: &Json) -> Vec<Action<'_>> {
    if kind == Kind::Patrol {
        let run = patrol_gait(d) == "run";
        return vec![Action { at: None, walk: str_field(d, "path"), go: None, face: None, animation: None, run }];
    }
    fn action(a: &Json) -> Action<'_> {
        let go = a.get("go").and_then(Json::as_array).filter(|g| g.len() == 3);
        Action {
            at: a.get("at").and_then(clock),
            walk: str_field(a, "walk"),
            go: go.map(|g| std::array::from_fn(|k| g[k].as_f64().unwrap_or(0.0))),
            face: a.get("face").and_then(Json::as_f64),
            animation: str_field(a, "animation"),
            run: patrol_gait(a) == "run",
        }
    }
    d.get("actions").and_then(Json::as_array).unwrap_or_default().iter().map(action).collect()
}

/// The map file a schedule is in: its placement's, its path's and its places'.
pub(super) fn schedule_file(d: &Json) -> String {
    place_file(str_field(d, "map").unwrap_or_default(), str_field(d, "age") == Some("adult"), Some("static"))
}

/// Whether an actor's kit names the component `stem` (changed, added or taken away).
fn kit_names(d: &Json, stem: &str) -> bool {
    let changed = ["params", "components"]
        .iter()
        .any(|l| d.get(l).and_then(Json::as_object).unwrap_or_default().iter().any(|(k, _)| ref_stem(k) == stem));
    let added = d.get("add").and_then(Json::as_array).unwrap_or_default().iter();
    let removed = d.get("remove").and_then(Json::as_array).unwrap_or_default().iter();
    changed
        || added.filter_map(|a| str_field(a, "ref")).any(|r| ref_stem(r) == stem)
        || removed.filter_map(Json::as_str).any(|r| ref_stem(r) == stem)
}

/// The actor of this mod's that a routine names (a new actor or item, by its game name).
pub(super) fn own_actor<'c>(c: &'c Content, actor: &str) -> Option<&'c Decl> {
    c.decls.iter().find(|e| e.kind.is_actor() && e.name == actor)
}

/// The placement of this mod's that a routine names (by its id).
pub(super) fn own_place<'c>(c: &'c Content, placement: &str) -> Option<&'c Decl> {
    c.decls.iter().find(|e| e.kind == Kind::Place && e.name == placement)
}

/// Who walks a routine (`what`: "a patrol", "a schedule") in the map file `file`: its actor and its placement, the
/// game's or this mod's own (an actor made of a game actor, a placement in that file). The placement's id.
fn walker_ok(c: &Content, d: &Json, what: &str, file: &str, kind: Kind) -> R<String> {
    let Some(actor) = str_field(d, "actor").filter(|a| game_name_ok(a)) else {
        bail!(
            "{what}'s \"actor\" is the actor that is placed there: the game's (Npc_SomeVillager), or one this mod's actor() gave"
        );
    };
    if names_a_word(actor) {
        let Some(own) = own_actor(c, actor) else {
            bail!("{what}'s actor \"{}\" is another mod's: a mod schedules its own and the game's", cut(actor, 63));
        };
        if str_field(&own.json, "from").is_some_and(names_a_word) {
            bail!("{what}'s actor {actor} copies a mod's actor: its schedule is made of a game actor's");
        }
        if kit_names(&own.json, "AISchedule") {
            bail!(
                "{what}'s actor {actor} changes its AISchedule component itself: {what} or its own changes, one of them"
            );
        }
    }
    let Some(id) = str_field(d, "placement").and_then(placement_id) else {
        bail!(
            "{what}'s \"placement\" is the id of the actor's placement in the map: 16 hex digits (as \
             content.read.placements gives it, or content.place)"
        );
    };
    let name = format!("0x{id:016x}");
    if let Some(p) = own_place(c, &name) {
        let placed = str_field(&p.json, "actor").unwrap_or_default();
        if placed != actor {
            bail!("{what}'s placement {name} is this mod's placement of {}, not of {actor}", cut(placed, 63));
        }
        let (age, layer) = (str_field(&p.json, "age"), str_field(&p.json, "layer"));
        let its = place_file(str_field(&p.json, "map").unwrap_or_default(), age == Some("adult"), layer);
        if !matches!(age, Some("child" | "adult")) || its != file {
            bail!(
                "{what}'s placement {name} is not in the map's file of rails ({file}): a placement that walks is \
                 placed with layer \"static\" and one age"
            );
        }
    }
    for e in c.decls.iter().filter(|e| e.kind.is_routine()) {
        if e.name == name {
            bail!("the placement {name} has a patrol or a schedule already: one a placement");
        }
        if str_field(&e.json, "actor") != Some(actor) {
            continue;
        }
        // (the schedule is the actor's: every placement of it has the same day)
        if e.kind != Kind::Patrol || kind != Kind::Patrol {
            bail!("{actor} has a patrol or a schedule already: its schedule is one for all its placements");
        }
        if patrol_gait(&e.json) != patrol_gait(d) {
            bail!(
                "{actor} patrols at a {} already: its schedule is one gait for all its placements",
                patrol_gait(&e.json)
            );
        }
    }
    Ok(name)
}

/// A patrol (`{ path, actor, placement, gait }`): a placed character walking one of the mod's paths at every hour,
/// its actor's schedule made the walk.
fn patrol_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["path", "actor", "placement", "gait"], "a patrol")?;
    let path = str_field(d, "path").and_then(|p| c.decls.iter().find(|e| e.kind == Kind::Path && e.name == p));
    let Some(path) = path else {
        bail!("a patrol's \"path\" is a path's id that content.path gave, declared before it");
    };
    if !matches!(str_field(&path.json, "age"), Some("child" | "adult")) {
        bail!(
            "a patrol's path is of one age (\"child\" or \"adult\"): the placement that walks it is in one of the \
             map's two files"
        );
    }
    if d.get("gait").is_some() && !matches!(str_field(d, "gait"), Some("walk" | "run")) {
        bail!("a patrol's \"gait\" is \"walk\" or \"run\"");
    }
    let file = path_files(&path.json).into_iter().next().unwrap_or_default();
    walker_ok(c, d, "a patrol", &file, Kind::Patrol)
}

/// A schedule (`{ actor, placement, map, age, actions }`): a placed character's day. Each action walks a path or goes
/// to a place, from its hour until the next one's.
fn schedule_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["actor", "placement", "map", "age", "actions"], "a schedule")?;
    if !str_field(d, "map").is_some_and(game_name_ok) {
        bail!("a schedule's \"map\" is a map's name (SomeVillage)");
    }
    if !matches!(str_field(d, "age"), Some("child" | "adult")) {
        bail!("a schedule's \"age\" is \"child\" or \"adult\": the placement is in one of the map's two files");
    }
    let file = schedule_file(d);
    let list = d.get("actions").and_then(Json::as_array).filter(|l| (1..=SCHEDULE_ACTIONS).contains(&l.len()));
    let Some(list) = list else {
        bail!(
            "a schedule's \"actions\" is a list of 1 to {SCHEDULE_ACTIONS} actions: {{ at, walk }} or {{ at, go, face, \
             animation }}"
        );
    };
    let (mut walked, mut places, mut last) = (None::<&str>, 0, None::<(u32, u32)>);
    for (i, a) in list.iter().enumerate() {
        let n = i + 1;
        if a.as_object().is_none() {
            bail!("a schedule's action {n} is {{ at, walk }} or {{ at, go, face, animation }}");
        }
        only(a, &["at", "walk", "go", "face", "animation", "gait"], "a schedule's action")?;
        if a.get("walk").is_some() == a.get("go").is_some() {
            bail!("a schedule's action {n} has \"walk\" (a path) or \"go\" (a place), one of them");
        }
        if a.get("walk").is_some() {
            let path = str_field(a, "walk").and_then(|p| c.decls.iter().find(|e| e.kind == Kind::Path && e.name == p));
            let Some(path) = path else {
                bail!("a schedule's action {n}: \"walk\" is a path's id that content.path gave, declared before it");
            };
            if path_files(&path.json) != [file.as_str()] {
                bail!("a schedule's action {n}: its path is not of the schedule's map and age alone ({file})");
            }
            if walked.is_some_and(|w| w != path.name) {
                bail!("a schedule walks one path, the rail its placement names: action {n} walks another");
            }
            walked = Some(path.name.as_str());
            if a.get("face").is_some() || a.get("animation").is_some() {
                bail!(
                    "a schedule's action {n}: \"face\" and \"animation\" go with \"go\" (a path's points have their own)"
                );
            }
        } else {
            if !number_list(a.get("go"), 3) {
                bail!("a schedule's action {n}: \"go\" is the place it goes to, [x, y, z]");
            }
            places += 1;
            if places > SCHEDULE_PLACES {
                bail!("a schedule goes to at most {SCHEDULE_PLACES} places");
            }
            if a.get("face").is_some_and(|f| !degrees_ok(f)) {
                bail!("a schedule's action {n}: \"face\" is the way it stands there, in degrees about y (-360 to 360)");
            }
            if a.get("animation").is_some_and(|x| !x.as_str().is_some_and(game_name_ok)) {
                bail!(
                    "a schedule's action {n}: \"animation\" is the actor's own name for what it does there (letters, \
                     digits and _)"
                );
            }
        }
        if a.get("gait").is_some() && !matches!(str_field(a, "gait"), Some("walk" | "run")) {
            bail!("a schedule's action {n}: \"gait\" is \"walk\" or \"run\"");
        }
        if list.len() == 1 {
            if a.get("at").is_some() {
                bail!("a schedule of one action holds at every hour: it has no \"at\"");
            }
            continue;
        }
        let Some(at) = a.get("at").and_then(clock) else {
            bail!("a schedule's action {n}: \"at\" is when it starts, as \"6:30\" or \"18:00\" (0:00 to 23:59)");
        };
        if last.is_some_and(|l| at <= l) {
            bail!(
                "a schedule's actions are in the order of their hours: action {n} starts no later than the one before it"
            );
        }
        last = Some(at);
    }
    walker_ok(c, d, "a schedule", &file, Kind::Schedule)
}

/// A tree's source, `AI/<name>.<kind>.ainb`: its `<kind>.ainb` ("action.root.ainb").
fn tree_rest(from: &str) -> Option<&str> {
    let name = from.strip_prefix("AI/")?;
    if name.contains('/') || !from.ends_with(".ainb") || !file_ok(from) {
        return None;
    }
    let dot = name.find('.')?;
    // (the dot after a name of its own, and before ".ainb")
    (dot > 0 && 3 + dot < from.len() - 5).then(|| &name[dot + 1..])
}

fn whole_in(v: &Json, max: f64) -> bool {
    v.as_f64().is_some_and(|n| n >= 0.0 && n < max && n.fract() == 0.0)
}

fn short_name(v: &Json) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty() && s.len() < 128)
}

/// A tree's node: its index (a whole number), its name or a new node's id (a string), or `{"command": its index or
/// name}`.
fn node_ref_ok(v: Option<&Json>) -> bool {
    let Some(v) = v else { return false };
    if v.as_object().is_some() {
        return count(v) == 1 && v.get("command").is_some_and(|c| whole_in(c, 4096.0) || short_name(c));
    }
    whole_in(v, 65536.0) || short_name(v)
}

/// A value of a tree's change: a number, a bool, a string or [x, y, z].
fn value_ok(v: Option<&Json>) -> bool {
    match v {
        Some(Json::Number(_) | Json::String(_) | Json::Bool(_)) => true,
        Some(Json::Array(a)) => a.len() == 3 && a.iter().all(|e| e.as_f64().is_some()),
        _ => false,
    }
}

/// One of a tree's new nodes (its `add[i]`): its fields' shapes (what they name is checked against the player's
/// game's schema when the pack is made).
fn add_ok(d: &Json, i: usize, ids: &mut Vec<String>) -> R {
    const KNOWN: &[&str] = &["id", "kind", "class", "params", "inputs", "children", "cases", "default", "weights"];
    const KINDS: [&str; 5] = ["sequence", "simultaneous", "selector.bool", "selector.int", "selector.random"];
    let w = format!("a tree's add[{i}]");
    if d.as_object().is_none() {
        bail!("{w} is a new node: {{ id, kind or class, ... }}");
    }
    only(d, KNOWN, &w)?;
    let Some(id) = str_field(d, "id").filter(|id| super::id_ok(id)) else {
        bail!("{w} has \"id\": a letter, then letters and digits, at most {ID}");
    };
    if ids.iter().any(|x| x == id) {
        bail!("{w}: the id {id} is there twice");
    }
    ids.push(id.to_owned());
    let k = str_field(d, "kind").and_then(|kind| KINDS.iter().position(|x| *x == kind));
    let (has_kind, has_class) = (d.get("kind").is_some(), d.get("class").is_some());
    if has_kind == has_class
        || (has_kind && k.is_none())
        || (has_class && !str_field(d, "class").is_some_and(|c| !c.is_empty() && c.len() <= 127))
    {
        bail!(
            "{w} has a \"kind\" (sequence, simultaneous, selector.bool, selector.int, selector.random) or a \"class\" \
             (one of the game's), not both"
        );
    }
    for (pk, field) in [(false, "params"), (true, "inputs")] {
        let Some(o) = d.get(field) else { continue };
        let members = o.as_object().unwrap_or_default();
        if o.as_object().is_none() || members.len() > 64 {
            bail!("{w}'s \"{field}\" is an object of at most 64 names and values");
        }
        for (key, v) in members {
            if key.is_empty() || key.len() > 127 || !value_ok(Some(v)) {
                let which = if pk { "input" } else { "parameter" };
                bail!("{w}'s {which} {} is a number, a bool, a string or [x, y, z]", cut(key, 40));
            }
        }
    }
    let (ch, cases, def, weights) = (d.get("children"), d.get("cases"), d.get("default"), d.get("weights"));
    if (cases.is_some() || def.is_some()) && k != Some(3) {
        bail!("{w}: \"cases\" and \"default\" are a selector.int's");
    }
    if weights.is_some() && k != Some(4) {
        bail!("{w}: \"weights\" are a selector.random's");
    }
    match k {
        Some(0 | 1 | 4) => {
            let Some(list) = ch.and_then(Json::as_array).filter(|l| (1..=255).contains(&l.len())) else {
                bail!("{w}'s \"children\" is a list of 1 to 255 nodes");
            };
            if !list.iter().all(|e| node_ref_ok(Some(e))) {
                bail!("{w}'s children are nodes: an index, a name or id, or {{\"command\": n}}");
            }
            if let Some(weights) = weights {
                let ok = weights.as_array().is_some_and(|ws| {
                    ws.len() == list.len() && ws.iter().all(|e| e.as_f64().is_some_and(|n| n > 0.0 && n <= 3.4e38))
                });
                if !ok {
                    bail!("{w}'s \"weights\" are one number above 0 a child");
                }
            }
        }
        Some(2) => {
            let ok = ch.is_some_and(|c| {
                c.as_object().is_some() && count(c) == 2 && node_ref_ok(c.get("true")) && node_ref_ok(c.get("false"))
            });
            if !ok {
                bail!("{w}'s \"children\" is {{ true: <node>, false: <node> }}");
            }
        }
        Some(3) => {
            if ch.is_some() {
                bail!("{w}: a selector.int's children are its \"cases\" and \"default\"");
            }
            let Some(list) =
                cases.and_then(Json::as_array).filter(|l| (1..=254).contains(&l.len()) && node_ref_ok(def))
            else {
                bail!("{w} has \"cases\" (1 to 254 of {{ is, child }}) and \"default\": a node");
            };
            for e in list {
                let is = if e.as_object().is_some() { e.get("is") } else { None };
                let ok = is.and_then(Json::as_f64).is_some_and(|n| n == f64::from(n as i32))
                    && count(e) == 2
                    && node_ref_ok(e.get("child"));
                if !ok {
                    bail!("{w}'s cases are {{ is: <a whole number>, child: <node> }}");
                }
            }
        }
        _ => {
            if let Some(ch) = ch {
                if ch.as_object().is_none() || count(ch) > 16 {
                    bail!("{w}'s \"children\" is an object of its class's slots and nodes");
                }
                if !ch.as_object().unwrap_or_default().iter().all(|(_, e)| node_ref_ok(Some(e))) {
                    bail!("{w}'s children are nodes: an index, a name or id, or {{\"command\": n}}");
                }
            }
        }
    }
    Ok(())
}

fn tree_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["id", "from", "add", "patch"], "a tree")?;
    let Some(rest) = str_field(d, "from").and_then(tree_rest) else {
        bail!("a tree's \"from\" is a behaviour tree of the pack: \"AI/<name>.<kind>.ainb\"");
    };
    let (patch, add) = (d.get("patch"), d.get("add"));
    if patch.is_some_and(|p| p.as_array().is_none_or(|v| v.len() > 256)) {
        bail!("a tree's \"patch\" is a list of at most 256 changes");
    }
    if add.is_some_and(|a| a.as_array().is_none_or(|v| v.len() > crate::ainb::add::ADD_MAX)) {
        bail!("a tree's \"add\" is a list of at most {} new nodes", crate::ainb::add::ADD_MAX);
    }
    let mut ids = Vec::new();
    for (i, o) in add.and_then(Json::as_array).unwrap_or_default().iter().enumerate() {
        add_ok(o, i, &mut ids)?;
    }
    for (i, o) in patch.and_then(Json::as_array).unwrap_or_default().iter().enumerate() {
        patch_op_ok(o, i)?;
    }
    let rest = &rest[..rest.len() - 5];
    let name = format!("{}_{}.{rest}", c.word, str_field(d, "id").unwrap_or_default());
    if name.len() >= NAME {
        bail!("a tree's name would be over 63 bytes: a shorter id");
    }
    Ok(name)
}

/// One change of a tree's "patch".
fn patch_op_ok(o: &Json, i: usize) -> R {
    #[derive(PartialEq)]
    enum Op {
        Param,
        Blackboard,
        Connection,
        Root,
    }
    let op = if o.as_object().is_some() { str_field(o, "op") } else { None };
    let (op, known): (Op, &[&str]) = match op {
        Some("param" | "input") => (Op::Param, &["op", "node", "name", "value"]),
        Some("blackboard") => (Op::Blackboard, &["op", "name", "value"]),
        Some("connection") => (Op::Connection, &["op", "node", "connection", "to"]),
        Some("root") => (Op::Root, &["op", "command", "to"]),
        _ => bail!("a tree's patch[{i}] has \"op\" \"param\", \"input\", \"blackboard\", \"connection\" or \"root\""),
    };
    only(o, known, &format!("a tree's patch[{i}]"))?;
    let valued = op == Op::Param || op == Op::Blackboard;
    if valued && !str_field(o, "name").is_some_and(|n| !n.is_empty() && n.len() <= 127) {
        bail!("a tree's patch[{i}] has \"name\", the parameter's name");
    }
    if (op == Op::Param || op == Op::Connection) && !node_ref_ok(o.get("node")) {
        bail!("a tree's patch[{i}] has \"node\": the node's index, or its name");
    }
    if valued && !value_ok(o.get("value")) {
        bail!("a tree's patch[{i}] has \"value\": a number, a bool, a string or [x, y, z]");
    }
    if op == Op::Connection && !o.get("connection").is_some_and(|l| whole_in(l, 256.0)) {
        bail!("a tree's patch[{i}] has \"connection\": which of the node's links (0, 1...)");
    }
    if op == Op::Root && !o.get("command").is_some_and(|c| whole_in(c, 4096.0) || short_name(c)) {
        bail!("a tree's patch[{i}] has \"command\": the command's index, or its name");
    }
    if (op == Op::Connection || op == Op::Root) && !node_ref_ok(o.get("to")) {
        bail!("a tree's patch[{i}] has \"to\": the node it leads to");
    }
    Ok(())
}

fn text_ok(d: &Json) -> R<String> {
    only(d, &["file", "label", "text"], "a text")?;
    if !str_field(d, "file").is_some_and(|f| file_ok(f) && f.ends_with(".msbt")) {
        bail!("a text's \"file\" is a message file in the archives (ActorMsg/PouchContent.msbt)");
    }
    let Some(label) = str_field(d, "label").filter(|l| !l.is_empty() && l.len() <= 255) else {
        bail!("a text's \"label\" is 1 to 255 bytes");
    };
    if !label_ok(label) {
        bail!("a text's label holds a character a label does not");
    }
    if d.get("text").is_none() {
        bail!("a text has \"text\"");
    }
    localized_ok(d.get("text"), "a text's text")?;
    Ok(cut(label, NAME - 1).to_owned())
}

/// A new message file (content.messages): "file" `<folder>/<name>.msbt` (a folder of letters, digits and _, at most 20;
/// the name an id), made `<folder>/<word>_<name>.msbt`; "labels" 1 to 1024 labels and their texts.
fn messages_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["file", "labels"], "a message file")?;
    let parts = str_field(d, "file").and_then(|f| {
        let (folder, rest) = f.split_once('/')?;
        let leaf = rest.strip_suffix(".msbt")?;
        let ok = !folder.is_empty()
            && folder.len() <= 20
            && leaf.len() <= ID
            && folder.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && super::id_ok(leaf);
        ok.then_some((folder, leaf))
    });
    let Some((folder, leaf)) = parts else {
        bail!(
            "a message file's \"file\" is <folder>/<name>.msbt: a folder of letters, digits and _ (at most 20), a name \
             of a letter, then letters and digits (at most {ID}): EventFlowMsg/Signs.msbt"
        );
    };
    let name = cut(&format!("{folder}/{}_{leaf}.msbt", c.word), NAME - 1).to_owned();
    if c.decls.iter().any(|e| e.kind == Kind::Messages && e.name == name) {
        bail!("the message file {name} is this mod's already (content.text adds labels to it)");
    }
    let labels = d.get("labels").and_then(Json::as_object).filter(|l| (1..=1024).contains(&l.len()));
    let Some(labels) = labels else {
        bail!("a message file's \"labels\" is an object of 1 to 1024 labels and their texts: {{ \"Hello\": \"Hi!\" }}");
    };
    for (k, m) in labels {
        if !label_ok(k) {
            bail!("a message file's label \"{}\" is not 1 to 255 bytes of text a label holds", cut(k, 60));
        }
        localized_ok(Some(m), &format!("the text of {}", cut(k, 60)))?;
    }
    Ok(name)
}

/// A sound: one of the game's streams (`Sound/Resource/Stream/<replace>.bwav`) in place of which the mod's file plays.
fn sound_ok(c: &Content, d: &Json) -> R<String> {
    only(d, &["replace", "file", "loop", "loopStart"], "a sound")?;
    let Some(replace) = str_field(d, "replace").filter(|r| game_name_ok(r)) else {
        bail!(
            "a sound's \"replace\" is the name of one of the game's streams, its file in Sound/Resource/Stream without \
             .bwav: letters, digits and '_', at most {}",
            NAME - 1
        );
    };
    if !str_field(d, "file").is_some_and(|f| file_ok(f) && (f.ends_with(".ogg") || f.ends_with(".wav"))) {
        bail!("a sound's \"file\" is an .ogg or .wav file in the mod's folder (\"music/theme.ogg\")");
    }
    let (looped, start) = (d.get("loop"), d.get("loopStart"));
    if looped.is_some_and(|l| l.as_bool().is_none()) {
        bail!("a sound's \"loop\" is true or false (left out: as the game's stream does)");
    }
    if start.is_some_and(|s| !s.as_f64().is_some_and(|n| (0.0..1200.0).contains(&n))) {
        bail!("a sound's \"loopStart\" is where its loop starts, in seconds from its start: 0 to 1200");
    }
    if start.is_some() && looped == Some(&Json::Bool(false)) {
        bail!("a sound with \"loop\": false has no \"loopStart\"");
    }
    if c.decls.iter().any(|e| e.kind == Kind::Sound && e.name == replace) {
        bail!("the stream {replace} is this mod's sound already");
    }
    Ok(replace.to_owned())
}

/// A flag: its op of a flags patch, read by [`crate::patch::check`], so the stage and the patch have one rule.
fn flag_ok(c: &Content, src: Src<'_>) -> Result<String, DeclareError> {
    let d = src.json;
    let invalid = |why: String| DeclareError::Invalid { why };
    only(d, &["id", "kind", "default", "values", "reset", "saved", "bind"], "a flag").map_err(invalid)?;
    let id = str_field(d, "id").unwrap_or_default();
    if let Some(bind) = d.get("bind") {
        if !bind.as_str().is_some_and(|b| super::BINDS.contains(&b)) {
            return Err(invalid(format!(
                "a flag's \"bind\" is one of {} (what Claysong keeps it set to)",
                super::BINDS.iter().map(|b| format!("\"{b}\"")).collect::<Vec<_>>().join(", ")
            )));
        }
        if str_field(d, "kind") != Some("bool") {
            return Err(invalid("a flag with \"bind\" is a bool (Claysong sets it true or false)".to_owned()));
        }
    }
    let mut name = format!("{}.{id}", c.word);
    let saved = d.get("saved");
    if saved.is_some_and(|s| s.as_bool().is_none()) {
        return Err(invalid("a flag's \"saved\" is true (kept in the save) or false".to_owned()));
    }
    let keep = saved == Some(&Json::Bool(true));
    if str_field(d, "kind") == Some("bool64") {
        // (a placement's done flag: its key the mod's placement of the same id)
        if !keep {
            return Err(invalid(
                "a bool64 flag is a placement's, which the game keeps in the save: it says \"saved\": true".to_owned(),
            ));
        }
        let Some(place) = c.decls.iter().find(|e| e.kind == Kind::Place && e.id == id) else {
            return Err(invalid(
                "a bool64 flag is the done flag of one of this mod's placements: its \"id\" is a placement's \
                 (content.place), declared before it"
                    .to_owned(),
            ));
        };
        name.clone_from(&place.name);
    } else if keep {
        return Err(invalid(
            "a flag: only a bool64 flag (a placement's) is saved yet: a saved flag of another kind would move the \
             offsets of the save (docs/modding/content.md#saved-flags)"
                .to_owned(),
        ));
    }
    if keep && !c.saved_allowed {
        return Err(DeclareError::NeedsSaveFlags { patch: false });
    }
    let mut b = super::outputs::Buf::default();
    b.s("{\"target\": \"x\", \"flags\": [");
    super::outputs::flag_op(&mut b, src, &name);
    b.s("]}");
    if let Err(e) = crate::patch::check(&b.0) {
        let why = e.to_string();
        let why = why.strip_prefix("op 1: ").unwrap_or(&why);
        return Err(invalid(format!("a flag: {why}")));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_rules() {
        assert!(game_name_ok("Obj_Jar_A_01"));
        assert!(!game_name_ok("a-b"));
        assert!(!game_name_ok(&"a".repeat(64)));
        assert!(file_ok("models/x.bfres.zs"));
        for bad in ["", "/a", "a//b", "a/", "a/./b", "a/../b", "a\\b", "c:/x", "a\"b"] {
            assert!(!file_ok(bad), "{bad}");
        }
        assert_eq!(ref_stem("LifeRef"), "Life");
        assert_eq!(ref_stem("Ref"), "Ref");
        assert!(script_name_ok("mymod.Flee"));
        assert!(!script_name_ok("mymod."));
        assert!(!script_name_ok("Flee"));
        assert!(!script_name_ok("my.9x"));
        assert!(texture_name_ok("Mt_Body.Alb-1"));
        assert!(!texture_name_ok("123"));
        assert!(names_a_word("Obj_M1234abcd_X"));
        assert!(names_a_word("M1234abcd"));
        assert!(!names_a_word("Obj_M1234ABCD_X"));
        assert!(!names_a_word("ObjM1234abcd"));
        assert!(!names_a_word("Obj_M1234abc"));
        assert_eq!(placement_id("0x00a1b2c3d4e5f607"), Some(0x00a1_b2c3_d4e5_f607));
        assert_eq!(placement_id("00A1B2C3D4E5F607"), Some(0x00a1_b2c3_d4e5_f607));
        assert_eq!(placement_id("0x0000000000000000"), None);
        assert_eq!(placement_id("0x123"), None);
        assert!(change_file_ok("Banc/Field/Field_Child_Dynamic.bcett.byml.zs"));
        assert!(!change_file_ok("Banc/Field/_Dynamic.bcett.byml.zs"));
        assert!(!change_file_ok("Banc/Fi/eld/x_Static.bcett.byml.zs"));
        assert_eq!(tree_rest("AI/Enemy_Test.action.root.ainb"), Some("action.root.ainb"));
        assert_eq!(tree_rest("AI/Enemy.ainb"), None);
        assert_eq!(tree_rest("AI/.x.ainb"), None);
    }

    #[test]
    fn a_placement_of_another_mods_actor_is_refused() {
        let mut c = Content::new("a/b", "");
        let e = c
            .declare("place", br#"{"id": "P", "map": "Field", "actor": "Obj_M00000000_X", "position": [0, 0, 0]}"#)
            .unwrap_err();
        assert!(e.to_string().contains("is another mod's"), "{e}");
        let own = format!("Obj_{}_X", c.word());
        let def = format!(r#"{{"id": "P", "map": "Field", "actor": "{own}", "position": [0, 0, 0]}}"#);
        assert!(c.declare("place", def.as_bytes()).is_ok(), "its own word");
    }

    #[test]
    fn a_path_and_its_patrol() {
        let mut c = Content::new("a/b", "");
        let loop_def = br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
            "points": [[0, 0, 0], {"at": [8, 0, 0], "corner": true}, [8, 1, 6], [0, 0, 6]]}"#;
        let rail = c.declare("path", loop_def).unwrap();
        let file = "Banc/Village/Village_Adult_Static.bcett.byml.zs";
        assert_eq!(rail, format!("0x{:016x}", path_hash("a/b", file, "Loop")));
        assert_eq!(c.declare("path", loop_def).unwrap_err().to_string(), "the id \"Loop\" is this mod's path already");
        let bad = |c: &mut Content, def: &str| c.declare("path", def.as_bytes()).unwrap_err().to_string();
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "points": [[0, 0, 0], [0.3, 0, 0.4]]}"#),
            "a path's points 1 and 2 are 0.50 apart: two points that follow each other are at least 0.65 apart"
        );
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "closed": true, "points": [[0, 0, 0], [4, 0, 0]]}"#),
            "a path has 2 to 64 points (a closed one 3 or more)"
        );
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "points": [[0, 0, 0], {"at": [4, 0], "corner": true}]}"#),
            "a path's point 2 is [x, y, z], or { at: [x, y, z], corner, wait, animation, face }"
        );
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "points": [[0, 0, 0], {"at": [4, 0, 0], "face": 90}]}"#),
            "a path's point 2: \"animation\" and \"face\" go with \"wait\""
        );
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "points": [[0, 0, 0], {"at": [4, 0, 0], "wait": 0}]}"#),
            "a path's point 2: \"wait\" is the seconds a walker stands there, above 0 to 3600"
        );
        let stops = c
            .declare(
                "path",
                br#"{"id": "Stops", "map": "Village", "age": "adult", "points": [[0, 0, 0],
                    {"at": [4, 0, 0], "wait": 2.5, "animation": "Act_LookAround", "face": -90}]}"#,
            )
            .map(|_| path_stops(&c.decls.last().unwrap().json));
        assert_eq!(
            stops.unwrap(),
            [None, Some(Stop { wait: 2.5, animation: Some("Act_LookAround"), face: Some(-90.0) })]
        );
        assert_eq!(
            bad(&mut c, r#"{"id": "A", "map": "Village", "points": [[0, 0, 0], [4, 0, 0]], "curve": "round"}"#),
            "a path's \"curve\" is \"smooth\" (a curve through its points) or \"straight\""
        );
        // a closed path's last point and its first are two that follow each other
        assert!(
            bad(
                &mut c,
                r#"{"id": "A", "map": "Village", "closed": true, "points": [[0, 0, 0], [4, 0, 0], [0.1, 0, 0]]}"#
            )
            .starts_with("a path's points 3 and 1 are 0.10 apart")
        );

        let patrol = |rail: &str, more: &str| {
            format!(r#"{{"path": "{rail}", "actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607"{more}}}"#)
        };
        let id = c.declare("patrol", patrol(&rail, "").as_bytes()).unwrap();
        assert_eq!(id, "0x00a1b2c3d4e5f607");
        let bad = |c: &mut Content, def: String| c.declare("patrol", def.as_bytes()).unwrap_err().to_string();
        assert_eq!(
            bad(&mut c, patrol(&rail, "")),
            "the placement 0x00a1b2c3d4e5f607 has a patrol or a schedule already: one a placement"
        );
        assert_eq!(
            bad(&mut c, patrol("0x0000000000000001", "")),
            "a patrol's \"path\" is a path's id that content.path gave, declared before it"
        );
        assert_eq!(bad(&mut c, patrol(&rail, r#", "gait": "hop""#)), "a patrol's \"gait\" is \"walk\" or \"run\"");
        let other = patrol(&rail, r#", "gait": "run""#).replace("00a1b2c3d4e5f607", "00a1b2c3d4e5f608");
        assert_eq!(
            bad(&mut c, other),
            "Npc_Villager patrols at a walk already: its schedule is one gait for all its placements"
        );
        let other = patrol(&rail, "").replace("Npc_Villager", "Npc_M00000000_Theirs");
        assert!(bad(&mut c, other).contains("is another mod's: a mod schedules its own and the game's"));
        let both = c.declare("path", br#"{"id": "Both", "map": "Village", "points": [[0, 0, 0], [4, 0, 0]]}"#).unwrap();
        assert!(bad(&mut c, patrol(&both, "")).starts_with("a patrol's path is of one age"));
    }

    #[test]
    fn a_schedule_by_the_hour() {
        let mut c = Content::new("a/b", "");
        let path = br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
            "points": [[0, 0, 0], [8, 0, 0], [8, 0, 6]]}"#;
        let rail = c.declare("path", path).unwrap();
        let day = |actions: &str| {
            format!(
                r#"{{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
                    "actions": [{actions}]}}"#
            )
        };
        let bad =
            |c: &mut Content, actions: &str| c.declare("schedule", day(actions).as_bytes()).unwrap_err().to_string();
        let walk = format!(r#"{{"at": "6:00", "walk": "{rail}"}}"#);
        assert_eq!(
            bad(&mut c, &format!(r#"{walk}, {{"at": "5:30", "go": [1, 0, 1]}}"#)),
            "a schedule's actions are in the order of their hours: action 2 starts no later than the one before it"
        );
        assert_eq!(
            bad(&mut c, &format!(r#"{walk}, {{"go": [1, 0, 1]}}"#)),
            "a schedule's action 2: \"at\" is when it starts, as \"6:30\" or \"18:00\" (0:00 to 23:59)"
        );
        assert_eq!(
            bad(&mut c, r#"{"at": "6:00", "go": [1, 0, 1]}"#),
            "a schedule of one action holds at every hour: it has no \"at\""
        );
        assert_eq!(
            bad(&mut c, &format!(r#"{{"at": 6, "walk": "{rail}", "go": [1, 0, 1]}}, {walk}"#)),
            "a schedule's action 1 has \"walk\" (a path) or \"go\" (a place), one of them"
        );
        assert_eq!(
            bad(&mut c, &format!(r#"{{"at": 6, "walk": "{rail}", "face": 90}}, {{"at": 7, "go": [1, 0, 1]}}"#)),
            "a schedule's action 1: \"face\" and \"animation\" go with \"go\" (a path's points have their own)"
        );
        let id = c
            .declare(
                "schedule",
                day(&format!(
                    r#"{walk}, {{"at": "12:30", "go": [1, 0, 1], "face": 90, "animation": "Act_Think_Wait"}},
                       {{"at": 20, "go": [3, 0, 3], "gait": "run"}}"#
                ))
                .as_bytes(),
            )
            .unwrap();
        assert_eq!(id, "0x00a1b2c3d4e5f607");
        let actions = routine_actions(Kind::Schedule, &c.decls.last().unwrap().json);
        assert_eq!(actions.iter().map(|a| a.at).collect::<Vec<_>>(), [Some((6, 0)), Some((12, 30)), Some((20, 0))]);
        assert_eq!(actions[0].walk, Some(rail.as_str()));
        assert_eq!(
            (actions[1].go, actions[1].face, actions[1].animation),
            (Some([1.0, 0.0, 1.0]), Some(90.0), Some("Act_Think_Wait"))
        );
        assert!(actions[2].run && !actions[1].run);
        // (the schedule is the actor's: no patrol of it beside)
        let patrol = format!(r#"{{"path": "{rail}", "actor": "Npc_Villager", "placement": "00a1b2c3d4e5f608"}}"#);
        assert_eq!(
            c.declare("patrol", patrol.as_bytes()).unwrap_err().to_string(),
            "Npc_Villager has a patrol or a schedule already: its schedule is one for all its placements"
        );
        assert_eq!(clock(&Json::String("7".to_owned())), Some((7, 0)));
        assert_eq!(clock(&Json::String("24:00".to_owned())), None);
        assert_eq!(clock(&Json::String("6:5x".to_owned())), None);
        assert_eq!(clock(&Json::Number(6.5)), None);
    }

    #[test]
    fn a_mods_own_actor_and_placement_walk() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let actor = c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager"}"#).unwrap();
        let place = |c: &mut Content, id: &str, more: &str| {
            let def = format!(r#"{{"id": "{id}", "map": "Village", "actor": "{actor}", "position": [1, 0, 2]{more}}}"#);
            c.declare("place", def.as_bytes()).unwrap()
        };
        let patrol = |placement: &str, actor: &str| {
            format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "{placement}"}}"#)
        };
        let bad = |c: &mut Content, def: String| c.declare("patrol", def.as_bytes()).unwrap_err().to_string();
        let dynamic = place(&mut c, "Dyn", r#", "age": "adult""#);
        assert!(
            bad(&mut c, patrol(&dynamic, &actor)).contains("is not in the map's file of rails"),
            "the dynamic layer"
        );
        let both = place(&mut c, "Both", r#", "layer": "static""#);
        assert!(bad(&mut c, patrol(&both, &actor)).contains("is not in the map's file of rails"), "both ages");
        let placed = place(&mut c, "Post", r#", "age": "adult", "layer": "static""#);
        assert!(bad(&mut c, patrol(&placed, "Npc_Villager")).contains("is this mod's placement of"));
        assert_eq!(c.declare("patrol", patrol(&placed, &actor).as_bytes()).unwrap(), placed);
        // (an actor that changes its schedule itself, or copies a mod's actor)
        let own = c
            .declare("actor", br#"{"id": "Odd", "from": "Npc_Villager", "components": {"AISchedule": {"A": 1}}}"#)
            .unwrap();
        assert!(bad(&mut c, patrol("00a1b2c3d4e5f607", &own)).contains("changes its AISchedule component itself"));
        let copy = c.declare("actor", format!(r#"{{"id": "Copy", "from": "{actor}"}}"#).as_bytes()).unwrap();
        assert!(bad(&mut c, patrol("00a1b2c3d4e5f607", &copy)).contains("copies a mod's actor"));
    }

    #[test]
    fn a_kit_names_each_component_once() {
        let mut c = Content::new("a/b", "");
        let e = c
            .declare("actor", br#"{"id": "A", "from": "Obj_X", "params": {"Life": {"Max": 1}}, "remove": ["LifeRef"]}"#)
            .unwrap_err();
        assert_eq!(e.to_string(), "an actor names the component Life twice");
    }
}
