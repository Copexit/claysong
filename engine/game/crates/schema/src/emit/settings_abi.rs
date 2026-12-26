//! The settings snapshot's layout, `LsSettings`, made from Claysong's own built-in native mods' `mod.toml` (#2434): the
//! area mods' first, in [`AREAS`]' order, then every other's by folder name (an optional one's, as `system/hdr`'s, read
//! their declared defaults while it is off). One field for each setting a native side reads (its `"abi"`), so the game, the renderer and the host agree on one typed struct and
//! no setting crosses by a number or a string of its key.
//!
//! Two outputs: the C header the renderer and the host include ([`paths::OUT_SETTINGS_ABI_H`]) and its Rust mirror in
//! `host-sys` ([`paths::OUT_SETTINGS_ABI_RS`]), each with the layout's hash, so a renderer built against another
//! layout is refused, not misread. `schema-gen --check` finds either stale.
//!
//! A field is named by its setting's key, each byte that is not a letter or a digit made `_` and a `_` at the end
//! dropped (`amd_anti-lag_2` is `amd_anti_lag_2`, `autosave:` is `autosave`). Its type by the setting's `"codec"`:
//! a whole number (`int32_t`), a size's two (`<name>_w`, `<name>_h`), or a device's choice and its id (`<name>` and
//! `<name>_id`, a NUL-ended UTF-8 text of [`ID_BYTES`] bytes at most). A binding (the Controls page's) is its Toggle's
//! whole number.

use std::fmt::Write as _;

use serde_json::Value as J;

use crate::error::{SchemaError, fail};
use crate::paths;
use crate::system_mods;

/// The bytes of a device's id field, its NUL included.
pub const ID_BYTES: usize = 512;

/// The area mods: the folders of `game/mods/` that declare the engine's own settings, their fields first.
pub const AREAS: [&str; 6] = ["audio", "controls", "developer", "gameplay", "graphics", "interface"];

/// One setting read natively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Its key in `longshot_options.ini`.
    pub key: String,
    /// Its field's name.
    pub name: String,
    /// The area mod that declares it.
    pub area: String,
    /// Its `"codec"` (`"int"` when none).
    pub codec: String,
    /// The sides that read it, as `"abi"` names them.
    pub readers: Vec<String>,
    /// A change takes effect at the next start.
    pub restart: bool,
}

impl Field {
    /// Its parts in the struct, in order: (name, C type, array bytes or 0).
    #[must_use]
    pub fn parts(&self) -> Vec<(String, &'static str, usize)> {
        match self.codec.as_str() {
            "size" => vec![(format!("{}_w", self.name), "int32_t", 0), (format!("{}_h", self.name), "int32_t", 0)],
            "device" | "monitor" | "mic" | "gpu" => {
                vec![(self.name.clone(), "int32_t", 0), (format!("{}_id", self.name), "char", ID_BYTES)]
            }
            _ => vec![(self.name.clone(), "int32_t", 0)],
        }
    }
}

/// A key's field name.
#[must_use]
pub fn field_name(key: &str) -> String {
    let n: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    n.trim_end_matches('_').to_owned()
}

/// Every natively read setting of the built-in native mods under `root`: the area mods' in [`AREAS`]' order, then the
/// others' by folder name, each file's in its order.
pub fn fields(root: &std::path::Path) -> Result<Vec<Field>, SchemaError> {
    let folders = system_mods::native_folders(root)?;
    let mut order: Vec<&system_mods::Folder> =
        AREAS.iter().filter_map(|a| folders.iter().find(|f| f.name == *a)).collect();
    order.extend(folders.iter().filter(|f| !AREAS.contains(&f.name.as_str())));
    let mut out: Vec<Field> = Vec::new();
    for f in order {
        let area = f.name.as_str();
        let (rel, _, text) = f.manifest()?;
        let json: J = match serde_json::from_str(&text) {
            Ok(j) => j,
            Err(e) => return fail(&rel, format!("is not JSON: {e}")),
        };
        for s in json.get("settings").and_then(J::as_array).into_iter().flatten() {
            let readers: Vec<String> = s
                .get("abi")
                .and_then(J::as_array)
                .into_iter()
                .flatten()
                .filter_map(J::as_str)
                .map(str::to_owned)
                .collect();
            if readers.is_empty() {
                continue;
            }
            let Some(key) = s.get("id").and_then(J::as_str) else { return fail(&rel, "has a setting with no id") };
            let field = Field {
                key: key.to_owned(),
                name: field_name(key),
                area: area.to_owned(),
                // (a binding's codec is its type's own: its Toggle's toggle_<name> line)
                codec: if s.get("type").and_then(J::as_str) == Some("binding") {
                    "binding".to_owned()
                } else {
                    s.get("codec").and_then(J::as_str).unwrap_or("int").to_owned()
                },
                readers,
                restart: s.get("restart").and_then(J::as_bool).unwrap_or(false),
            };
            if field.name.is_empty() || field.name.as_bytes()[0].is_ascii_digit() {
                return fail(&rel, format!("\"{key}\" makes no field name"));
            }
            if let Some(o) = out.iter().find(|o| o.name == field.name) {
                return fail(&rel, format!("\"{key}\" and {}'s \"{}\" make the same field, {}", o.area, o.key, o.name));
            }
            out.push(field);
        }
    }
    Ok(out)
}

/// The layout's hash: every part's name and type, in order (16 hex digits of SHA-256, as a number).
#[must_use]
pub fn layout_hash(fields: &[Field]) -> u64 {
    let mut text = String::new();
    for f in fields {
        for (name, ty, n) in f.parts() {
            let _ = writeln!(text, "{name} {ty} {n}");
        }
    }
    u64::from_str_radix(&crate::sha256::hex(text.as_bytes())[..16], 16).unwrap_or(0)
}

/// The C header.
#[must_use]
pub fn header(fields: &[Field]) -> String {
    let mut o = format!(
        "/* Generated by {} from the built-in native mods' mod.toml (game/mods/<name>, \"abi\"). Do not edit: change a mod.toml and\n   \
         run {}. game/crates/schema/src/emit/settings_abi.rs says how a field is named and typed. */\n\
         #pragma once\n#include <stdint.h>\n\n",
        paths::GENERATOR,
        paths::RUN
    );
    let _ = writeln!(
        o,
        "#define LS_SETTINGS_LAYOUT 0x{:016x}ull   /* the fields' hash: a snapshot of another is refused */",
        layout_hash(fields)
    );
    let _ = writeln!(o, "#define LS_SETTINGS_ID_BYTES {ID_BYTES}\n");
    o.push_str(
        "/* The game's settings a native side reads, as the game holds them now: the renderer gets one at its start and at\n   \
         each change (MkwVkRenderer.settings_apply), the host reads the latest (game.h game_settings). Each field is the\n   \
         value as longshot_options.ini holds it (a choice's first plus its index). */\n\
         typedef struct LsSettings {\n    \
         uint32_t size;          /* sizeof(LsSettings) */\n    \
         uint32_t reserved;\n    \
         uint64_t layout;        /* LS_SETTINGS_LAYOUT */\n    \
         uint64_t generation;    /* moves on at each change */\n",
    );
    for f in fields {
        let restart = if f.restart { ", at the next start" } else { "" };
        for (name, ty, n) in f.parts() {
            let decl = if n > 0 { format!("{ty} {name}[LS_SETTINGS_ID_BYTES];") } else { format!("{ty} {name};") };
            let _ = writeln!(o, "    {decl:<40} /* {} ({}: {}{restart}) */", f.key, f.area, f.readers.join(", "));
        }
    }
    o.push_str("} LsSettings;\n\n");
    let list = |o: &mut String, what: &str, macro_name: &str, codecs: &[&str]| {
        let _ = writeln!(o, "/* {what}, as X(name, key) */\n#define {macro_name}(X) \\");
        for f in fields.iter().filter(|f| codecs.contains(&f.codec.as_str())) {
            let _ = writeln!(o, "    X({}, \"{}\") \\", f.name, f.key);
        }
        o.push_str("    /* (end) */\n\n");
    };
    list(&mut o, "Every setting held as its whole number", "LS_SETTINGS_INTS", &["int", "aspect"]);
    list(&mut o, "Every size, its fields <name>_w and <name>_h", "LS_SETTINGS_SIZES", &["size"]);
    list(
        &mut o,
        "Every device's choice, its fields <name> and <name>_id",
        "LS_SETTINGS_DEVICES",
        &["device", "monitor", "mic", "gpu"],
    );
    list(
        &mut o,
        "Every control's Toggle (the Controls page's bindings, the host's), 1 on",
        "LS_SETTINGS_BINDINGS",
        &["binding"],
    );
    // (one newline at the end, as the end-of-file check keeps it: the last list's blank line dropped)
    o.truncate(o.trim_end().len());
    o.push('\n');
    o
}

/// The Rust mirror.
#[must_use]
pub fn rust(fields: &[Field]) -> String {
    let mut o = format!(
        "// Generated by {} from the built-in native mods' mod.toml (game/mods/<name>, \"abi\"). Do not edit: change a mod.toml and\n\
         // run {}. The C side is game/settings_abi.h; game/crates/schema/src/emit/settings_abi.rs names and types each field.\n\n\
         //! The settings snapshot, `LsSettings` (`game/settings_abi.h`), in Rust: what the game fills from its settings and\n\
         //! hands to the renderer and the host.\n\n",
        paths::GENERATOR,
        paths::RUN
    );
    let _ = writeln!(o, "/// The fields' hash (`LS_SETTINGS_LAYOUT`): a snapshot of another layout is refused.");
    let _ = writeln!(o, "pub const LAYOUT: u64 = 0x{:016x};", layout_hash(fields));
    let _ = writeln!(o, "/// The bytes of a device's id field, its NUL included.");
    let _ = writeln!(o, "pub const ID_BYTES: usize = {ID_BYTES};\n");
    o.push_str(
        "/// The game's settings a native side reads (`game/settings_abi.h`).\n\
         #[repr(C)]\n#[derive(Debug, Clone, PartialEq, Eq)]\n#[allow(missing_docs, reason = \"each field is its setting's: game/mods/<area>/mod.toml\")]\n\
         pub struct LsSettings {\n    \
         pub size: u32,\n    pub reserved: u32,\n    pub layout: u64,\n    pub generation: u64,\n",
    );
    for f in fields {
        for (name, ty, n) in f.parts() {
            let t = if n > 0 {
                format!("[u8; {n}]")
            } else if ty == "int32_t" {
                "i32".to_owned()
            } else {
                ty.to_owned()
            };
            let _ = writeln!(o, "    pub {name}: {t},");
        }
    }
    o.push_str("}\n\n");
    o.push_str("/// Each setting the snapshot holds: (its key, its codec, its readers, restart).\n");
    let _ = writeln!(o, "pub const SETTINGS: [(&str, &str, &[&str], bool); {}] = [", fields.len());
    for f in fields {
        let readers: Vec<String> = f.readers.iter().map(|r| format!("{r:?}")).collect();
        let _ = writeln!(o, "    ({:?}, {:?}, &[{}], {}),", f.key, f.codec, readers.join(", "), f.restart);
    }
    o.push_str("];\n\n");
    o.push_str(
        "impl LsSettings {\n    \
         /// A snapshot of every field 0 and no id: [`LsSettings::set_int`] and the others fill it.\n    \
         #[must_use]\n    pub fn new(generation: u64) -> Self {\n        Self {\n            \
         size: u32::try_from(std::mem::size_of::<Self>()).unwrap_or(u32::MAX),\n            reserved: 0,\n            \
         layout: LAYOUT,\n            generation,\n",
    );
    for f in fields {
        for (name, _, n) in f.parts() {
            let zero = if n > 0 { format!("[0; {n}]") } else { "0".to_owned() };
            let _ = writeln!(o, "            {name}: {zero},");
        }
    }
    o.push_str("        }\n    }\n\n");
    o.push_str(
        "    /// The whole-number field of `key` set (a size's or a device's own value is [`LsSettings::set_size`]'s and\n    \
         /// [`LsSettings::set_id`]'s); false: no such field.\n    \
         pub fn set_int(&mut self, key: &str, v: i32) -> bool {\n        match key {\n",
    );
    for f in fields {
        if f.codec != "size" {
            let _ = writeln!(o, "            {:?} => self.{} = v,", f.key, f.name);
        }
    }
    o.push_str("            _ => return false,\n        }\n        true\n    }\n\n");
    o.push_str(
        "    /// The whole-number field of `key`, `None` for none.\n    #[must_use]\n    \
         pub fn int(&self, key: &str) -> Option<i32> {\n        Some(match key {\n",
    );
    for f in fields {
        if f.codec != "size" {
            let _ = writeln!(o, "            {:?} => self.{},", f.key, f.name);
        }
    }
    o.push_str("            _ => return None,\n        })\n    }\n\n");
    o.push_str(
        "    /// A size's two fields set (`output_res`); false: no size of that key.\n    \
         pub fn set_size(&mut self, key: &str, w: i32, h: i32) -> bool {\n        match key {\n",
    );
    for f in fields.iter().filter(|f| f.codec == "size") {
        let _ = writeln!(o, "            {:?} => (self.{n}_w, self.{n}_h) = (w, h),", f.key, n = f.name);
    }
    o.push_str("            _ => return false,\n        }\n        true\n    }\n\n");
    o.push_str(
        "    /// A device's id set; one of [`ID_BYTES`] bytes or more is left empty (the default device), never cut into\n    \
         /// another id. False: no id of that key.\n    \
         pub fn set_id(&mut self, key: &str, id: &str) -> bool {\n        let field = match key {\n",
    );
    for f in fields.iter().filter(|f| matches!(f.codec.as_str(), "device" | "monitor" | "mic" | "gpu")) {
        let _ = writeln!(o, "            {:?} => &mut self.{}_id,", f.key, f.name);
    }
    o.push_str(
        "            _ => return false,\n        };\n        *field = [0; ID_BYTES];\n        \
         if id.len() < ID_BYTES {\n            field[..id.len()].copy_from_slice(id.as_bytes());\n        }\n        \
         true\n    }\n}\n",
    );
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &str, codec: &str) -> Field {
        Field {
            key: key.into(),
            name: field_name(key),
            area: "graphics".into(),
            codec: codec.into(),
            readers: vec!["renderer".into()],
            restart: false,
        }
    }

    #[test]
    fn a_key_makes_its_field_name() {
        assert_eq!(field_name("amd_anti-lag_2"), "amd_anti_lag_2");
        assert_eq!(field_name("autosave:"), "autosave");
        assert_eq!(field_name("write-backs_line"), "write_backs_line");
    }

    #[test]
    fn a_codec_makes_its_parts_and_the_layout_follows_them() {
        let size = field("output_res", "size");
        assert_eq!(size.parts().iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["output_res_w", "output_res_h"]);
        let gpu = field("gpu_device", "gpu");
        assert_eq!(gpu.parts()[1], ("gpu_device_id".to_owned(), "char", ID_BYTES));
        let a = layout_hash(&[size.clone(), gpu.clone()]);
        assert_ne!(a, layout_hash(&[gpu.clone(), size.clone()]), "the order is the layout");
        assert_ne!(a, layout_hash(std::slice::from_ref(&size)));
        let h = header(&[size, gpu, field("vsync", "int")]);
        assert!(h.contains("int32_t output_res_w;"));
        assert!(h.contains("char gpu_device_id[LS_SETTINGS_ID_BYTES];"));
        assert!(h.contains("X(vsync, \"vsync\")") && h.contains("X(output_res, \"output_res\")"));
        assert!(h.contains("#define LS_SETTINGS_DEVICES(X) \\\n    X(gpu_device, \"gpu_device\")"));
    }
}
