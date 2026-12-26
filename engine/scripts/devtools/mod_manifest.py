"""A mod folder's manifest, as the game reads it: mod.toml (the Rust crate mod-manifest, game/crates/mod-manifest).

The scripts and the checks read every manifest through here."""

import os
import tomllib

NAME = "mod.toml"


def path(folder):
    """The manifest file of `folder`, None when it has none."""
    p = os.path.join(folder, NAME)
    return p if os.path.isfile(p) else None


def has(folder):
    """Whether `folder` holds a manifest file."""
    return path(folder) is not None


def loads(text):
    """The value of a manifest's text."""
    if text.startswith("﻿"):
        text = text[1:]
    return tomllib.loads(text)


def read(folder):
    """The value of `folder`'s manifest; FileNotFoundError when it has none."""
    p = path(folder)
    if p is None:
        raise FileNotFoundError("%s: no mod.toml" % folder)
    with open(p, encoding="utf-8") as f:
        return loads(f.read())


def folders(root):
    """The folders directly in `root` holding a manifest, sorted by name."""
    if not os.path.isdir(root):
        return []
    return [os.path.join(root, n) for n in sorted(os.listdir(root)) if has(os.path.join(root, n))]
