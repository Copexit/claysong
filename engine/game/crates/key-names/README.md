# key-names

The keys' names, one table for every reader: a Keybind's name of each Windows virtual key (what a keybind setting and a binding keep: `"F6"`, `"PageUp"`, `"MouseRight"`), the key a name stands for, and the name the Controls grid shows (a text the menu translates: `"Page Up"`, `"Right click"`). Beside the named keys: `A` to `Z`, `0` to `9`, `F1` to `F24` and `Num0` to `Num9`. It reads no file and depends on nothing.

## Main parts

- [`src/lib.rs`](src/lib.rs): `NAMED` (each named key's code, name and shown name: `Named`), `MOUSE` (the mouse buttons' bits and codes), `name`, `vk`, `is_name`, `shown`.

## Used by / uses

Used by `ui` (the Keybind widget), `api` (a manifest keybind's key check) and `host-sys` (the host's key reads and bindings). The renderer is sent codes, never names. Uses no other crate of ours.

## Tests

```
cargo test -p key-names
```
