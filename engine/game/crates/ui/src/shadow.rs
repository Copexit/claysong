//! A mod's tree as the main thread keeps it: enough to check a batch whole (ids, kinds, links, props, mounts, styles
//! and every cap) and to tell the UI thread what was kept. A batch is applied in place, each node it touches noted as it
//! was first (a journal: what the batch touched, not the whole tree), and undone when an op is refused; so a refused
//! batch changes nothing, and the UI thread never sees it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use crate::canvas::{self, CanvasList};
use crate::caps;
use crate::ops::{self, Change, Kind, NodeProps, Op, Refused, Surface};
use crate::style;

/// What the mod holds of the UI's permissions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Grants {
    /// `ui.hud`.
    pub hud: bool,
    /// `ui.window`.
    pub window: bool,
    /// `ui.settings`: its settings page and debug page.
    pub settings: bool,
    /// `gfx.world`: its World roots.
    pub world: bool,
}

impl Grants {
    fn allows(self, s: Surface) -> bool {
        match s {
            Surface::Hud { .. } => self.hud,
            Surface::Window { .. } => self.window,
            Surface::Settings | Surface::Debug => self.settings,
            Surface::World => self.world,
            Surface::Slot { .. } => self.hud || self.window || self.settings,
            Surface::Screen | Surface::ScreenOverHost => false,
        }
    }
}

#[derive(Debug, Clone)]
struct Node {
    kind: Kind,
    parent: u32,
    children: Vec<u32>,
    props: Arc<NodeProps>,
    mount: Option<Surface>,
    draw: Option<Arc<CanvasList>>,
}

/// A mod's tree, the main thread's.
#[derive(Debug, Clone, Default)]
pub struct Shadow {
    nodes: HashMap<u32, Node>,
    styles: HashSet<u32>,
    /// The batch being committed's numbers (`commit_with`), its draw ops' bulk commands'.
    blob: Vec<f32>,
}

type R<T = ()> = Result<T, String>;

/// What a batch changed, to undo it when one of its ops is refused: each node it touched as it was before the batch
/// (`None`: it had none of that id), and the whole tree as a reset found it.
#[derive(Default)]
struct Journal {
    nodes: HashMap<u32, Option<Node>>,
    before_reset: Option<HashMap<u32, Node>>,
}

impl Shadow {
    /// Nodes it has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// None.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Its roots mounted and their surfaces.
    pub fn mounts(&self) -> impl Iterator<Item = (u32, Surface)> + '_ {
        self.nodes.iter().filter_map(|(id, n)| n.mount.map(|m| (*id, m)))
    }

    /// A node's props (the main thread's World roots are placed from them).
    #[must_use]
    pub fn props(&self, id: u32) -> Option<&Arc<NodeProps>> {
        self.nodes.get(&id).map(|n| &n.props)
    }

    /// The image files its Images and canvases name.
    #[must_use]
    pub fn srcs(&self) -> BTreeSet<Arc<str>> {
        let mut out = BTreeSet::new();
        for n in self.nodes.values() {
            if let Some(s) = &n.props.src {
                out.insert(Arc::clone(s));
            }
            if let Some(d) = &n.draw {
                out.extend(d.images().map(Arc::from));
            }
        }
        out
    }

    /// A batch (its JSON) applied whole with the mod's grants now: the changes to tell the UI thread, or why it was
    /// refused (nothing changed). `src` checks an Image's path.
    pub fn commit(&mut self, batch: &Value, grants: Grants, src: &dyn Fn(&str) -> R) -> Result<Vec<Change>, Refused> {
        self.commit_with(batch, &[], grants, src)
    }

    /// [`Self::commit`] with the batch's numbers (`blob`, little-endian f32s: the script's typed arrays, one copy)
    /// its draw ops' bulk commands draw from.
    pub fn commit_with(
        &mut self,
        batch: &Value,
        blob: &[u8],
        grants: Grants,
        src: &dyn Fn(&str) -> R,
    ) -> Result<Vec<Change>, Refused> {
        self.blob.clear();
        // (a number the script could not draw (NaN, past the canvas's range) made 0 or the range's end: data such as
        //  a frame time may hold one, and one should not refuse the mod's whole tree)
        #[allow(clippy::cast_possible_truncation)]
        let lim = crate::canvas::DRAW_COORD as f32;
        self.blob.extend(blob.as_chunks::<4>().0.iter().map(|b| {
            let v = f32::from_le_bytes(*b);
            if v.is_nan() { 0.0 } else { v.clamp(-lim, lim) }
        }));
        let out = self.commit_ops(batch, grants, src);
        self.blob.clear();
        out
    }

    fn commit_ops(&mut self, batch: &Value, grants: Grants, src: &dyn Fn(&str) -> R) -> Result<Vec<Change>, Refused> {
        let list = ops::parse(batch)?;
        let styles = self.styles.clone();
        let mut j = Journal::default();
        let mut gone = HashSet::new();
        let mut out = Vec::with_capacity(list.len());
        for (at, op) in list.iter().enumerate() {
            if let Err(why) = self.apply(op, grants, src, &mut gone, &mut out, &mut j) {
                self.undo(j, styles);
                return Err(Refused { at, op: op.name(), why });
            }
        }
        Ok(out)
    }

    /// Node `id` noted in the journal as it is now, before the batch first changes it (after a reset, the tree the
    /// reset found is noted whole).
    fn touch(&self, j: &mut Journal, id: u32) {
        if j.before_reset.is_none() {
            j.nodes.entry(id).or_insert_with(|| self.nodes.get(&id).cloned());
        }
    }

    /// The tree as it was before the batch the journal is of.
    fn undo(&mut self, j: Journal, styles: HashSet<u32>) {
        if let Some(all) = j.before_reset {
            self.nodes = all;
        }
        for (id, was) in j.nodes {
            match was {
                Some(n) => {
                    self.nodes.insert(id, n);
                }
                None => {
                    self.nodes.remove(&id);
                }
            }
        }
        self.styles = styles;
    }

    fn get(&self, id: u32) -> R<&Node> {
        self.nodes.get(&id).ok_or_else(|| format!("there is no node {id}"))
    }

    fn depth_above(&self, mut id: u32) -> usize {
        let mut d = 0;
        while let Some(n) = self.nodes.get(&id) {
            d += 1;
            if n.parent == 0 || d > caps::DEPTH {
                break;
            }
            id = n.parent;
        }
        d
    }

    fn height(&self, id: u32) -> usize {
        let mut most = 0;
        let mut stack = vec![(id, 1usize)];
        while let Some((x, d)) = stack.pop() {
            most = most.max(d);
            if d > caps::DEPTH {
                break;
            }
            if let Some(n) = self.nodes.get(&x) {
                stack.extend(n.children.iter().map(|c| (*c, d + 1)));
            }
        }
        most
    }

    fn subtree(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(x) = stack.pop() {
            out.push(x);
            if let Some(n) = self.nodes.get(&x) {
                stack.extend(n.children.iter().copied());
            }
        }
        out
    }

    fn unlink(&mut self, id: u32, j: &mut Journal) {
        let parent = self.nodes.get(&id).map_or(0, |n| n.parent);
        self.touch(j, parent);
        self.touch(j, id);
        if let Some(p) = self.nodes.get_mut(&parent) {
            p.children.retain(|c| *c != id);
        }
        if let Some(n) = self.nodes.get_mut(&id) {
            n.parent = 0;
        }
    }

    #[allow(clippy::too_many_lines)]
    fn apply(
        &mut self,
        op: &Op<'_>,
        grants: Grants,
        src: &dyn Fn(&str) -> R,
        gone: &mut HashSet<u32>,
        out: &mut Vec<Change>,
        j: &mut Journal,
    ) -> R {
        match *op {
            Op::Style(sid, def) => {
                if self.styles.contains(&sid) {
                    return Err(format!("style {sid} is defined already: a style never changes (define another)"));
                }
                if self.styles.len() >= caps::STYLES {
                    return Err(format!("a mod defines at most {} styles", caps::STYLES));
                }
                let bytes = serde_json::to_string(def).map_or(usize::MAX, |s| s.len());
                if bytes > caps::STYLE_BYTES {
                    return Err(format!("a style's definition is at most {} bytes of JSON", caps::STYLE_BYTES));
                }
                let d = style::parse_def(def)?;
                self.styles.insert(sid);
                out.push(Change::Style(sid, Arc::new(d)));
            }
            Op::Unstyle(sid) => {
                if !self.styles.contains(&sid) {
                    return Err(format!("there is no style {sid}"));
                }
                if let Some((id, _)) =
                    self.nodes.iter().find(|(_, n)| n.props.style.as_ref().is_some_and(|s| s.contains(&sid)))
                {
                    return Err(format!("style {sid} is named by node {id}: a style is let go once no node names it"));
                }
                self.styles.remove(&sid);
                out.push(Change::Unstyle(sid));
            }
            Op::Create(id, kind, props) => {
                if self.nodes.contains_key(&id) {
                    return Err(format!("node {id} is there already"));
                }
                if gone.contains(&id) {
                    return Err(format!("node {id} was removed in this batch: its id is free from the next"));
                }
                if self.nodes.len() >= caps::NODES {
                    return Err(format!("a mod has at most {} nodes", caps::NODES));
                }
                let mut p = NodeProps::default();
                if let Some(o) = props {
                    p.apply(kind, o, src)?;
                }
                let p = Arc::new(p);
                self.touch(j, id);
                self.nodes.insert(
                    id,
                    Node { kind, parent: 0, children: Vec::new(), props: Arc::clone(&p), mount: None, draw: None },
                );
                out.push(Change::Create(id, kind, p));
            }
            Op::Set(id, props) => {
                let n = self.get(id)?;
                let mut p = (*n.props).clone();
                p.apply(n.kind, props, src)?;
                let p = Arc::new(p);
                self.touch(j, id);
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.props = Arc::clone(&p);
                }
                out.push(Change::Props(id, p));
            }
            Op::Text(id, t) => {
                if self.get(id)?.kind != Kind::Text {
                    return Err(format!("node {id} is no Text"));
                }
                out.push(Change::Text(id, Arc::from(t)));
            }
            Op::Insert { parent, id, before } => {
                let pk = self.get(parent)?.kind;
                if !pk.has_children() {
                    return Err(format!("a {} holds no children", pk.name()));
                }
                if self.get(id)?.mount.is_some() {
                    return Err(format!("node {id} is a mounted root: unmount it first"));
                }
                // (no cycle: parent is not id nor under it)
                let mut up = parent;
                while up != 0 {
                    if up == id {
                        return Err(format!("node {id} would be inside itself"));
                    }
                    up = self.nodes.get(&up).map_or(0, |n| n.parent);
                }
                if before != 0 {
                    if before == id {
                        return Err("a node goes before another, not before itself".into());
                    }
                    if self.get(before)?.parent != parent {
                        return Err(format!("node {before} is no child of {parent}"));
                    }
                }
                if self.depth_above(parent) + self.height(id) > caps::DEPTH {
                    return Err(format!("a tree is at most {} deep", caps::DEPTH));
                }
                self.unlink(id, j);
                self.touch(j, parent);
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.parent = parent;
                }
                if let Some(p) = self.nodes.get_mut(&parent) {
                    let at = if before == 0 { None } else { p.children.iter().position(|c| *c == before) };
                    match at {
                        Some(i) => p.children.insert(i, id),
                        None => p.children.push(id),
                    }
                }
                out.push(Change::Insert { parent, id, before });
            }
            Op::Remove(id) => {
                self.get(id)?;
                self.unlink(id, j);
                for x in self.subtree(id) {
                    self.touch(j, x);
                    self.nodes.remove(&x);
                    gone.insert(x);
                }
                out.push(Change::Remove(id));
            }
            Op::Reset => {
                // (everything goes at once, with no exit played (the UI thread's Change::Reset): an id is free again
                // in the same batch, as a screen built anew after a reset reuses its own)
                gone.clear();
                if j.before_reset.is_none() {
                    j.before_reset = Some(std::mem::take(&mut self.nodes));
                } else {
                    self.nodes.clear();
                }
                self.styles.clear();
                out.push(Change::Reset);
            }
            Op::Mount(id, surface) => {
                if !grants.allows(surface) {
                    return Err(format!(
                        "a {} root needs the permission \"{}\"",
                        surface_name(surface),
                        surface.permission()
                    ));
                }
                let n = self.get(id)?;
                if n.parent != 0 {
                    return Err(format!("node {id} is inside another: only a root is mounted"));
                }
                if matches!(surface, Surface::Window { .. }) && n.kind != Kind::Window {
                    return Err("a window's root is a Window".into());
                }
                if (surface == Surface::World) != (n.kind == Kind::World) {
                    return Err(
                        "a World is mounted on the \"world\" surface, and that surface's root is a World".into()
                    );
                }
                let count = |f: &dyn Fn(Surface) -> bool| self.mounts().filter(|(m, s)| *m != id && f(*s)).count();
                let (most, many) = match surface {
                    Surface::Window { .. } => (caps::WINDOWS, count(&|s| matches!(s, Surface::Window { .. }))),
                    Surface::Hud { .. } => (caps::HUD_ROOTS, count(&|s| matches!(s, Surface::Hud { .. }))),
                    Surface::Settings => (1, count(&|s| s == Surface::Settings)),
                    Surface::Debug => (1, count(&|s| s == Surface::Debug)),
                    Surface::World => (caps::WORLD_ROOTS, count(&|s| s == Surface::World)),
                    Surface::Slot { .. } => (caps::SLOT_FILLS, count(&|s| matches!(s, Surface::Slot { .. }))),
                    Surface::Screen => (1, count(&|s| s == Surface::Screen)),
                    Surface::ScreenOverHost => (1, count(&|s| s == Surface::ScreenOverHost)),
                };
                if many >= most {
                    return Err(format!("a mod has at most {most} {} mounted", surface_name(surface)));
                }
                self.touch(j, id);
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.mount = Some(surface);
                }
                out.push(Change::Mount(id, surface));
            }
            Op::Unmount(id) => {
                if self.get(id)?.mount.is_none() {
                    return Err(format!("node {id} is not mounted"));
                }
                self.touch(j, id);
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.mount = None;
                }
                out.push(Change::Unmount(id));
            }
            Op::Lifetime(id, secs) => {
                if self.get(id)?.mount.is_none() {
                    return Err(format!("node {id} is not mounted: a lifetime is a mounted root's"));
                }
                out.push(Change::Lifetime(id, secs));
            }
            Op::Draw(id, cmds, at) => {
                if self.get(id)?.kind != Kind::Canvas {
                    return Err(format!("node {id} is no Canvas"));
                }
                let blob = self.blob.get(at..).unwrap_or(&[]);
                let list = Arc::new(canvas::parse_with(cmds, blob)?);
                for s in list.images() {
                    src(s).map_err(|e| format!("an image's src: {e}"))?;
                }
                self.touch(j, id);
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.draw = Some(Arc::clone(&list));
                }
                out.push(Change::Draw(id, list));
            }
        }
        Ok(())
    }
}

fn surface_name(s: Surface) -> &'static str {
    match s {
        Surface::Hud { .. } => "HUD",
        Surface::Window { .. } => "window",
        Surface::World => "World root",
        Surface::Slot { .. } => "slot filler",
        Surface::Settings => "settings page",
        Surface::Debug => "debug page",
        Surface::Screen | Surface::ScreenOverHost => "screen",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ALL: Grants = Grants { hud: true, window: true, settings: true, world: true };

    fn ok(_: &str) -> R {
        Ok(())
    }

    #[test]
    fn a_batch_is_kept_whole_or_not_at_all() {
        let mut s = Shadow::default();
        let ch = s
            .commit(
                &json!([
                    ["create", 1, "Box", null],
                    ["create", 2, "Text", null],
                    ["insert", 1, 2, 0],
                    ["text", 2, "hi"],
                    ["mount", 1, "hud", null]
                ]),
                ALL,
                &ok,
            )
            .unwrap();
        assert_eq!(ch.len(), 5);
        assert_eq!(s.len(), 2);
        let e = s.commit(&json!([["create", 3, "Box", null], ["insert", 2, 3, 0]]), ALL, &ok).unwrap_err();
        assert_eq!(e.at, 1);
        assert!(e.why.contains("holds no children"));
        assert_eq!(s.len(), 2, "the refused batch made nothing");
    }

    #[test]
    fn a_refused_batch_undoes_every_op_before_it_a_reset_too() {
        let mut s = Shadow::default();
        let tree = json!([
            ["style", 1, {"padding": 4}],
            ["create", 1, "Box", null],
            ["create", 2, "Text", {"style": 1}],
            ["create", 3, "Box", null],
            ["insert", 1, 2, 0],
            ["insert", 1, 3, 0],
            ["mount", 1, "hud", null]
        ]);
        s.commit(&tree, ALL, &ok).unwrap();
        let seen = |s: &Shadow| {
            let mut v: Vec<_> = s.nodes.iter().map(|(k, n)| (*k, format!("{n:?}"))).collect();
            v.sort();
            format!("{:?}", (v, s.styles.iter().copied().collect::<BTreeSet<_>>()))
        };
        let before = seen(&s);
        // (moved, changed, made, removed, a style added: then an op refused)
        let bad = json!([
            ["insert", 1, 3, 2],
            ["set", 2, {"style": null}],
            ["style", 2, {"padding": 8}],
            ["create", 4, "Box", null],
            ["insert", 3, 4, 0],
            ["remove", 2],
            ["unmount", 1],
            ["insert", 2, 9, 0]
        ]);
        assert!(s.commit(&bad, ALL, &ok).is_err());
        assert_eq!(seen(&s), before, "every op undone");
        let reset =
            json!([["remove", 3], ["reset"], ["create", 1, "Box", null], ["create", 5, "Box", null], ["unstyle", 1]]);
        assert!(s.commit(&reset, ALL, &ok).is_err());
        assert_eq!(seen(&s), before, "a reset undone too");
    }

    #[test]
    fn cycles_mounts_and_permissions_are_refused() {
        let mut s = Shadow::default();
        s.commit(&json!([["create", 1, "Box", null], ["create", 2, "Box", null], ["insert", 1, 2, 0]]), ALL, &ok)
            .unwrap();
        assert!(s.commit(&json!([["insert", 2, 1, 0]]), ALL, &ok).unwrap_err().why.contains("inside itself"));
        assert!(s.commit(&json!([["mount", 2, "hud", null]]), ALL, &ok).unwrap_err().why.contains("only a root"));
        assert!(s.commit(&json!([["mount", 1, "window", null]]), ALL, &ok).unwrap_err().why.contains("is a Window"));
        let none = Grants::default();
        assert!(s.commit(&json!([["mount", 1, "hud", null]]), none, &ok).unwrap_err().why.contains("\"ui.hud\""));
    }

    #[test]
    fn an_id_removed_is_free_only_in_a_later_batch_and_styles_never_change() {
        let mut s = Shadow::default();
        s.commit(&json!([["create", 1, "Box", null], ["style", 7, {"padding": 4}]]), ALL, &ok).unwrap();
        assert!(s.commit(&json!([["remove", 1], ["create", 1, "Box", null]]), ALL, &ok).is_err());
        s.commit(&json!([["remove", 1]]), ALL, &ok).unwrap();
        s.commit(&json!([["create", 1, "Box", null]]), ALL, &ok).unwrap();
        assert!(s.commit(&json!([["style", 7, {"padding": 8}]]), ALL, &ok).unwrap_err().why.contains("never changes"));
    }

    #[test]
    fn after_a_reset_every_id_is_free_in_the_same_batch() {
        // (a screen built anew each time, its own ids again: the engine's start-up screen, the menu frame)
        let mut s = Shadow::default();
        let tree = json!([["reset"], ["style", 1, {"padding": 4}], ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]);
        s.commit(&tree, ALL, &ok).unwrap();
        let again = s.commit(&tree, ALL, &ok).unwrap();
        assert!(matches!(again.first(), Some(Change::Reset)));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn a_style_is_let_go_only_once_no_node_names_it() {
        let mut s = Shadow::default();
        s.commit(&json!([["style", 3, {"padding": 4}], ["create", 1, "Box", {"style": 3}]]), ALL, &ok).unwrap();
        let e = s.commit(&json!([["unstyle", 3]]), ALL, &ok).unwrap_err();
        assert!(e.why.contains("named by node 1"), "{e}");
        let c = s.commit(&json!([["set", 1, {"style": null}], ["unstyle", 3]]), ALL, &ok).unwrap();
        assert!(matches!(c.last(), Some(Change::Unstyle(3))));
        assert!(s.commit(&json!([["unstyle", 3]]), ALL, &ok).unwrap_err().why.contains("no style 3"));
        // (its count freed: defined again under the same id, a new definition)
        s.commit(&json!([["style", 3, {"padding": 8}]]), ALL, &ok).unwrap();
    }

    #[test]
    fn depth_is_capped() {
        let mut s = Shadow::default();
        let mut ops = vec![json!(["create", 1, "Box", null])];
        for i in 2..=caps::DEPTH + 1 {
            ops.push(json!(["create", i, "Box", null]));
            ops.push(json!(["insert", i - 1, i, 0]));
        }
        let e = s.commit(&Value::Array(ops), ALL, &ok).unwrap_err();
        assert!(e.why.contains("deep"));
    }
}
