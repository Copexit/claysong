//! The UI thread's trees: a mod's nodes as the main thread kept them ([`crate::ops::Change`]s, which cannot fail
//! here), its styles' resolver, its images, and which of its roots changed since they were last laid out.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::canvas::CanvasList;
use crate::ops::{Change, Kind, NodeProps, Surface};
use crate::style::Resolver;

/// One node.
#[derive(Debug, Clone)]
pub struct Node {
    /// Its kind.
    pub kind: Kind,
    /// Its props.
    pub props: Arc<NodeProps>,
    /// A Text's text.
    pub text: Arc<str>,
    /// Its parent (0: none).
    pub parent: u32,
    /// Its children, in order.
    pub children: Vec<u32>,
    /// A Canvas's commands.
    pub draw: Option<Arc<CanvasList>>,
    /// Its surface, when it is a mounted root.
    pub mount: Option<Surface>,
}

/// An image a mod's tree names, once ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// Its id (a frame's).
    pub id: u32,
    /// Texels across.
    pub width: u32,
    /// Down.
    pub height: u32,
}

/// One mod's tree.
#[derive(Debug, Default)]
pub struct ModDoc {
    /// Its UI's serial.
    pub serial: u32,
    /// Its name, for its windows' title bars.
    pub name: Arc<str>,
    /// Its mod's id (slots are named by it).
    pub id: Arc<str>,
    /// Its nodes by its ids.
    pub nodes: HashMap<u32, Node>,
    /// Its styles.
    pub styles: Resolver,
    /// Its images by src.
    pub images: HashMap<Arc<str>, ImageRef>,
    /// Its mounted roots, in the order mounted.
    pub roots: Vec<u32>,
    /// Roots changed since they were laid out.
    pub dirty: BTreeSet<u32>,
    /// Every root changed (a style defined, the theme, a reset).
    pub all_dirty: bool,
}

/// A doc's slots: (hash, Slot id) of its named ones, (mod id, Slot id) of its ModPages.
pub type Slots = (Vec<(u64, u32)>, Vec<(Arc<str>, u32)>);

impl ModDoc {
    /// A mod's new tree.
    #[must_use]
    pub fn new(serial: u32, name: Arc<str>) -> Self {
        Self { serial, name, ..Self::default() }
    }

    /// Its Slot nodes' hashes ([`crate::ops::slot_hash`] of the mod's id and the slot's name) and ids, and its ModPage
    /// slots' (a Slot with `of`: another mod's settings page) mod ids and ids.
    #[must_use]
    pub fn slots(&self) -> Slots {
        let (mut named, mut pages) = (Vec::new(), Vec::new());
        for (id, n) in &self.nodes {
            if n.kind != crate::ops::Kind::Slot {
                continue;
            }
            if let Some(of) = &n.props.slot_of {
                pages.push((Arc::clone(of), *id));
            } else if let Some(name) = &n.props.slot {
                named.push((crate::ops::slot_hash(&self.id, name), *id));
            }
        }
        (named, pages)
    }

    /// The root of `id`'s tree.
    #[must_use]
    pub fn root_of(&self, mut id: u32) -> u32 {
        let mut steps = 0;
        while let Some(n) = self.nodes.get(&id) {
            if n.parent == 0 || steps > crate::caps::DEPTH {
                break;
            }
            id = n.parent;
            steps += 1;
        }
        id
    }

    /// `id`'s root marked changed.
    pub fn touch(&mut self, id: u32) {
        let r = self.root_of(id);
        self.dirty.insert(r);
    }

    fn unlink(&mut self, id: u32) {
        let parent = self.nodes.get(&id).map_or(0, |n| n.parent);
        if let Some(p) = self.nodes.get_mut(&parent) {
            p.children.retain(|c| *c != id);
        }
        if let Some(n) = self.nodes.get_mut(&id) {
            n.parent = 0;
        }
    }

    /// One change kept by the main thread.
    pub fn apply(&mut self, c: Change) {
        match c {
            Change::Style(sid, def) => {
                self.styles.define(sid, def);
                self.all_dirty = true;
            }
            // (no node names it: nothing to lay out again)
            Change::Unstyle(sid) => self.styles.undefine(sid),
            Change::Create(id, kind, props) => {
                let n =
                    Node { kind, props, text: Arc::from(""), parent: 0, children: Vec::new(), draw: None, mount: None };
                self.nodes.insert(id, n);
            }
            Change::Props(id, props) => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.props = props;
                }
                self.touch(id);
            }
            Change::Text(id, t) => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.text = t;
                }
                self.touch(id);
            }
            Change::Insert { parent, id, before } => {
                self.touch(id);
                self.unlink(id);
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
                self.touch(parent);
            }
            Change::Remove(id) => {
                self.touch(id);
                self.unlink(id);
                let mut stack = vec![id];
                while let Some(x) = stack.pop() {
                    if let Some(n) = self.nodes.remove(&x) {
                        stack.extend(n.children);
                    }
                    self.roots.retain(|r| *r != x);
                    self.dirty.insert(x);
                }
            }
            Change::Reset => {
                for r in &self.roots {
                    self.dirty.insert(*r);
                }
                self.nodes.clear();
                self.roots.clear();
                self.styles.clear();
                self.all_dirty = true;
            }
            Change::Mount(id, s) => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.mount = Some(s);
                }
                if !self.roots.contains(&id) {
                    self.roots.push(id);
                }
                self.dirty.insert(id);
            }
            Change::Unmount(id) => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.mount = None;
                }
                self.roots.retain(|r| *r != id);
                self.dirty.insert(id);
            }
            // (the UI thread's own: crate::core)
            Change::Lifetime(..) => {}
            Change::Draw(id, list) => {
                if let Some(n) = self.nodes.get_mut(&id) {
                    n.draw = Some(list);
                }
                self.touch(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::{Grants, Shadow};
    use serde_json::json;

    #[test]
    fn the_ui_threads_tree_follows_the_main_threads() {
        let mut s = Shadow::default();
        let all = Grants { hud: true, window: true, settings: true, world: true };
        let ch = s
            .commit(
                &json!([
                    ["create", 1, "Box", null],
                    ["create", 2, "Text", null],
                    ["create", 3, "Text", null],
                    ["insert", 1, 2, 0],
                    ["insert", 1, 3, 2],
                    ["text", 2, "b"],
                    ["mount", 1, "hud", null]
                ]),
                all,
                &|_| Ok(()),
            )
            .unwrap();
        let mut d = ModDoc::new(1, Arc::from("m"));
        for c in ch {
            d.apply(c);
        }
        assert_eq!(d.nodes[&1].children, vec![3, 2]);
        assert_eq!(&*d.nodes[&2].text, "b");
        assert_eq!(d.roots, vec![1]);
        assert!(d.dirty.contains(&1));
        d.dirty.clear();
        for c in s.commit(&json!([["remove", 3]]), all, &|_| Ok(())).unwrap() {
            d.apply(c);
        }
        assert_eq!(d.nodes[&1].children, vec![2]);
        assert!(d.dirty.contains(&1), "the root of what was removed");
    }
}
