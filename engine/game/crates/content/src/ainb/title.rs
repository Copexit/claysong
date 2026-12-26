//! The title screen's skip: the game's title graph (`Sequence/NormalTitle.module.ainb`) changed so that, with a save,
//! it goes from the title's setup straight to the saved-game load, with no title screen, file list or check shown
//! (the Skip title screen mod, through `storage.saves.skipTitle`; `api::title_skip` serves the changed copy).
//!
//! The graph is found by its shape, never by offsets: the one bool selector fed by `SeqQueryIsExistSave` (its `True`
//! child is the title's sequence, of three children: its setup, its button wait and the wait's result), the one
//! sequence with `TitleToMainWithLoadSave.module` among its children (the load that Continue, a save card and Yes end
//! in), and the one two-child simultaneous node that hides the title and stops its animation (the title's teardown).
//! Two links change: the wait's to the teardown, the result's to the load. The selector and the title's setup (the
//! maps' preload, Master Quest mode, the account's save) still run as the game has them. Ported from #2464's C title
//! graph.
//!
//! The bytes are the game's (or a mod's copy), so nothing in them is trusted: every read is bounded, and a graph of any
//! other shape is refused untouched.

use crate::bin::{cstr_at, put_u32, u16_at, u32_at};

const HEADER: usize = 0x74;
const COMMAND: usize = 0x18;
const NODE: usize = 0x3C;
const BODY: usize = 0xA4;
/// Node kinds (the node's u16 at +0).
const SEQUENTIAL: u16 = 2;
const SIMULTANEOUS: u16 = 3;
const RESULT: u16 = 5;
const BOOL_SELECTOR: u16 = 7;
/// Hero groups (the body's (count, first) pairs at +0x90).
const CONNECTION_INPUT: usize = 0;
const CONNECTION_CHILD: usize = 2;
const CONNECTION_RESULT_INPUT: usize = 4;

/// What a change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// The two links were changed.
    Changed,
    /// The graph already goes straight to the load (a copy changed before): left as it is.
    Already,
}

/// Why a graph was left untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Not a graph of version 0x408, or its tables lie past the file.
    #[error("not a script graph of version 0x408")]
    NotAGraph,
    /// Not exactly one save selector and one saved-game load.
    #[error("not exactly one save selector and one saved-game load")]
    NotOne,
    /// The title's wait, its result or the teardown are not the shape the skip knows.
    #[error("the title's wait, its result or its teardown did not match")]
    Route,
}

/// A connection: where its target is written, and the target and name.
struct Connection<'a> {
    at: usize,
    target: u32,
    name: &'a [u8],
}

struct Graph<'a> {
    b: &'a [u8],
    nodes: u32,
    node_base: usize,
    strings: usize,
}

impl<'a> Graph<'a> {
    fn read(b: &'a [u8]) -> Result<Self, Refused> {
        let ok = b.get(..4) == Some(b"AIB ") && u32_at(b, 4) == Some(super::VERSION);
        let (Some(commands), Some(nodes), Some(strings)) = (u32_at(b, 0x0c), u32_at(b, 0x10), u32_at(b, 0x24)) else {
            return Err(Refused::NotAGraph);
        };
        if !ok || commands > 64 || nodes > 4096 {
            return Err(Refused::NotAGraph);
        }
        let node_base = HEADER + commands as usize * COMMAND;
        let strings = strings as usize;
        if node_base + nodes as usize * NODE > b.len() || strings >= b.len() {
            return Err(Refused::NotAGraph);
        }
        Ok(Self { b, nodes, node_base, strings })
    }

    fn at(&self, node: u32) -> usize {
        self.node_base + node as usize * NODE
    }

    fn kind(&self, node: u32) -> Option<u16> {
        u16_at(self.b, self.at(node))
    }

    fn string(&self, offset: u32) -> Option<&'a [u8]> {
        cstr_at(self.b, self.strings.checked_add(offset as usize)?)
    }

    fn name(&self, node: u32) -> Option<&'a [u8]> {
        self.string(u32_at(self.b, self.at(node) + 8)?)
    }

    fn named(&self, node: u32, name: &str) -> bool {
        self.name(node) == Some(name.as_bytes())
    }

    /// The links of one group of a node, in order (a bad entry ends them).
    fn links(&self, node: u32, group: usize) -> Vec<Connection<'a>> {
        let mut out = Vec::new();
        let Some(body) = u32_at(self.b, self.at(node) + 20).map(|b| b as usize) else { return out };
        if body + BODY > self.b.len() {
            return out;
        }
        let (count, first) = (self.b[body + 0x90 + 2 * group], self.b[body + 0x91 + 2 * group]);
        for i in 0..usize::from(count) {
            let Some(at) = u32_at(self.b, body + BODY + 4 * (usize::from(first) + i)).map(|a| a as usize) else {
                break;
            };
            let (Some(target), Some(name)) = (u32_at(self.b, at), u32_at(self.b, at + 4)) else { break };
            if target >= self.nodes {
                break;
            }
            out.push(Connection { at, target, name: self.string(name).unwrap_or_default() });
        }
        out
    }

    /// The `True` child of a bool selector fed by `SeqQueryIsExistSave` with one `True` and one `False`.
    fn save_selector(&self, node: u32) -> Option<u32> {
        if self.kind(node) != Some(BOOL_SELECTOR)
            || !self.links(node, CONNECTION_INPUT).iter().any(|l| self.named(l.target, "SeqQueryIsExistSave"))
        {
            return None;
        }
        let children = self.links(node, CONNECTION_CHILD);
        let yes: Vec<_> = children.iter().filter(|l| l.name == b"True").collect();
        let no = children.iter().filter(|l| l.name == b"False").count();
        (yes.len() == 1 && no == 1).then(|| yes[0].target)
    }

    /// A sequence with `TitleToMainWithLoadSave.module` among its children.
    fn load_sequence(&self, node: u32) -> bool {
        self.kind(node) == Some(SEQUENTIAL)
            && self.links(node, CONNECTION_CHILD).iter().any(|l| self.named(l.target, "TitleToMainWithLoadSave.module"))
    }

    /// The simultaneous node of two children that hide the title and stop its animation.
    fn teardown(&self, node: u32) -> bool {
        if self.kind(node) != Some(SIMULTANEOUS) {
            return false;
        }
        let c = self.links(node, CONNECTION_CHILD);
        let n = |name| c.iter().filter(|l| self.named(l.target, name)).count();
        c.len() == 2 && n("SeqOneShotSetScreenVisible") == 1 && n("SeqOneShotRequestStopAnimationScreen") == 1
    }

    /// The one node `f` holds for, else `None`.
    fn one(&self, f: impl Fn(u32) -> bool) -> Option<u32> {
        let mut found = (0..self.nodes).filter(|&i| f(i));
        let first = found.next()?;
        found.next().is_none().then_some(first)
    }
}

/// Changes the title graph `b` in place so its save branch goes straight to the saved-game load. A refusal leaves
/// every byte as it was.
pub fn skip_title(b: &mut [u8]) -> Result<Skipped, Refused> {
    let (wait_at, result_at, teardown, load) = {
        let g = Graph::read(b)?;
        let titles: Vec<u32> = (0..g.nodes).filter_map(|i| g.save_selector(i)).collect();
        let (&[title], Some(load)) = (titles.as_slice(), g.one(|i| g.load_sequence(i))) else {
            return Err(Refused::NotOne);
        };
        let teardown = g.one(|i| g.teardown(i)).ok_or(Refused::Route)?;
        let children = g.links(title, CONNECTION_CHILD);
        if g.kind(title) != Some(SEQUENTIAL) || children.len() != 3 {
            return Err(Refused::Route);
        }
        let (wait, result) = (&children[1], &children[2]);
        if wait.target == teardown && result.target == load {
            return Ok(Skipped::Already);
        }
        let inputs = g.links(result.target, CONNECTION_RESULT_INPUT);
        if !g.named(wait.target, "SeqExecuteWaitScreenButtonInput")
            || g.kind(result.target) != Some(RESULT)
            || inputs.len() != 1
            || inputs[0].target != wait.target
            || wait.at == result.at
        {
            return Err(Refused::Route);
        }
        (wait.at, result.at, teardown, load)
    };
    put_u32(b, wait_at, teardown);
    put_u32(b, result_at, load);
    Ok(Skipped::Changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bin::put_u16;

    const CLS: u16 = 0;

    type Node = (u16, &'static str, Vec<(usize, Vec<(u32, &'static str)>)>);
    /// Where each connection's target is written, by (node, group, index).
    type Records = Vec<((usize, usize, usize), usize)>;

    /// A small graph in the game's layout (none of the game's bytes), and where each connection's target is written, by
    /// (node, group, index).
    fn graph(nodes: &[Node]) -> (Vec<u8>, Records) {
        let mut strings = vec![0u8];
        let mut string = |s: &str| -> u32 {
            let at = strings.len() as u32;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            at
        };
        let node_base = HEADER + COMMAND;
        let body_base = node_base + NODE * nodes.len();
        let (mut rows, mut bodies, mut records) = (Vec::new(), Vec::new(), Vec::new());
        for (n, (kind, name, groups)) in nodes.iter().enumerate() {
            let body_at = body_base + bodies.len();
            let flat: Vec<(usize, usize, u32, &str)> = (0..10)
                .flat_map(|g| {
                    groups
                        .iter()
                        .filter(move |(gg, _)| *gg == g)
                        .flat_map(move |(_, ls)| ls.iter().enumerate().map(move |(i, (t, nm))| (g, i, *t, *nm)))
                })
                .collect();
            let mut body = vec![0u8; BODY + 12 * flat.len()];
            for g in 0..10 {
                let first = flat.iter().position(|f| f.0 == g).unwrap_or(0);
                body[0x90 + 2 * g] = flat.iter().filter(|f| f.0 == g).count() as u8;
                body[0x91 + 2 * g] = first as u8;
            }
            for (k, (g, i, target, connection_name)) in flat.iter().enumerate() {
                let rec = BODY + 4 * flat.len() + 8 * k;
                put_u32(&mut body, BODY + 4 * k, (body_at + rec) as u32);
                put_u32(&mut body, rec, *target);
                put_u32(&mut body, rec + 4, string(connection_name));
                records.push(((n, *g, *i), body_at + rec));
            }
            bodies.extend(body);
            let mut row = vec![0u8; NODE];
            put_u16(&mut row, 0, *kind);
            put_u16(&mut row, 2, n as u16);
            put_u32(&mut row, 8, string(name));
            put_u32(&mut row, 20, body_at as u32);
            rows.extend(row);
        }
        let mut b = vec![0u8; HEADER + COMMAND];
        b[..4].copy_from_slice(b"AIB ");
        put_u32(&mut b, 4, super::super::VERSION);
        put_u32(&mut b, 0x0c, 1);
        put_u32(&mut b, 0x10, nodes.len() as u32);
        put_u32(&mut b, 0x24, (body_base + bodies.len()) as u32);
        b.extend(rows);
        b.extend(bodies);
        b.extend(strings);
        (b, records)
    }

    fn title(result_input: u32, extra: &[Node]) -> Vec<Node> {
        let mut nodes: Vec<Node> = vec![
            (CLS, "SeqQueryIsExistSave", vec![]),
            (BOOL_SELECTOR, "", vec![(0, vec![(0, "Input")]), (2, vec![(2, "True"), (3, "False")])]),
            (SEQUENTIAL, "", vec![(2, vec![(11, ""), (4, ""), (5, "")])]),
            (SEQUENTIAL, "", vec![]),
            (CLS, "SeqExecuteWaitScreenButtonInput", vec![]),
            (RESULT, "", vec![(4, vec![(result_input, "")])]),
            (SEQUENTIAL, "", vec![(2, vec![(7, "")])]),
            (CLS, "TitleToMainWithLoadSave.module", vec![]),
            (SIMULTANEOUS, "", vec![(2, vec![(9, ""), (10, "")])]),
            (CLS, "SeqOneShotSetScreenVisible", vec![]),
            (CLS, "SeqOneShotRequestStopAnimationScreen", vec![]),
            (CLS, "TitleSetup", vec![]),
        ];
        nodes.extend_from_slice(extra);
        nodes
    }

    fn record(records: &Records, key: (usize, usize, usize)) -> usize {
        records.iter().find(|(k, _)| *k == key).unwrap().1
    }

    #[test]
    fn the_wait_and_its_result_lead_to_the_teardown_and_the_load_and_nothing_else_moves() {
        let (before, records) = graph(&title(4, &[]));
        let (wait_at, result_at) = (record(&records, (2, 2, 1)), record(&records, (2, 2, 2)));
        assert_eq!((u32_at(&before, wait_at), u32_at(&before, result_at)), (Some(4), Some(5)));
        let mut b = before.clone();
        assert_eq!(skip_title(&mut b), Ok(Skipped::Changed));
        assert_eq!((u32_at(&b, wait_at), u32_at(&b, result_at)), (Some(8), Some(6)));
        assert_eq!(b.iter().zip(&before).filter(|(x, y)| x != y).count(), 2, "two bytes: the two targets' low bytes");
        let changed = b.clone();
        assert_eq!(skip_title(&mut b), Ok(Skipped::Already));
        assert_eq!(b, changed);
    }

    #[test]
    fn every_cut_short_copy_is_refused_untouched_or_changed_the_same() {
        let (before, _) = graph(&title(4, &[]));
        let mut changed = before.clone();
        skip_title(&mut changed).unwrap();
        for cut in 0..before.len() {
            let mut part = before[..cut].to_vec();
            match skip_title(&mut part) {
                Err(_) => assert_eq!(part, before[..cut]),
                Ok(_) => assert_eq!(part, changed[..cut]),
            }
        }
    }

    #[test]
    fn another_shape_is_refused_untouched() {
        let two_teardowns: Node = (SIMULTANEOUS, "", vec![(2, vec![(9, ""), (10, "")])]);
        let two_loads: Node = (SEQUENTIAL, "", vec![(2, vec![(7, "")])]);
        let (mut version, _) = graph(&title(4, &[]));
        put_u32(&mut version, 4, 0x407);
        for (mut b, why) in [
            (version, Refused::NotAGraph),
            (graph(&title(4, &[two_teardowns])).0, Refused::Route),
            (graph(&title(11, &[])).0, Refused::Route),
            (graph(&title(4, &[two_loads])).0, Refused::NotOne),
        ] {
            let copy = b.clone();
            assert_eq!(skip_title(&mut b), Err(why));
            assert_eq!(b, copy);
        }
    }
}
