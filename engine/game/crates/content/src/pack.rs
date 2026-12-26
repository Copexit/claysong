//! A new actor's pack, made from a copy of the pack of the actor it copies: the content stage's pack specs
//! (`packs/<name>.txt`, written by [`crate::plan`]) turned into the pack the game loads. Ported from
//! `host/mod_content_pack.c` (and the declarations of `host/mod_content.h` it implements).
//!
//! What the game's packs say, read on the player's PC (docs/dev/reference/actor-components.md):
//!
//! - An actor's entry point is `Actor/<name>.engine__actor__ActorParam.bgyml`: `"$parent"`
//!   (`Work/Actor/<parent>...gyml`) and `"Components"`, each reference's value `"?<member path>"` (the `?` on almost
//!   every one) or `""` (the game's own way to take a parent's component away: some 1,900 of the game's ActorParams do
//!   it).
//! - A component file has a `"$parent"` of its own, and values that name other files as `"Work/<path>.gyml"`: the
//!   member `<path>.bgyml` of the same pack (LifeParam's `"LifeParameters"`, where an enemy's MaxLife is).
//!
//! A component change's path may go through such a reference (`"LifeParameters/MaxLife"`): the file it names is copied
//! under the new actor's name, the change made there, and the copy's reference names the copy.
//!
//! **A spec.** Text, a line a fact: `claysong content pack 1` first, then `name <name>`, `from <actor>`, and lines
//! `component <ref> <patch file>`, `add-file <ref> <member>`, `add-from <ref> <actor>`, `remove <ref>`,
//! `tree <id> <spec file> <member>`, plus `model ...`, `game-model ...`, `skin-model <project>` and
//! `skin <texture> <format> <file>` lines that other steps read. A line is at most 699 bytes (the rest is cut, as the
//! C cut it: the stage writes none so long).
//!
//! **Reading the stage's files.** The builder reads what a spec names through a reader the caller gives (`rel` to
//! bytes, `None` when there is none): a patch file by its path in the stage's folder, `"pack:<actor>"` that actor's
//! pack (decompressed) for an `add-from`, and `"schema:ainb"` the player's game's tree schema for a tree that adds
//! nodes ([`crate::ainb`]).
//!
//! The behaviour-tree lines (`tree`) are Phase 5's behaviour-tree calls: ported from C that never ran in the game.

use crate::ainb::{self, Ainb};
use crate::assets::{self, SkinFormat, SkinTexture};
use crate::bin::lossy;
use crate::byml::{Dict, Document, Node};
use crate::patch::{self, OpKind, Patch, PatchOp, PatchUse, Relative};
use crate::sarc::{self, Put, PutStatus};

/// A reader of the stage's files (see the module's doc): a file's bytes by its name, `None` when there is none.
pub type Read<'r> = dyn FnMut(&str) -> Option<Vec<u8>> + 'r;

/// Bytes of a game name's buffer in the C, its NUL included: a name is at most 63 bytes.
const NAME: usize = 64;
/// Component lines of one spec, at most (twice this many lines of every kind together).
const COMPONENTS: usize = 64;
/// Parents followed up a file's `$parent` chain, at most.
const CHAIN: usize = 16;
/// Files one pack changes or adds, at most.
const PUTS: usize = 512;
/// Files a change's path may go through, at most.
const FOLLOW_DEPTH: usize = 4;
/// Bytes of a spec's line kept (the rest is cut).
const LINE: usize = 700;
/// The pack's largest size.
const PACK_MAX: usize = 256 << 20;

/// Why a pack (or one of the spec's facts) could not be made. Each message is the C's.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PackError {
    /// The spec is not one.
    #[error("not a pack spec")]
    NotSpec,
    /// The copied pack lacks the copied actor's ActorParam.
    #[error("the pack of the actor it copies has no {param} to copy")]
    NoActorParam {
        /// The member looked for.
        param: String,
    },
    /// A changed game actor's ActorParam holds a Components that is no dictionary.
    #[error("{actor}'s ActorParam has Components that are no dictionary")]
    ComponentsNotDict {
        /// The actor.
        actor: String,
    },
    /// A changed game actor's ActorParam is no dictionary (the C wrote its Components into such a file wrongly).
    #[error("{actor}'s ActorParam is no dictionary")]
    ActorParamNotDict {
        /// The actor.
        actor: String,
    },
    /// The copied actor has no such component.
    #[error("{actor} has no component {reference} (in its parameters or its parents')")]
    NoComponent {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
    },
    /// A removal of a component the actor's own behaviour trees use.
    #[error(
        "{actor}'s component {reference} cannot be taken away: its behaviour ({file}) has the node {node}, which uses it"
    )]
    RemoveUsed {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
        /// The tree's member.
        file: String,
        /// The node's name.
        node: String,
    },
    /// An `add-file` of a member the pack lacks.
    #[error("{actor}'s pack has no {member} for {reference} (copy one from another actor: \"from\")")]
    NoAddFile {
        /// The actor copied.
        actor: String,
        /// The member.
        member: String,
        /// The reference.
        reference: String,
    },
    /// An `add-from` of an actor whose pack cannot be read.
    #[error("{donor} (whose {reference} is copied) has no pack this can read")]
    NoDonorPack {
        /// The actor copied from.
        donor: String,
        /// The reference.
        reference: String,
    },
    /// An `add-from` of a component the donor lacks.
    #[error("{donor} has no component {reference} to copy")]
    NoDonorComponent {
        /// The actor copied from.
        donor: String,
        /// The reference.
        reference: String,
    },
    /// A file a copied component needs is not in the donor's pack.
    #[error("{member} is not in the pack it is copied from")]
    NotInDonor {
        /// The member.
        member: String,
    },
    /// The component a reference names is not in the pack.
    #[error("{actor}'s component {reference} ({member}) cannot be read from its pack or RomFS")]
    ComponentNotInPack {
        /// The actor copied.
        actor: String,
        /// The reference.
        reference: String,
        /// The member it names.
        member: String,
    },
    /// A component's changes are not a patch file (`why`: the patch's reason, or "cannot be read").
    #[error("the changes of {reference}: {why}")]
    Changes {
        /// The reference.
        reference: String,
        /// Why.
        why: String,
    },
    /// A component's member has no type after its name.
    #[error("{actor}'s component {member} has no type in its name")]
    NoType {
        /// The actor copied.
        actor: String,
        /// The member.
        member: String,
    },
    /// A changed component's new name is too long for its reference.
    #[error("{name}'s name is too long")]
    NameTooLong {
        /// The name.
        name: String,
    },
    /// Two lines set one reference.
    #[error("the component {reference} is changed twice, or out of memory")]
    ChangedTwice {
        /// The reference.
        reference: String,
    },
    /// A tree's spec file cannot be read.
    #[error("the tree {tree}'s changes cannot be read")]
    TreeUnreadable {
        /// The tree's id.
        tree: String,
    },
    /// A tree could not be made ([`crate::ainb::tree`]'s reason).
    #[error("the tree {tree}: {why}")]
    Tree {
        /// The tree's id.
        tree: String,
        /// Why.
        why: String,
    },
    /// Two changes would make one file.
    #[error("{name} would be made twice (two changes name one file)")]
    MadeTwice {
        /// The member.
        name: String,
    },
    /// More files than [`PUTS`].
    #[error("more than 512 files changed")]
    TooManyFiles,
    /// A changed file would be over BYML's size.
    #[error("{name} would be too large")]
    FileTooLarge {
        /// The member.
        name: String,
    },
    /// One change did not apply (`why`: the patch's or the relative change's reason).
    #[error("{what}'s change {path}: {why}")]
    Change {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// Why.
        why: String,
    },
    /// A change's path goes through more than [`FOLLOW_DEPTH`] files.
    #[error("{what}'s change {path} goes through more than 4 files")]
    TooDeep {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
    },
    /// A change goes through a reference whose file name this does not copy.
    #[error("{what}'s change {path}: {target} is no file name this copies")]
    NotCopyable {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The reference's text (its first 200 bytes).
        target: String,
    },
    /// A change goes through a reference to a file the pack lacks.
    #[error("{what}'s change {path}: {member} (which {via} names) is not in the pack")]
    ThroughNotInPack {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The member named.
        member: String,
        /// The key naming it.
        via: String,
    },
    /// A parent's reference could not be set in the copy.
    #[error("{what}'s change {path}: its reference {reference} cannot be set in the copy")]
    RefNotSet {
        /// The file or reference changed.
        what: String,
        /// The change's path.
        path: String,
        /// The key of the reference.
        reference: String,
    },
    /// The copied pack is not an archive [`crate::sarc::put`] takes.
    #[error("the copied pack is not an archive this reads")]
    PackUnreadable,
    /// The pack would be over 256 MiB, or larger than what it is made of.
    #[error("the pack would be too large")]
    PackTooLarge,
    /// Nothing went into the pack.
    #[error("nothing was put in")]
    NothingPut,
    /// A file could not go into the pack by its name.
    #[error("{name} could not go into the pack (its name)")]
    NotPut {
        /// The member.
        name: String,
    },
    /// A spec's skin lines are not ones this reads.
    #[error("the skin is not a pack spec's")]
    BadSkin,
    /// [`component`]: the actor has no such component.
    #[error("{actor} has no component {reference}")]
    NoSuchComponent {
        /// The actor.
        actor: String,
        /// The reference.
        reference: String,
    },
    /// [`component`]: the actor takes its parent's component away.
    #[error("{actor} takes its parent's {reference} away")]
    TakenAway {
        /// The actor.
        actor: String,
        /// The reference, as the actor names it.
        reference: String,
    },
    /// [`component`]: the component's file is not in the pack.
    #[error("{actor}'s {reference} ({member}) is not in its pack")]
    NotInItsPack {
        /// The actor.
        actor: String,
        /// The reference, as the actor names it.
        reference: String,
        /// The member.
        member: String,
    },
}

impl PackError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            PackError::NotSpec => "pack.not_spec",
            PackError::NoActorParam { .. } => "pack.no_actor_param",
            PackError::ComponentsNotDict { .. } => "pack.components_not_dict",
            PackError::ActorParamNotDict { .. } => "pack.actor_param_not_dict",
            PackError::NoComponent { .. } => "pack.no_component",
            PackError::RemoveUsed { .. } => "pack.remove_used",
            PackError::NoAddFile { .. } => "pack.no_add_file",
            PackError::NoDonorPack { .. } => "pack.no_donor_pack",
            PackError::NoDonorComponent { .. } => "pack.no_donor_component",
            PackError::NotInDonor { .. } => "pack.not_in_donor",
            PackError::ComponentNotInPack { .. } => "pack.component_not_in_pack",
            PackError::Changes { .. } => "pack.changes",
            PackError::NoType { .. } => "pack.no_type",
            PackError::NameTooLong { .. } => "pack.name_too_long",
            PackError::ChangedTwice { .. } => "pack.changed_twice",
            PackError::TreeUnreadable { .. } => "pack.tree_unreadable",
            PackError::Tree { .. } => "pack.tree",
            PackError::MadeTwice { .. } => "pack.made_twice",
            PackError::TooManyFiles => "pack.too_many_files",
            PackError::FileTooLarge { .. } => "pack.file_too_large",
            PackError::Change { .. } => "pack.change",
            PackError::TooDeep { .. } => "pack.too_deep",
            PackError::NotCopyable { .. } => "pack.not_copyable",
            PackError::ThroughNotInPack { .. } => "pack.through_not_in_pack",
            PackError::RefNotSet { .. } => "pack.ref_not_set",
            PackError::PackUnreadable => "pack.pack_unreadable",
            PackError::PackTooLarge => "pack.pack_too_large",
            PackError::NothingPut => "pack.nothing_put",
            PackError::NotPut { .. } => "pack.not_put",
            PackError::BadSkin => "pack.bad_skin",
            PackError::NoSuchComponent { .. } => "pack.no_such_component",
            PackError::TakenAway { .. } => "pack.taken_away",
            PackError::NotInItsPack { .. } => "pack.not_in_its_pack",
        }
    }
}

// ---- the spec

/// What a spec line asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    /// `component <ref> <patch file>`: the copied actor's component, changed.
    Component,
    /// `add-file <ref> <member>`: a reference to a component file of the pack.
    AddFile,
    /// `add-from <ref> <actor>`: that actor's component, copied from its pack.
    AddFrom,
    /// `remove <ref>`: the reference set to "".
    Remove,
    /// `tree <id> <spec file> <member>`: a behaviour tree copied and changed.
    Tree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    kind: LineKind,
    /// The reference (a tree's id); under 80 bytes.
    reference: String,
    /// The patch file, the member, the donor actor, the tree's spec file.
    arg: String,
    /// A tree's member, the rest of its line.
    arg2: String,
}

/// A pack spec read: the actor's name, the actor it copies, and its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// The new actor's game name (the changed actor's, for a game actor changed in place).
    pub name: String,
    /// The actor it copies.
    pub from: String,
    lines: Vec<Line>,
}

/// The spec's lines, each cut to [`LINE`] - 1 bytes as the C cut them; `None` for one that is not UTF-8 then.
fn spec_lines(text: &[u8]) -> impl Iterator<Item = Option<&str>> {
    // (split as the C split it: a last line with no '\n' after it counts, an empty text has none)
    let mut rest = Some(text).filter(|t| !t.is_empty());
    std::iter::from_fn(move || {
        let t = rest?;
        let (line, after) = match t.iter().position(|&c| c == b'\n') {
            Some(e) => (&t[..e], Some(&t[e + 1..]).filter(|a| !a.is_empty())),
            None => (t, None),
        };
        rest = after;
        Some(std::str::from_utf8(&line[..line.len().min(LINE - 1)]).ok())
    })
}

impl Spec {
    /// A spec's text read, `None` when it is not one: a first line other than `claysong content pack 1`, a name or
    /// from of 64 bytes or more (or none), more than 128 lines of the kinds above, a line missing its parts, a part
    /// of 300 bytes or more, a reference of 80 or more. Other lines (`model ...`, `skin ...`) are passed over.
    #[must_use]
    pub fn parse(text: &[u8]) -> Option<Spec> {
        const KINDS: [(&str, LineKind, usize); 5] = [
            ("component ", LineKind::Component, 2),
            ("add-file ", LineKind::AddFile, 2),
            ("add-from ", LineKind::AddFrom, 2),
            ("remove ", LineKind::Remove, 1),
            ("tree ", LineKind::Tree, 3),
        ];
        let mut lines = spec_lines(text);
        if lines.next()?? != "claysong content pack 1" {
            return None;
        }
        let mut s = Spec { name: String::new(), from: String::new(), lines: Vec::new() };
        for line in lines {
            let line = line?;
            if let Some(v) = line.strip_prefix("name ") {
                if v.len() >= NAME {
                    return None;
                }
                s.name = v.to_owned();
                continue;
            }
            if let Some(v) = line.strip_prefix("from ") {
                if v.len() >= NAME {
                    return None;
                }
                s.from = v.to_owned();
                continue;
            }
            let Some(&(word, kind, nargs)) = KINDS.iter().find(|(w, _, _)| line.starts_with(w)) else { continue };
            if s.lines.len() == COMPONENTS * 2 {
                return None;
            }
            let mut p = &line[word.len()..];
            let mut a: [String; 3] = Default::default();
            for (i, slot) in a.iter_mut().enumerate().take(nargs) {
                // (each part up to the next space; the last one is the rest of the line)
                let end = if i + 1 < nargs { p.find(' ')? } else { p.len() };
                if end == 0 || end >= 300 {
                    return None;
                }
                *slot = p[..end].to_owned();
                p = p.get(end + 1..).unwrap_or("");
            }
            let [reference, arg, arg2] = a;
            if reference.len() >= 80 {
                return None;
            }
            s.lines.push(Line { kind, reference, arg, arg2 });
        }
        (!s.name.is_empty() && !s.from.is_empty()).then_some(s)
    }

    /// The actors whose packs the spec copies components from (its `add-from` lines), each once, in order (each name
    /// cut to 63 bytes).
    #[must_use]
    pub fn donors(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in self.lines.iter().filter(|l| l.kind == LineKind::AddFrom) {
            let name = cut(&l.arg, NAME - 1);
            if !out.iter().any(|o| o == name) {
                out.push(name.to_owned());
            }
        }
        out
    }
}

/// A spec's name and from, `None` when it is not a pack spec.
#[must_use]
pub fn names(spec: &[u8]) -> Option<(String, String)> {
    Spec::parse(spec).map(|s| (s.name, s.from))
}

/// The actors whose packs the spec copies components from (see [`Spec::donors`]); none when it is not a spec.
#[must_use]
pub fn donors(spec: &[u8]) -> Vec<String> {
    Spec::parse(spec).map(|s| s.donors()).unwrap_or_default()
}

/// A spec's skin: the skinned model's project (`skin-model`) and the textures it replaces (`skin` lines).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Skin {
    /// The model's project name, `<word>_<id>` ("" when the spec has no skin).
    pub project: String,
    /// The textures, in the spec's order (none: no skin).
    pub textures: Vec<SkinTexture>,
}

/// A spec's skin lines read (any text: they need no `claysong content pack 1` line). [`PackError::BadSkin`] when a
/// line is not one: a `skin` line without its three parts, more than [`assets::SKINS`] of them, a texture of 128
/// bytes or more, a file of 300 or more, a project of 64 or more, an unknown format, or textures with no project.
/// (Lines are cut to 599 bytes, as the C cut them.)
pub fn skin(spec: &[u8]) -> Result<Skin, PackError> {
    let mut out = Skin::default();
    let mut rest = Some(spec).filter(|t| !t.is_empty());
    while let Some(t) = rest {
        let (raw, after) = match t.iter().position(|&c| c == b'\n') {
            Some(e) => (&t[..e], Some(&t[e + 1..]).filter(|a| !a.is_empty())),
            None => (t, None),
        };
        rest = after;
        let raw = &raw[..raw.len().min(599)];
        if let Some(p) = raw.strip_prefix(b"skin-model ") {
            let p = std::str::from_utf8(p).map_err(|_| PackError::BadSkin)?;
            if p.len() >= NAME {
                return Err(PackError::BadSkin);
            }
            p.clone_into(&mut out.project);
        } else if let Some(p) = raw.strip_prefix(b"skin ") {
            let p = std::str::from_utf8(p).map_err(|_| PackError::BadSkin)?;
            let (texture, more) = p.split_once(' ').ok_or(PackError::BadSkin)?;
            let (format, file) = more.split_once(' ').ok_or(PackError::BadSkin)?;
            if out.textures.len() >= assets::SKINS || texture.len() >= 128 || format.len() >= 8 || file.len() >= 300 {
                return Err(PackError::BadSkin);
            }
            let format = SkinFormat::parse(format).ok_or(PackError::BadSkin)?;
            out.textures.push(SkinTexture { texture: texture.to_owned(), format, file: file.to_owned() });
        }
    }
    if !out.textures.is_empty() && out.project.is_empty() {
        return Err(PackError::BadSkin);
    }
    Ok(out)
}

// ---- two mods' changes of one game actor

/// One place a spec changes: the component's word, and the change's path inside it ("" for the reference itself).
struct Touch {
    stem: String,
    path: String,
    /// The reference itself (an add or a remove).
    whole: bool,
}

fn touches(spec: &[u8], read: &mut Read<'_>) -> Vec<Touch> {
    let Some(s) = Spec::parse(spec) else { return Vec::new() };
    let mut out = Vec::new();
    for l in s.lines.iter().filter(|l| l.kind != LineKind::Tree) {
        let stem = l.reference.strip_suffix("Ref").filter(|_| l.reference.len() > 3).unwrap_or(&l.reference);
        if l.kind != LineKind::Component {
            out.push(Touch { stem: stem.to_owned(), path: String::new(), whole: true });
            continue;
        }
        let Some(p) = read(&l.arg).and_then(|text| Patch::parse(&text).ok()) else { continue };
        // (an add into a list is not a clash: both apply)
        for op in p.ops.iter().filter(|o| matches!(o.op, OpKind::Set)) {
            out.push(Touch { stem: stem.to_owned(), path: op.path.clone(), whole: false });
        }
    }
    out
}

/// Two mods' specs of one game actor changed in place (`content.changeActor`: a spec whose name is its from), `a`
/// lower in the list (applied first) and `b`, each read with its own reader: each place both change, once, in `a`'s
/// order: `"Life/LifeParameters/MaxLife"` (the component's reference without `Ref`, then the path a component change
/// sets), or the reference alone for one both add or remove, or one takes away that the other changes. Adds into a
/// list (an animation's) are not one: both apply.
pub fn clashes(a: &[u8], read_a: &mut Read<'_>, b: &[u8], read_b: &mut Read<'_>) -> Vec<String> {
    let (ta, tb) = (touches(a, read_a), touches(b, read_b));
    let mut out = Vec::new();
    for (i, x) in ta.iter().enumerate() {
        let hit = tb.iter().any(|y| x.stem == y.stem && (x.whole || y.whole || x.path == y.path));
        let first = !ta[..i].iter().any(|q| q.stem == x.stem && q.path == x.path);
        if hit && first {
            out.push(if x.path.is_empty() { x.stem.clone() } else { format!("{}/{}", x.stem, x.path) });
        }
    }
    out
}

// ---- a pack's members

/// The member of `name`, when the pack has it exactly once.
fn raw_member<'p>(pack: &'p [u8], name: &str) -> Option<&'p [u8]> {
    let found = sarc::find(pack, name.as_bytes()).ok()?;
    if let [one] = found[..] { Some(one) } else { None }
}

/// The member of `name` read as a BYML document.
fn member(pack: &[u8], name: &str) -> Option<Document> {
    Document::read(raw_member(pack, name)?).ok()
}

/// A document's root's child of `key`.
fn root_child<'d>(doc: &'d Document, key: &str) -> Option<&'d Node> {
    doc.root.as_ref()?.get(key)
}

/// A string node's text (bytes that are not UTF-8 as U+FFFD).
fn str_of(n: Option<&Node>) -> Option<String> {
    n?.as_bytes().map(lossy)
}

/// A reference's member: `"Work/Actor/X.engine__actor__ActorParam.gyml"` to
/// `"Actor/X.engine__actor__ActorParam.bgyml"`.
fn work_member(work: &str) -> Option<String> {
    let mid = work.strip_prefix("Work/")?.strip_suffix(".gyml").filter(|_| work.len() >= 10)?;
    let out = format!("{mid}.bgyml");
    (out.len() < 300).then_some(out)
}

/// The reverse: a member's reference.
fn member_work(m: &str) -> Option<String> {
    let stem = m.strip_suffix(".bgyml").filter(|_| m.len() >= 7)?;
    let out = format!("Work/{stem}.gyml");
    (out.len() < 420).then_some(out)
}

/// Whether a node is a string naming a file of the pack (`"Work/...gyml"`).
fn is_work_gyml(n: Option<&Node>) -> Option<String> {
    let s = str_of(n)?;
    (s.starts_with("Work/") && s.len() > 10 && s.ends_with(".gyml")).then_some(s)
}

/// The reference `reference` (`Components/<ref>`) of the actor `from` in the pack, following its `$parent`: its
/// member path ("" when the actor takes it away) and the name it has (`reference`, or `reference` + `"Ref"`, which a
/// component's change may leave out). `None` when neither is found.
fn resolve_ref(pack: &[u8], from: &str, reference: &str) -> Option<(String, String)> {
    for pass in 0..2 {
        if pass == 1 && reference.len() >= 3 && reference.ends_with("Ref") {
            break;
        }
        let r = if pass == 1 { format!("{reference}Ref") } else { reference.to_owned() };
        let mut m = format!("Actor/{from}.engine__actor__ActorParam.bgyml");
        for _ in 0..CHAIN {
            let Some(doc) = member(pack, &m) else { break };
            let v = root_child(&doc, "Components").and_then(|c| c.get(&r));
            if let Some(Node::String(s)) = v {
                let s = lossy(s);
                let s = s.strip_prefix('?').unwrap_or(&s);
                if s.len() >= 300 {
                    break;
                }
                return Some((s.to_owned(), r));
            }
            match str_of(root_child(&doc, "$parent")).as_deref().and_then(work_member) {
                Some(parent) => m = parent,
                None => break,
            }
        }
    }
    None
}

/// The first `max` bytes of `s`, cut back to a character's start.
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ---- the files put into the new pack

struct Build<'a> {
    base: &'a [u8],
    /// The new actor's name.
    name: &'a str,
    puts: Vec<(String, Vec<u8>)>,
}

impl Build<'_> {
    fn put_index(&self, name: &str) -> Option<usize> {
        self.puts.iter().position(|(n, _)| n == name)
    }
    fn put_file(&mut self, name: &str, data: Vec<u8>) -> Result<(), PackError> {
        if self.put_index(name).is_some() {
            return Err(PackError::MadeTwice { name: name.to_owned() });
        }
        if self.puts.len() == PUTS {
            return Err(PackError::TooManyFiles);
        }
        self.puts.push((name.to_owned(), data));
        Ok(())
    }
    fn put_doc(&mut self, name: &str, doc: &Document) -> Result<(), PackError> {
        let bytes = doc.write().map_err(|_| PackError::FileTooLarge { name: name.to_owned() })?;
        self.put_file(name, bytes)
    }
}

/// `m`'s copy under the new actor's name: its folder, the new name, its type
/// (`"Life/LifeParameters/X.game__life__LifeParameters.bgyml"` to `"Life/LifeParameters/<name>.game__life__...bgyml"`).
fn renamed(m: &str, name: &str) -> Option<String> {
    let folder = m.rfind('/').map_or(0, |s| s + 1);
    let dot = folder + m[folder..].find('.')?;
    let out = format!("{}{name}{}", &m[..folder], &m[dot..]);
    (out.len() < 400).then_some(out)
}

/// An array index as the C's `strtol` read it: white space, a sign, decimal digits and nothing after.
fn index_of(s: &str) -> Option<i64> {
    s.trim_start_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']).parse().ok()
}

/// The node at `parts` (dictionaries' keys, arrays' indexes) from `n`.
fn walk<'n>(n: Option<&'n Node>, parts: &[String]) -> Option<&'n Node> {
    let mut n = n?;
    for p in parts {
        n = match n {
            Node::Dict(d) => d.get(p)?,
            Node::Array(v) => v.get(usize::try_from(index_of(p)?).ok()?)?,
            _ => return None,
        };
    }
    Some(n)
}

/// [`walk`], to change.
fn walk_mut<'n>(n: Option<&'n mut Node>, parts: &[String]) -> Option<&'n mut Node> {
    let mut n = n?;
    for p in parts {
        n = match n {
            Node::Dict(d) => d.get_mut(p)?,
            Node::Array(v) => v.get_mut(usize::try_from(index_of(p)?).ok()?)?,
            _ => return None,
        };
    }
    Some(n)
}

/// The parents' chain of a file in the pack, nearest first.
fn chain_of(pack: &[u8], doc: &Document) -> Vec<Document> {
    let mut out: Vec<Document> = Vec::new();
    let mut parent = str_of(root_child(doc, "$parent"));
    while out.len() < CHAIN {
        let Some(d) = parent.as_deref().and_then(work_member).and_then(|m| member(pack, &m)) else { break };
        parent = str_of(root_child(&d, "$parent"));
        out.push(d);
    }
    out
}

/// The node at `parts` in `doc`, else in its parents' (the nearest that has it).
fn walk_inherited<'n>(doc: &'n Document, parents: &'n [Document], parts: &[String]) -> Option<&'n Node> {
    walk(doc.root.as_ref(), parts).or_else(|| parents.iter().find_map(|p| walk(p.root.as_ref(), parts)))
}

/// One op on `doc`: a set where the file has its path, else an add (a key its parent gives). The op's failure's
/// reason when neither applies.
fn apply_one(doc: &mut Document, p: &Patch, op: &PatchOp) -> Result<(), String> {
    // (the patch's fields with this op alone: never a copy of its other ops, which are up to 10k)
    let mut single = Patch {
        target: p.target.clone(),
        ops: vec![op.clone()],
        kind: p.kind,
        column: p.column.clone(),
        file: p.file.clone(),
        create: p.create,
        replace: p.replace,
    };
    if matches!(op.op, OpKind::Set) {
        if patch::apply(doc, &[PatchUse { patch: &single, layer: 0 }]).applied == 1 {
            return Ok(());
        }
        single.ops[0].op = OpKind::Add;
    }
    let done = patch::apply(doc, &[PatchUse { patch: &single, layer: 0 }]);
    if done.applied == 1 { Ok(()) } else { Err(done.failures.into_iter().next().map(|f| f.why).unwrap_or_default()) }
}

/// A relative change (`{"$add": x}`, `{"$mul": x}`) made to the number at the op's path: the file's, or its parent's
/// copied into the file first. The node keeps its type (an integer rounded to the nearest, half away from zero, and
/// kept inside its type's range).
fn apply_relative(doc: &mut Document, parents: &[Document], op: &PatchOp, rel: &Relative) -> Result<(), String> {
    let (mul, x) = match *rel {
        Relative::Add(x) => (false, x),
        Relative::Mul(x) => (true, x),
    };
    let word = if mul { "$mul" } else { "$add" };
    let parts = &op.parts;
    if walk(doc.root.as_ref(), parts).is_none() {
        let Some(inherited) = walk_inherited(doc, parents, parts).cloned() else {
            return Err(format!("nothing at {} to change by {word}", op.path));
        };
        let nothing = || format!("nothing at {} to change by {word}", op.path);
        let (last, holder_parts) = parts.split_last().ok_or_else(nothing)?;
        match walk_mut(doc.root.as_mut(), holder_parts) {
            Some(Node::Dict(d)) => {
                d.insert(last.as_str(), inherited);
            }
            _ => return Err(format!("{} is its parent's and cannot be copied here", op.path)),
        }
    }
    let n = walk_mut(doc.root.as_mut(), parts).ok_or_else(|| format!("nothing at {} to change by {word}", op.path))?;
    let v = match *n {
        Node::Int(v) => f64::from(v),
        Node::UInt(v) => f64::from(v),
        Node::Int64(v) => v as f64,
        Node::UInt64(v) => v as f64,
        Node::Float(v) => f64::from(v),
        Node::Double(v) => v,
        _ => return Err(format!("{} is not a number, so {word} does not apply", op.path)),
    };
    let r = if mul { v * x } else { v + x };
    if r.is_nan() {
        return Err(format!("{} would not be a number", op.path));
    }
    match n {
        Node::Float(f) => *f = r as f32,
        Node::Double(d) => *d = r,
        _ => {
            let r = if r < 0.0 { -((-r + 0.5) as i64 as f64) } else { (r + 0.5) as i64 as f64 };
            match n {
                Node::Int(i) => *i = r.clamp(-2_147_483_648.0, 2_147_483_647.0) as i32,
                Node::UInt(u) => *u = r.clamp(0.0, 4_294_967_295.0) as u32,
                Node::Int64(i) => *i = r.clamp(-9.2e18, 9.2e18) as i64,
                Node::UInt64(u) => *u = r.clamp(0.0, 9.2e18) as u64,
                _ => {}
            }
        }
    }
    Ok(())
}

/// `p`'s ops applied to `doc` (the file or reference `what`): an op whose path goes through a Work reference (of the
/// file or of its parents) is applied to that file's copy, made under the new actor's name, and `doc`'s reference
/// names the copy.
fn patch_doc(b: &mut Build<'_>, doc: &mut Document, p: &Patch, what: &str, depth: usize) -> Result<(), PackError> {
    let nops = p.ops.len();
    // 0 to do, 1 done, 2 applied in a copy and its reference still to set
    let mut done = vec![0u8; nops];
    let parents = chain_of(b.base, doc);
    let change = |op: &PatchOp, why: String| PackError::Change { what: what.to_owned(), path: op.path.clone(), why };
    for k in 0..nops {
        if done[k] != 0 {
            continue;
        }
        let op = &p.ops[k];
        // the first part where the file (or a parent) holds a Work reference, the op's path going on past it
        let mut through: Option<(usize, String)> = None;
        for i in 1..op.parts.len() {
            let n = walk_inherited(doc, &parents, &op.parts[..i]);
            if let Some(target) = is_work_gyml(n) {
                through = Some((i, target));
                break;
            }
            if !n.is_some_and(|n| matches!(n, Node::Dict(_) | Node::Array(_))) {
                break;
            }
        }
        let Some((at, target)) = through else {
            let rel = if matches!(op.op, OpKind::Set) { op.value.as_ref().and_then(patch::relative) } else { None };
            // an add into a list of the file's root that only a parent has (an AnimationParam's AnimationResources):
            // the parent's list copied into the file first, so the add goes into the whole list
            if matches!(op.op, OpKind::Add)
                && op.parts.len() == 2
                && matches!(doc.root, Some(Node::Dict(_)))
                && walk(doc.root.as_ref(), &op.parts[..1]).is_none()
                && let Some(list @ Node::Array(_)) = walk_inherited(doc, &parents, &op.parts[..1]).cloned()
                && let Some(Node::Dict(root)) = doc.root.as_mut()
            {
                root.insert(op.parts[0].as_str(), list);
            }
            let applied = match &rel {
                Some(rel) => apply_relative(doc, &parents, op, rel),
                None => apply_one(doc, p, op),
            };
            applied.map_err(|why| change(op, why))?;
            done[k] = 1;
            continue;
        };
        if depth >= FOLLOW_DEPTH {
            return Err(PackError::TooDeep { what: what.to_owned(), path: op.path.clone() });
        }
        // every op through the same file, made one patch of that file
        let names = work_member(&target).and_then(|m| {
            let copy = renamed(&m, b.name)?;
            let work = member_work(&copy)?;
            Some((m, copy, work))
        });
        let Some((m, copy, work)) = names else {
            return Err(PackError::NotCopyable {
                what: what.to_owned(),
                path: op.path.clone(),
                target: cut(&target, 200).to_owned(),
            });
        };
        // (changed already, through another path)
        let prior = b.put_index(&copy);
        let sub = match prior {
            Some(i) => Document::read(&b.puts[i].1).ok(),
            None => member(b.base, &m),
        };
        let Some(mut sub) = sub else {
            return Err(PackError::ThroughNotInPack {
                what: what.to_owned(),
                path: op.path.clone(),
                member: m,
                via: op.parts[at - 1].clone(),
            });
        };
        let mut inner = p.clone();
        inner.ops.clear();
        for (o, d) in p.ops[k..].iter().zip(&mut done[k..]) {
            if *d != 0 || o.parts.len() <= at {
                continue;
            }
            if is_work_gyml(walk_inherited(doc, &parents, &o.parts[..at])).as_deref() != Some(target.as_str()) {
                continue;
            }
            let mut o = o.clone();
            o.parts.drain(..at);
            inner.ops.push(o);
            *d = 2;
        }
        patch_doc(b, &mut sub, &inner, &m, depth + 1)?;
        match prior {
            // (the earlier copy replaced)
            Some(i) => b.puts[i].1 = sub.write().map_err(|_| PackError::FileTooLarge { name: copy.clone() })?,
            None => b.put_doc(&copy, &sub)?,
        }
        // doc's references (each op's path up to the reference) name the copy
        for (op, d) in p.ops[k..].iter().zip(&mut done[k..]) {
            if *d != 2 {
                continue;
            }
            *d = 1;
            let parts = &op.parts;
            if let Some(Node::String(s)) = walk_mut(doc.root.as_mut(), &parts[..at]) {
                if s.as_slice() != work.as_bytes() {
                    *s = work.as_bytes().to_vec();
                }
                continue;
            }
            // the reference is a parent's: added to the copy, in the dictionary that holds it
            let set = match walk_mut(doc.root.as_mut(), &parts[..at - 1]) {
                Some(Node::Dict(holder)) => holder.insert(parts[at - 1].as_str(), Node::string(&work)),
                _ => false,
            };
            if !set {
                return Err(PackError::RefNotSet {
                    what: what.to_owned(),
                    path: op.path.clone(),
                    reference: parts[at - 1].clone(),
                });
            }
        }
    }
    Ok(())
}

// ---- removals: what the actor's own behaviour trees name

/// Whether `word` stands in `s` as CamelCase words do ("Liftable" in "QueryLiftableIsBindState"). Words under three
/// letters say too little and are never found. A word starts the name, or follows a `_` or a digit, or (a capital
/// first) a lower-case letter: one in lower case after a lower-case letter is the middle of another word ("liftable"
/// in "QueryUnliftableState"), which the C took.
fn word_in(s: &str, word: &str) -> bool {
    let (s, w) = (s.as_bytes(), word.as_bytes());
    if w.len() < 3 {
        return false;
    }
    (0..s.len()).filter(|&i| s[i..].starts_with(w)).any(|i| {
        let start = i == 0
            || (s[i - 1].is_ascii_lowercase() && !w[0].is_ascii_lowercase())
            || s[i - 1] == b'_'
            || s[i - 1].is_ascii_digit();
        let end = s.get(i + w.len()).is_none_or(|&e| e.is_ascii_uppercase() || e == b'_');
        start && end
    })
}

/// The component word of a reference: "LiftableRef" Liftable, "ModelInfoRef" ModelInfo, "CppExecutorParam"
/// CppExecutor.
fn word_of(reference: &str) -> &str {
    let r = if reference.len() > 3 { reference.strip_suffix("Ref").unwrap_or(reference) } else { reference };
    if r.len() > 5 { r.strip_suffix("Param").unwrap_or(r) } else { r }
}

/// The behaviour trees (`.ainb` members) of a pack, read; a member that is not one is passed over.
fn trees(pack: &[u8]) -> impl Iterator<Item = (String, Ainb)> + '_ {
    sarc::members(pack).unwrap_or_default().into_iter().filter_map(|m| {
        let name = m.name_str()?;
        if !name.ends_with(".ainb") {
            return None;
        }
        Some((name.to_owned(), Ainb::read(m.data).ok()?))
    })
}

/// A node of the pack's behaviour trees whose name holds the component's word as a CamelCase word
/// ("LiftableRef": QueryLiftableIsBindState): the node's name (its first 119 bytes) and its tree's member (199). What
/// a removal is refused by.
#[must_use]
pub fn tree_uses(pack: &[u8], reference: &str) -> Option<(String, String)> {
    let word = word_of(reference);
    for (file, tree) in trees(pack) {
        for i in 0..tree.node_count() {
            if let Some(node) = tree.node_name(i).filter(|n| word_in(n, word)) {
                return Some((cut(node, 119).to_owned(), cut(&file, 199).to_owned()));
            }
        }
    }
    None
}

/// The bones the pack's behaviour trees name ([`Ainb::bones`] of every `.ainb` member), a bone more than once as it
/// is. What the skeleton check holds a model given to the actor to, with its animations' and components'.
#[must_use]
pub fn tree_bones(pack: &[u8]) -> Vec<String> {
    trees(pack).flat_map(|(_, t)| t.bones()).collect()
}

// ---- the files a component copied from another actor's pack needs

/// The member `m` of the donor's pack copied into the new one with its parents and the files it names, each one the
/// new pack lacks.
fn copy_needs(b: &mut Build<'_>, donor: &[u8], m: &str, depth: usize) -> Result<(), PackError> {
    if b.put_index(m).is_some() || raw_member(b.base, m).is_some() {
        return Ok(());
    }
    let d = raw_member(donor, m).ok_or_else(|| PackError::NotInDonor { member: m.to_owned() })?;
    b.put_file(m, d.to_vec())?;
    if depth >= 8 || d.len() < 2 || !(d.starts_with(b"YB") || d.starts_with(b"BY")) {
        return Ok(());
    }
    let Ok(doc) = Document::read(d) else { return Ok(()) };
    // every Work .gyml string of it (its parent among them) that the donor has, by a stack of at most 512 nodes as the
    // C walked it (children past that are not looked at)
    let mut stack: Vec<&Node> = doc.root.iter().collect();
    while let Some(n) = stack.pop() {
        if n.is_container() {
            for i in 0..n.len() {
                if stack.len() >= 512 {
                    break;
                }
                stack.extend(n.child(i));
            }
        } else if let Some(sub) = is_work_gyml(Some(n)).as_deref().and_then(work_member)
            && raw_member(donor, &sub).is_some()
        {
            copy_needs(b, donor, &sub, depth + 1)?;
        }
    }
    Ok(())
}

/// A new actor's pack: `base` (the decompressed pack of the actor it copies, as the layers serve it), `spec` (its
/// `packs/<name>.txt`) and the files the spec names, read with `read` (see the module's doc). The pack gets the new
/// ActorParam (`Actor/<name>.engine__actor__ActorParam.bgyml`: `$parent` the copied actor's, `Components` its
/// changed, added and removed references) and the changed components (each the copied actor's file of that
/// reference, patched, under the new name, with the files a change goes through), the components copied from other
/// actors and the trees added to the copy. A changed game actor (its name and from the same: `content.changeActor`)
/// keeps its own ActorParam, its Components' references changed there.
pub fn make(base: &[u8], spec: &[u8], read: &mut Read<'_>) -> Result<Vec<u8>, PackError> {
    let s = Spec::parse(spec).ok_or(PackError::NotSpec)?;
    let from_param = format!("Actor/{}.engine__actor__ActorParam.bgyml", s.from);
    let new_param = format!("Actor/{}.engine__actor__ActorParam.bgyml", s.name);
    let src = member(base, &from_param).ok_or_else(|| PackError::NoActorParam { param: from_param.clone() })?;
    let in_place = s.name == s.from;
    let mut doc = Document {
        big_endian: src.big_endian,
        version: src.version,
        root: Some(if in_place { src.root.unwrap_or(Node::Null) } else { Node::Dict(Dict::new()) }),
    };
    let mut b = Build { base, name: &s.name, puts: Vec::new() };
    // the Components dictionary, taken out of the document while the lines change it and put back after
    let mut had_components = false;
    let mut comps = Dict::new();
    match doc.root.as_mut() {
        Some(Node::Dict(root)) if in_place => match root.remove("Components") {
            Some(Node::Dict(c)) => {
                comps = c;
                had_components = true;
            }
            Some(_) => return Err(PackError::ComponentsNotDict { actor: s.from.clone() }),
            None => {}
        },
        Some(Node::Dict(root)) => {
            root.insert("$parent", Node::string(&format!("Work/Actor/{}.engine__actor__ActorParam.gyml", s.from)));
        }
        _ => return Err(PackError::ActorParamNotDict { actor: s.from.clone() }),
    }
    for l in s.lines.iter().filter(|l| l.kind != LineKind::Tree) {
        let no_component = || PackError::NoComponent { actor: s.from.clone(), reference: l.reference.clone() };
        let (reference, value) = match l.kind {
            LineKind::Remove => {
                let (_, used) =
                    resolve_ref(base, &s.from, &l.reference).filter(|(m, _)| !m.is_empty()).ok_or_else(no_component)?;
                if let Some((node, file)) = tree_uses(base, &used) {
                    return Err(PackError::RemoveUsed { actor: s.from.clone(), reference: used, file, node });
                }
                // (the game's own way: "" takes a parent's component away)
                (used, String::new())
            }
            LineKind::AddFile => {
                if raw_member(base, &l.arg).is_none() {
                    return Err(PackError::NoAddFile {
                        actor: s.from.clone(),
                        member: l.arg.clone(),
                        reference: l.reference.clone(),
                    });
                }
                (l.reference.clone(), format!("?{}", l.arg))
            }
            LineKind::AddFrom => {
                let donor = read(&format!("pack:{}", l.arg))
                    .ok_or_else(|| PackError::NoDonorPack { donor: l.arg.clone(), reference: l.reference.clone() })?;
                let (from_member, used) =
                    resolve_ref(&donor, &l.arg, &l.reference).filter(|(m, _)| !m.is_empty()).ok_or_else(|| {
                        PackError::NoDonorComponent { donor: l.arg.clone(), reference: l.reference.clone() }
                    })?;
                copy_needs(&mut b, &donor, &from_member, 0)?;
                (used, format!("?{from_member}"))
            }
            // the copied file, changed, under the new name
            LineKind::Component | LineKind::Tree => {
                let (from_member, used) =
                    resolve_ref(base, &s.from, &l.reference).filter(|(m, _)| !m.is_empty()).ok_or_else(no_component)?;
                let source = match raw_member(base, &from_member) {
                    Some(bytes) => Document::read(bytes).ok(),
                    None => read(&format!("romfs:{from_member}")).and_then(|bytes| Document::read(&bytes).ok()),
                };
                let Some(mut comp) = source else {
                    return Err(PackError::ComponentNotInPack {
                        actor: s.from.clone(),
                        reference: used,
                        member: from_member,
                    });
                };
                let p = match read(&l.arg) {
                    None => Err("cannot be read".to_owned()),
                    Some(text) => Patch::parse(&text).map_err(|e| e.to_string()),
                };
                let p = p.map_err(|why| PackError::Changes { reference: used.clone(), why })?;
                patch_doc(&mut b, &mut comp, &p, &used, 0)?;
                let name = renamed(&from_member, &s.name)
                    .ok_or_else(|| PackError::NoType { actor: s.from.clone(), member: from_member.clone() })?;
                b.put_doc(&name, &comp)?;
                let value = format!("?{name}");
                if value.len() >= 420 {
                    return Err(PackError::NameTooLong { name });
                }
                (used, value)
            }
        };
        // a changed game actor's own reference takes its new value; a new actor's is added once
        if in_place && let Some(v) = comps.get_mut(&reference) {
            *v = Node::string(&value);
            continue;
        }
        if !comps.insert(reference.as_str(), Node::string(&value)) {
            return Err(PackError::ChangedTwice { reference });
        }
    }
    // trees: each a copy of a behaviour tree of the pack, changed, as a member of its own
    for l in s.lines.iter().filter(|l| l.kind == LineKind::Tree) {
        let text = read(&l.arg).ok_or_else(|| PackError::TreeUnreadable { tree: l.reference.clone() })?;
        // (a tree that adds nodes: the player's game's schema, what its new nodes are checked by)
        let adds = text.windows(5).any(|w| w == b"\"add\"");
        let schema = if adds { read("schema:ainb") } else { None };
        let made = ainb::tree(base, &text, schema.as_deref())
            .map_err(|e| PackError::Tree { tree: l.reference.clone(), why: e.to_string() })?;
        b.put_file(&l.arg2, made)?;
    }
    if (had_components || !comps.is_empty())
        && let Some(Node::Dict(root)) = doc.root.as_mut()
    {
        root.insert("Components", Node::Dict(comps));
    }
    b.put_doc(&new_param, &doc)?;
    let puts: Vec<Put<'_>> = b
        .puts
        .iter()
        .map(|(name, data)| Put { name: name.as_str(), data: data.as_slice(), only_replace: false })
        .collect();
    let out = match sarc::put(base, &puts, PACK_MAX) {
        Ok(out) => out,
        Err(sarc::SarcError::TooLarge) => return Err(PackError::PackTooLarge),
        Err(_) => return Err(PackError::PackUnreadable),
    };
    let archive = out.archive.ok_or(PackError::NothingPut)?;
    if let Some(i) = out.status.iter().position(|s| !matches!(s, PutStatus::Added | PutStatus::Replaced)) {
        return Err(PackError::NotPut { name: b.puts[i].0.clone() });
    }
    Ok(archive)
}

// ---- an actor's component as the actor sees it (content.read.component)

/// `src`'s keys put into `dst` where `dst` lacks them (dictionaries, all the way down): a file over its parent.
fn merge_under(dst: &mut Node, src: &Node) {
    let (Node::Dict(dst), Node::Dict(src)) = (dst, src) else { return };
    for (key, value) in src.iter() {
        match dst.get_mut(key) {
            Some(d) => merge_under(d, value),
            None => {
                dst.insert(key.to_vec(), value.clone());
            }
        }
    }
}

/// A document merged over its parents' chain in the pack, its `"$parent"` left out.
fn merge_chain(pack: &[u8], doc: &mut Document) {
    let parents = chain_of(pack, doc);
    if let Some(root) = doc.root.as_mut() {
        for p in &parents {
            if let Some(pr) = &p.root {
                merge_under(root, pr);
            }
        }
        if let Node::Dict(d) = root {
            d.remove("$parent");
        }
    }
}

/// A file of the pack as its actor sees it: merged over its parents, `"$parent"` left out.
fn merged_member(pack: &[u8], m: &str) -> Option<Node> {
    let mut doc = member(pack, m)?;
    merge_chain(pack, &mut doc);
    doc.root
}

/// Every value of `node` that names a file of the pack (`"Work/...gyml"`) replaced by that file's values, `depth`
/// files down (a file the pack does not have keeps its name).
fn inline_refs(pack: &[u8], node: &mut Node, depth: usize) {
    let children: Vec<&mut Node> = match node {
        Node::Dict(d) => d.iter_mut().map(|(_, c)| c).collect(),
        Node::Array(v) => v.iter_mut().collect(),
        _ => return,
    };
    for c in children {
        let sub = if depth > 0 {
            is_work_gyml(Some(c)).as_deref().and_then(work_member).and_then(|m| merged_member(pack, &m))
        } else {
            None
        };
        match sub {
            Some(mut sub) => {
                inline_refs(pack, &mut sub, depth - 1);
                *c = sub;
            }
            None => inline_refs(pack, c, depth),
        }
    }
}

/// The file an actor's component reference names (through the actor's `$parent` chain; `reference` with or without
/// `"Ref"`): its path as the reference has it, a member of the pack or a file of the RomFS the packs share (an NPC's
/// schedule). `None` when the actor has no such component, or takes it away.
#[must_use]
pub fn reference(pack: &[u8], actor: &str, reference: &str) -> Option<String> {
    resolve_ref(pack, actor, reference).map(|(member, _)| member).filter(|m| !m.is_empty())
}

/// A member of a pack by its path, when the pack has it exactly once.
#[must_use]
pub fn member_bytes<'p>(pack: &'p [u8], name: &str) -> Option<&'p [u8]> {
    raw_member(pack, name)
}

/// An actor's component as the actor sees it: the file its reference names (through the actor's `$parent` chain;
/// `reference` with or without `"Ref"`), merged over that file's own parents, `"$parent"` left out, and the files it
/// names put in its values, four files down. The document, and the component's member.
pub fn component(pack: &[u8], actor: &str, reference: &str) -> Result<(Document, String), PackError> {
    let (m, used) = resolve_ref(pack, actor, reference)
        .ok_or_else(|| PackError::NoSuchComponent { actor: actor.to_owned(), reference: reference.to_owned() })?;
    if m.is_empty() {
        return Err(PackError::TakenAway { actor: actor.to_owned(), reference: used });
    }
    let mut doc = member(pack, &m).ok_or_else(|| PackError::NotInItsPack {
        actor: actor.to_owned(),
        reference: used.clone(),
        member: m.clone(),
    })?;
    merge_chain(pack, &mut doc);
    if let Some(root) = doc.root.as_mut() {
        inline_refs(pack, root, 4);
    }
    Ok((doc, m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dict(entries: &[(&str, Node)]) -> Node {
        let mut d = Dict::new();
        for (k, v) in entries {
            d.insert(*k, v.clone());
        }
        Node::Dict(d)
    }

    fn file(root: Node) -> Vec<u8> {
        Document { big_endian: false, version: 7, root: Some(root) }.write().unwrap()
    }

    const PARAM_A: &str = "Actor/Obj_A.engine__actor__ActorParam.bgyml";
    const LIFE_A: &str = "Component/Life/Obj_A.game__component__Life.bgyml";
    const SUB_A: &str = "Component/LifeParam/Obj_A.game__life__P.bgyml";

    /// A made-up pack: Obj_A's ActorParam (parent Obj_Base's) with a Life component naming a parameter file.
    fn base_pack() -> Vec<u8> {
        let param = file(dict(&[
            ("$parent", Node::string("Work/Actor/Obj_Base.engine__actor__ActorParam.gyml")),
            ("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))])),
        ]));
        let base_param = file(dict(&[(
            "Components",
            dict(&[("ModelInfoRef", Node::string("?Component/ModelInfo/Obj_Base.game__component__ModelInfo.bgyml"))]),
        )]));
        let life = file(dict(&[
            ("Life", Node::Int(10)),
            ("Params", Node::string("Work/Component/LifeParam/Obj_A.game__life__P.gyml")),
        ]));
        let sub = file(dict(&[("MaxLife", Node::Int(5))]));
        let model = file(dict(&[("Name", Node::string("m"))]));
        sarc::build(&[
            (PARAM_A, &param),
            ("Actor/Obj_Base.engine__actor__ActorParam.bgyml", &base_param),
            (LIFE_A, &life),
            (SUB_A, &sub),
            ("Component/ModelInfo/Obj_Base.game__component__ModelInfo.bgyml", &model),
        ])
        .unwrap()
    }

    fn reader(files: HashMap<String, Vec<u8>>) -> impl FnMut(&str) -> Option<Vec<u8>> {
        move |rel| files.get(rel).cloned()
    }

    fn read_member(pack: &[u8], name: &str) -> Node {
        member(pack, name).unwrap().root.unwrap()
    }

    #[test]
    fn reads_a_spec() {
        let s = Spec::parse(
            b"claysong content pack 1\nname Obj_M1a2b3c4d_X\nfrom Obj_A\nmodel p f\ncomponent LifeRef packs/x/Life.json\n\
              add-from Foo Obj_B\nadd-from Bar Obj_B\nremove Gone\ntree t trees/x.json AI/a b.ainb",
        )
        .unwrap();
        assert_eq!((s.name.as_str(), s.from.as_str()), ("Obj_M1a2b3c4d_X", "Obj_A"));
        assert_eq!(s.lines.len(), 5);
        assert_eq!(s.lines[4].arg2, "AI/a b.ainb", "a tree's member is the rest of its line");
        assert_eq!(s.donors(), ["Obj_B"]);
        assert!(Spec::parse(b"claysong content pack 2\nname a\nfrom b").is_none());
        assert!(Spec::parse(b"claysong content pack 1\nname a").is_none(), "no from");
        let long = format!("claysong content pack 1\nname {}\nfrom b", "n".repeat(64));
        assert!(Spec::parse(long.as_bytes()).is_none());
        assert!(Spec::parse(b"claysong content pack 1\nname a\nfrom b\ncomponent OnlyRef").is_none(), "a part missing");
        assert_eq!(names(b"claysong content pack 1\nname a\nfrom b\n"), Some(("a".into(), "b".into())));
    }

    #[test]
    fn reads_a_skin() {
        let s =
            skin(b"x\nskin-model M1a2b3c4d_X\nskin Tex_A bc7 skins/X/0.png\nskin Tex_B auto skins/X/1.png").unwrap();
        assert_eq!(s.project, "M1a2b3c4d_X");
        assert_eq!(s.textures.len(), 2);
        assert_eq!(s.textures[0].format, SkinFormat::Bc7);
        assert_eq!(s.textures[1].file, "skins/X/1.png");
        assert_eq!(skin(b"nothing").unwrap(), Skin::default());
        assert_eq!(skin(b"skin Tex_A bc7 a.png"), Err(PackError::BadSkin), "no project");
        assert_eq!(skin(b"skin-model p\nskin Tex_A"), Err(PackError::BadSkin));
    }

    #[test]
    fn words_in_node_names() {
        assert_eq!(word_of("LiftableRef"), "Liftable");
        assert_eq!(word_of("CppExecutorParam"), "CppExecutor");
        assert_eq!(word_of("Ref"), "Ref");
        assert!(word_in("QueryLiftableIsBindState", "Liftable"));
        assert!(!word_in("QueryUnliftableState", "liftable"));
        assert!(!word_in("LiftableX", "Lift"), "a word goes on in lower case");
        assert!(!word_in("AS", "AS"), "too short");
    }

    #[test]
    fn names_of_copies() {
        assert_eq!(renamed(LIFE_A, "Obj_N").unwrap(), "Component/Life/Obj_N.game__component__Life.bgyml");
        assert_eq!(renamed("NoType", "x"), None);
        assert_eq!(work_member("Work/A/B.x.gyml").unwrap(), "A/B.x.bgyml");
        assert_eq!(member_work("A/B.x.bgyml").unwrap(), "Work/A/B.x.gyml");
        assert_eq!(work_member("Work/x.byml"), None);
        assert_eq!(index_of(" +2"), Some(2));
        assert_eq!(index_of("2x"), None);
    }

    #[test]
    fn makes_a_pack_with_changed_components() {
        let base = base_pack();
        let spec = b"claysong content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life packs/N/Life.json\n\
                     remove ModelInfo\n";
        let mut files = HashMap::new();
        files.insert(
            "packs/N/Life.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 12},
                {"op": "set", "path": "Params/MaxLife", "value": {"$mul": 2}}]}"#
                .to_vec(),
        );
        let made = make(&base, spec, &mut reader(files)).unwrap();
        let param = read_member(&made, "Actor/Obj_N.engine__actor__ActorParam.bgyml");
        assert_eq!(param.get("$parent").and_then(Node::text), Some("Work/Actor/Obj_A.engine__actor__ActorParam.gyml"));
        let comps = param.get("Components").unwrap();
        assert_eq!(
            comps.get("LifeRef").and_then(Node::text),
            Some("?Component/Life/Obj_N.game__component__Life.bgyml"),
            "the reference found with Ref after it"
        );
        assert_eq!(comps.get("ModelInfoRef").and_then(Node::text), Some(""), "a parent's component taken away");
        let life = read_member(&made, "Component/Life/Obj_N.game__component__Life.bgyml");
        assert_eq!(life.get("Life"), Some(&Node::Int(12)));
        assert_eq!(life.get("Params").and_then(Node::text), Some("Work/Component/LifeParam/Obj_N.game__life__P.gyml"));
        let sub = read_member(&made, "Component/LifeParam/Obj_N.game__life__P.bgyml");
        assert_eq!(sub.get("MaxLife"), Some(&Node::Int(10)), "a relative change through the reference");
        assert_eq!(read_member(&made, LIFE_A).get("Life"), Some(&Node::Int(10)), "the copied actor's own is kept");
    }

    #[test]
    fn patches_a_loose_component_into_the_new_actor_pack() {
        let param = file(dict(&[("Components", dict(&[("LifeRef", Node::string(&format!("?{LIFE_A}")))]))]));
        let base = sarc::build(&[(PARAM_A, &param)]).unwrap();
        let mut files = HashMap::new();
        files.insert(format!("romfs:{LIFE_A}"), file(dict(&[("Life", Node::Int(3))])));
        files.insert(
            "p.json".into(),
            br#"{"target":"component","ops":[{"op":"set","path":"Life","value":7}]}"#.to_vec(),
        );
        let made =
            make(&base, b"claysong content pack 1\nname Obj_N\nfrom Obj_A\ncomponent Life p.json", &mut reader(files))
                .unwrap();
        assert_eq!(component(&made, "Obj_N", "Life").unwrap().0.root.unwrap().get("Life"), Some(&Node::Int(7)));
    }

    #[test]
    fn refuses_what_the_pack_lacks() {
        let base = base_pack();
        let mut none = reader(HashMap::new());
        let e = make(&base, b"claysong content pack 1\nname N\nfrom Obj_A\ncomponent Nothing p.json", &mut none);
        assert_eq!(e.unwrap_err().to_string(), "Obj_A has no component Nothing (in its parameters or its parents')");
        let e = make(&base, b"claysong content pack 1\nname N\nfrom Obj_A\ncomponent Life p.json", &mut none);
        assert_eq!(e.unwrap_err().to_string(), "the changes of LifeRef: cannot be read");
        let e = make(&base, b"claysong content pack 1\nname N\nfrom Obj_A\nadd-file X Missing.bgyml", &mut none);
        assert_eq!(e.unwrap_err().code(), "pack.no_add_file");
        let e = make(&base, b"claysong content pack 1\nname N\nfrom Obj_Z\n", &mut none);
        assert_eq!(e.unwrap_err().code(), "pack.no_actor_param");
        assert_eq!(make(&base, b"nope", &mut none), Err(PackError::NotSpec));
    }

    #[test]
    fn changes_a_game_actor_in_place() {
        let base = base_pack();
        let spec = b"claysong content pack 1\nname Obj_A\nfrom Obj_A\n\
                     add-file Extra Component/Life/Obj_A.game__component__Life.bgyml";
        let made = make(&base, spec, &mut reader(HashMap::new())).unwrap();
        let param = read_member(&made, PARAM_A);
        assert!(param.get("$parent").is_some(), "its own ActorParam kept");
        let comps = param.get("Components").unwrap();
        assert_eq!(comps.get("Extra").and_then(Node::text), Some(&*format!("?{LIFE_A}")));
        assert!(comps.get("LifeRef").is_some());
    }

    #[test]
    fn reads_a_component_as_the_actor_sees_it() {
        let base = base_pack();
        let (doc, m) = component(&base, "Obj_A", "Life").unwrap();
        assert_eq!(m, LIFE_A);
        let root = doc.root.unwrap();
        assert_eq!(root.get("Params").and_then(|p| p.get("MaxLife")), Some(&Node::Int(5)), "its file put in");
        let (model, _) = component(&base, "Obj_A", "ModelInfoRef").unwrap();
        assert!(model.root.unwrap().get("Name").is_some(), "through the actor's parent");
        assert_eq!(component(&base, "Obj_A", "Nope").unwrap_err().code(), "pack.no_such_component");
    }

    #[test]
    fn finds_clashes_between_two_changes() {
        let a = b"claysong content pack 1\nname Obj_A\nfrom Obj_A\ncomponent LifeRef a.json\nremove Gone\n";
        let b = b"claysong content pack 1\nname Obj_A\nfrom Obj_A\ncomponent Life b.json\nadd-file Gone x.bgyml\n";
        let mut fa = HashMap::new();
        let a_ops = br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 1}]}"#;
        fa.insert("a.json".to_owned(), a_ops.to_vec());
        let mut fb = HashMap::new();
        fb.insert(
            "b.json".to_owned(),
            br#"{"target": "x", "ops": [{"op": "set", "path": "Life", "value": 2},
                {"op": "set", "path": "Other", "value": 2}]}"#
                .to_vec(),
        );
        let found = clashes(a, &mut reader(fa), b, &mut reader(fb));
        assert_eq!(found, ["Life/Life", "Gone"]);
    }

    #[test]
    fn a_pack_without_trees_names_nothing() {
        let base = base_pack();
        assert_eq!(tree_uses(&base, "LifeRef"), None);
        assert!(tree_bones(&base).is_empty());
    }
}
