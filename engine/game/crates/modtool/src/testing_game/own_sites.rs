//! The fake game's build of the mod's own hook sites (`claysong/hooks`, the unsafe tier): its `sites.toml` read by the
//! builder's own reader (`sites::modsites`), and the build's list (`mod_sites.txt`) written as the builder writes it,
//! each site given a slot of the pool (or none, with why, for a mod a test says the build did not take:
//! `game.sites.notBuilt`). The API's hooks service reads that list as the game reads it at start. A test reaches a
//! site as the game's code would (`game.sites.reach`): the slot's registers set from the arguments, and the slot's
//! call made, the hooks service deciding what runs then and what is told at the next frame.

use std::path::Path;

use serde_json::{Value as J, json};
use sites::modsites::{self, ListRow, ModSite, SiteRow};
use sites::{Form, Shape, Thread};

/// The mod's sites as the fake build placed them: each site's name, slot and arguments.
#[derive(Debug, Default)]
pub struct Sites {
    built: Vec<(String, Option<usize>, Vec<sites::Arg>)>,
}

/// The fake build's list of the mod's sites, its text (`None`: the mod has no `sites.toml`, or one the build cannot
/// read; a test of such a mod reads the check's message from `mod check`). `not_built`: the site the build did not
/// find, and why: the mod is then left out whole, each row with that why, as the builder leaves it.
pub fn build(root: &Path, id: &str, not_built: Option<&(String, String)>) -> Option<(String, Sites)> {
    let text = std::fs::read_to_string(root.join("sites.toml")).ok()?;
    let rows = match modsites::parse_mod_table(&text, "sites.toml") {
        Ok(r) => r,
        Err(e) => {
            host_sys::log::warn(&format!("mods: {id}: sites.toml: {e}"));
            return None;
        }
    };
    let note = not_built.map(|(name, why)| format!("{name}: {why}")).unwrap_or_default();
    let mut out = Sites::default();
    let mut list = Vec::new();
    let mut next = 0usize;
    for r in &rows {
        let row = match r {
            ModSite::Own { site, .. } => {
                let slot = note.is_empty().then(|| {
                    next += 1;
                    next - 1
                });
                let c = site.code();
                out.built.push((site.name.clone(), slot, site.args.clone()));
                SiteRow {
                    name: site.name.clone(),
                    slot,
                    thread: site.thread,
                    shape: site.shape,
                    at: c.map_or(Form::Entry, |c| c.form),
                    can_return: c.is_some_and(|c| c.can_return),
                    rule: c.and_then(|c| c.rule.as_ref().map(|r| r.rule)),
                    args: site.args.clone(),
                    engine: None,
                }
            }
            // (one of the game's sites by name: the builder's row of it when the build's table does not say)
            ModSite::Engine { name, target } => SiteRow {
                name: name.clone(),
                slot: None,
                thread: Thread::Worker,
                shape: Shape::Event,
                at: Form::Entry,
                can_return: false,
                rule: None,
                args: Vec::new(),
                engine: Some(target.clone()),
            },
        };
        list.push(ListRow { id: id.to_owned(), hash: "fake".into(), site: Some(row), note: note.clone() });
    }
    Some((modsites::list_text(&list), out))
}

impl Sites {
    /// The game reaches site `name` with `args` (by the arguments' names): `{ answer, args, off? }`, `args` the
    /// arguments as the call left them for a site that may change them, else null.
    pub fn reach(&self, name: &str, args: &J) -> Result<J, String> {
        let Some((_, slot, defs)) = self.built.iter().find(|(n, _, _)| n == name) else {
            return Err(format!("sites.reach: the mod has no site \"{name}\""));
        };
        let Some(slot) = slot.and_then(|s| u32::try_from(s).ok()) else {
            return Ok(json!({ "answer": false, "args": null, "off": true }));
        };
        if !game_sites::modsite::fake_on(slot) {
            return Ok(json!({ "answer": false, "args": null, "off": true }));
        }
        let mut c = host_sys::Ctx::zeroed();
        for d in defs {
            let v = d.name.as_deref().and_then(|n| args.get(n));
            let bits = match v {
                Some(J::Bool(b)) => u64::from(*b),
                Some(J::Number(n)) if d.ty.name() == "f32" => u64::from((n.as_f64().unwrap_or(0.0) as f32).to_bits()),
                Some(J::Number(n)) if d.ty.name() == "f64" => n.as_f64().unwrap_or(0.0).to_bits(),
                Some(J::Number(n)) => n.as_u64().or_else(|| n.as_i64().map(|i| i as u64)).unwrap_or(0),
                Some(J::String(s)) => s.parse::<u64>().or_else(|_| s.parse::<i64>().map(|i| i as u64)).unwrap_or(0),
                _ => 0,
            };
            let r = usize::from(d.reg);
            match d.class.letter() {
                'x' | 'w' => c.x[r] = bits,
                _ => c.vreg[r] = [bits, 0],
            }
        }
        let before = c.x;
        let before_v = c.vreg;
        let answer = game_sites::modsite::fake_call(&mut c, slot);
        // (a site's arguments come back when the call changed one: a serial filter's)
        let changed = c.x != before || c.vreg != before_v;
        let back = if changed {
            let mut o = serde_json::Map::new();
            for d in defs {
                let Some(n) = &d.name else { continue };
                let r = usize::from(d.reg);
                let bits = match d.class.letter() {
                    'x' | 'w' => c.x[r],
                    _ => c.vreg[r][0],
                };
                o.insert(n.clone(), json!(bits));
            }
            J::Object(o)
        } else {
            J::Null
        };
        Ok(json!({ "answer": answer != 0, "args": back }))
    }

    /// What `hooks.setValue` set for a data rule site (0: off).
    pub fn value(&self, name: &str) -> f64 {
        self.built
            .iter()
            .find(|(n, _, _)| n == name)
            .and_then(|(_, s, _)| s.and_then(|s| u32::try_from(s).ok()))
            .map_or(0.0, |s| f64::from(game_sites::modsite::fake_value(s)))
    }
}
