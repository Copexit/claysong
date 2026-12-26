//! BYML, the game's parameter and table format (`.bgyml`, `.byml`), read into a tree and written back: what the typed
//! patches, the content stage and the readers of the game's tables work on. Ported from `host/byml.c`.
//!
//! The bytes may come from a mod (a whole file it serves, or a pack it ships), so nothing in them is trusted: every
//! offset is checked, and the limits below bound what a small file can make.
//!
//! **The format.** A document: `"BY"` (big-endian) or `"YB"` (little-endian), u16 version (2 to 7), u32 offset of the key
//! table, u32 offset of the string table, u32 offset of the root (0: no root). A node is a byte of type and a 32-bit
//! value: inline for a bool, an int, a float, a uint, a string (its index in the string table) and null; an offset for
//! a container, a binary and the 64-bit numbers. The key and string tables (type 0xC2): u24 count, count + 1 offsets
//! from the table's start, the strings, sorted. An array (0xC0): u24 count, count type bytes, padding to 4, count
//! values. A dictionary (0xC1): u24 count, count entries of u24 key index, u8 type, u32 value, sorted by key. A hash map
//! (0x20 / 0x21): u24 count, count entries of a 32-bit (64-bit) hash and a u32 value, then count type bytes.
//!
//! **Sharing.** A container the document refers to several times (the game's tools share equal containers) is read as
//! a copy each time: the tree has no sharing, and so the writer shares nothing (the file can grow; the size table
//! follows its size).
//!
//! **Limits.** [`DEPTH`] containers inside each other and [`NODES`] nodes in all, so a small file whose containers refer
//! to each other many times over cannot make a large tree; [`BYTES`] bytes of strings, keys and binaries copied in all,
//! so one long string referred to many times cannot either. A dictionary or hash map out of its keys' order is read
//! sorted (the tree keeps them so); one with a key twice is refused. Not read: binary nodes with an alignment (0xA2)
//! and any type not named here.
//!
//! Strings and keys are bytes, as the file has them (the game's are UTF-8, a mod's need not be); [`Node::text`] reads
//! one as text.

/// The type byte of each kind of node, as the file writes it.
pub mod kind {
    /// A string (an index into the string table).
    pub const STRING: u8 = 0xA0;
    /// A binary: u32 length and the bytes.
    pub const BINARY: u8 = 0xA1;
    /// An array.
    pub const ARRAY: u8 = 0xC0;
    /// A dictionary.
    pub const DICT: u8 = 0xC1;
    /// A hash map of 32-bit hashes.
    pub const HASH32: u8 = 0x20;
    /// A hash map of 64-bit hashes.
    pub const HASH64: u8 = 0x21;
    /// A bool.
    pub const BOOL: u8 = 0xD0;
    /// A signed 32-bit int.
    pub const INT: u8 = 0xD1;
    /// A 32-bit float.
    pub const FLOAT: u8 = 0xD2;
    /// An unsigned 32-bit int.
    pub const UINT: u8 = 0xD3;
    /// A signed 64-bit int.
    pub const INT64: u8 = 0xD4;
    /// An unsigned 64-bit int.
    pub const UINT64: u8 = 0xD5;
    /// A 64-bit float.
    pub const DOUBLE: u8 = 0xD6;
    /// Null.
    pub const NULL: u8 = 0xFF;
}

/// Containers inside each other, at most (the root is at depth 0, and depth `DEPTH` is still read).
pub const DEPTH: usize = 64;
/// Nodes read, at most. (A container's children are counted once for the container and once each as they are read,
/// as the C counted them: about half this many nodes in a document, in practice.)
pub const NODES: u64 = 1 << 20;
/// Bytes of a written document, at most.
pub const MAX: usize = 64 << 20;
/// Bytes of strings, keys and binaries copied out of one document while reading, at most (each with one byte more for
/// its end, as the C counted them).
pub const BYTES: u64 = 64 << 20;

/// Why a document could not be read or written. Each message is the C's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BymlError {
    /// No `"BY"` or `"YB"`, or shorter than a header.
    #[error("not a BYML document")]
    NotByml,
    /// A version outside 2 to 7.
    #[error("a BYML version this does not read")]
    Version,
    /// A key or string table without its type.
    #[error("a key or string table is not one")]
    BadTable,
    /// A key or string table past the file's end.
    #[error("a key or string table lies outside the file")]
    TableOutside,
    /// A string's offset outside its table or the file.
    #[error("a string lies outside its table")]
    StringOutside,
    /// A string with no NUL before the file's end.
    #[error("a string has no end")]
    StringNoEnd,
    /// More than [`BYTES`] of strings, keys and binaries.
    #[error("too many bytes of strings, keys and binaries")]
    TooManyBytes,
    /// A dictionary or hash map with a key twice.
    #[error("a dictionary or hash map with a key twice")]
    KeyTwice,
    /// Containers nested deeper than [`DEPTH`].
    #[error("containers too deep inside each other")]
    TooDeep,
    /// A container's offset points at another type.
    #[error("a container is not where its offset says")]
    ContainerMisplaced,
    /// A container past the file's end.
    #[error("a container lies outside the file")]
    ContainerOutside,
    /// More than [`NODES`] nodes.
    #[error("too many nodes")]
    TooManyNodes,
    /// A dictionary's key index past the key table.
    #[error("a dictionary's key is not in the key table")]
    KeyNotInTable,
    /// A string's index past the string table.
    #[error("a string is not in the string table")]
    StringNotInTable,
    /// A binary past the file's end.
    #[error("a binary lies outside the file")]
    BinaryOutside,
    /// A 64-bit value past the file's end.
    #[error("a 64-bit value lies outside the file")]
    ValueOutside,
    /// A type byte this does not read.
    #[error("a node of a type this does not read")]
    UnknownType,
    /// The root is not an array, dictionary or hash map.
    #[error("the root is not a container")]
    RootNotContainer,
    /// Writing: the document would be over [`MAX`] bytes, a container over 2^24 - 1 children, a table over 2^24 - 1
    /// strings, or a binary over 4 GiB.
    #[error("the document would be too large")]
    TooLarge,
    /// Writing: a string or key holds a NUL, which the format cannot hold (the C wrote it cut at the NUL).
    #[error("a string or key holds a NUL")]
    Nul,
}

impl BymlError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            BymlError::NotByml => "byml.not_byml",
            BymlError::Version => "byml.version",
            BymlError::BadTable => "byml.bad_table",
            BymlError::TableOutside => "byml.table_outside",
            BymlError::StringOutside => "byml.string_outside",
            BymlError::StringNoEnd => "byml.string_no_end",
            BymlError::TooManyBytes => "byml.too_many_bytes",
            BymlError::KeyTwice => "byml.key_twice",
            BymlError::TooDeep => "byml.too_deep",
            BymlError::ContainerMisplaced => "byml.container_misplaced",
            BymlError::ContainerOutside => "byml.container_outside",
            BymlError::TooManyNodes => "byml.too_many_nodes",
            BymlError::KeyNotInTable => "byml.key_not_in_table",
            BymlError::StringNotInTable => "byml.string_not_in_table",
            BymlError::BinaryOutside => "byml.binary_outside",
            BymlError::ValueOutside => "byml.value_outside",
            BymlError::UnknownType => "byml.unknown_type",
            BymlError::RootNotContainer => "byml.root_not_container",
            BymlError::TooLarge => "byml.too_large",
            BymlError::Nul => "byml.nul",
        }
    }
}

/// One node of a document.
///
/// Equality is the C's `byml_equal`: the same kind, the same value bit for bit (so a NaN float equals itself and 0.0
/// does not equal -0.0), the same children with the same keys.
#[derive(Debug, Clone)]
pub enum Node {
    /// A string's bytes (without the table's NUL).
    String(Vec<u8>),
    /// A binary's bytes.
    Binary(Vec<u8>),
    /// An array.
    Array(Vec<Node>),
    /// A dictionary.
    Dict(Dict),
    /// A hash map of 32-bit hashes (each kept as a u64 whose high half is 0).
    Hash32(HashMap),
    /// A hash map of 64-bit hashes.
    Hash64(HashMap),
    /// A bool.
    Bool(bool),
    /// A signed 32-bit int.
    Int(i32),
    /// A 32-bit float.
    Float(f32),
    /// An unsigned 32-bit int.
    UInt(u32),
    /// A signed 64-bit int.
    Int64(i64),
    /// An unsigned 64-bit int.
    UInt64(u64),
    /// A 64-bit float.
    Double(f64),
    /// Null.
    Null,
}

/// A dictionary: its entries sorted by key in byte order, each key once (the game looks keys up by halves).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dict {
    entries: Vec<(Vec<u8>, Node)>,
}

/// A hash map: its entries sorted by hash, each hash once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HashMap {
    entries: Vec<(u64, Node)>,
}

/// A whole document.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// Whether it is big-endian (`"BY"`); the game's are little-endian.
    pub big_endian: bool,
    /// Its version (2 to 7; 0 is written as 7).
    pub version: u16,
    /// Its root, `None` for a document with none.
    pub root: Option<Node>,
}

impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        match (self, other) {
            (Node::String(a), Node::String(b)) | (Node::Binary(a), Node::Binary(b)) => a == b,
            (Node::Array(a), Node::Array(b)) => a == b,
            (Node::Dict(a), Node::Dict(b)) => a == b,
            (Node::Hash32(a), Node::Hash32(b)) | (Node::Hash64(a), Node::Hash64(b)) => a == b,
            (Node::Bool(a), Node::Bool(b)) => a == b,
            (Node::Int(a), Node::Int(b)) => a == b,
            (Node::Float(a), Node::Float(b)) => a.to_bits() == b.to_bits(),
            (Node::UInt(a), Node::UInt(b)) => a == b,
            (Node::Int64(a), Node::Int64(b)) => a == b,
            (Node::UInt64(a), Node::UInt64(b)) => a == b,
            (Node::Double(a), Node::Double(b)) => a.to_bits() == b.to_bits(),
            (Node::Null, Node::Null) => true,
            _ => false,
        }
    }
}

impl Node {
    /// The node's type byte ([`kind`]).
    #[must_use]
    pub fn kind(&self) -> u8 {
        match self {
            Node::String(_) => kind::STRING,
            Node::Binary(_) => kind::BINARY,
            Node::Array(_) => kind::ARRAY,
            Node::Dict(_) => kind::DICT,
            Node::Hash32(_) => kind::HASH32,
            Node::Hash64(_) => kind::HASH64,
            Node::Bool(_) => kind::BOOL,
            Node::Int(_) => kind::INT,
            Node::Float(_) => kind::FLOAT,
            Node::UInt(_) => kind::UINT,
            Node::Int64(_) => kind::INT64,
            Node::UInt64(_) => kind::UINT64,
            Node::Double(_) => kind::DOUBLE,
            Node::Null => kind::NULL,
        }
    }

    /// An empty node of a type byte: a container empty, a scalar 0, a string empty; `None` for a byte that is no type.
    #[must_use]
    pub fn empty(ty: u8) -> Option<Node> {
        Some(match ty {
            kind::STRING => Node::String(Vec::new()),
            kind::BINARY => Node::Binary(Vec::new()),
            kind::ARRAY => Node::Array(Vec::new()),
            kind::DICT => Node::Dict(Dict::default()),
            kind::HASH32 => Node::Hash32(HashMap::default()),
            kind::HASH64 => Node::Hash64(HashMap::default()),
            kind::BOOL => Node::Bool(false),
            kind::INT => Node::Int(0),
            kind::FLOAT => Node::Float(0.0),
            kind::UINT => Node::UInt(0),
            kind::INT64 => Node::Int64(0),
            kind::UINT64 => Node::UInt64(0),
            kind::DOUBLE => Node::Double(0.0),
            kind::NULL => Node::Null,
            _ => return None,
        })
    }

    /// A string node of a text.
    #[must_use]
    pub fn string(s: &str) -> Node {
        Node::String(s.as_bytes().to_vec())
    }

    /// Whether it is an array, a dictionary or a hash map.
    #[must_use]
    pub fn is_container(&self) -> bool {
        matches!(self, Node::Array(_) | Node::Dict(_) | Node::Hash32(_) | Node::Hash64(_))
    }

    /// How many children it has (0 for a scalar).
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Node::Array(v) => v.len(),
            Node::Dict(d) => d.len(),
            Node::Hash32(h) | Node::Hash64(h) => h.len(),
            _ => 0,
        }
    }

    /// Whether it has no children.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A dictionary.
    #[must_use]
    pub fn as_dict(&self) -> Option<&Dict> {
        if let Node::Dict(d) = self { Some(d) } else { None }
    }
    /// A dictionary, to change.
    pub fn as_dict_mut(&mut self) -> Option<&mut Dict> {
        if let Node::Dict(d) = self { Some(d) } else { None }
    }
    /// An array's children.
    #[must_use]
    pub fn as_array(&self) -> Option<&Vec<Node>> {
        if let Node::Array(v) = self { Some(v) } else { None }
    }
    /// An array's children, to change.
    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Node>> {
        if let Node::Array(v) = self { Some(v) } else { None }
    }
    /// A hash map (32 or 64-bit).
    #[must_use]
    pub fn as_hash_map(&self) -> Option<&HashMap> {
        if let Node::Hash32(h) | Node::Hash64(h) = self { Some(h) } else { None }
    }
    /// A hash map, to change.
    pub fn as_hash_map_mut(&mut self) -> Option<&mut HashMap> {
        if let Node::Hash32(h) | Node::Hash64(h) = self { Some(h) } else { None }
    }
    /// A string's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        if let Node::String(s) = self { Some(s) } else { None }
    }
    /// A string as text, `None` for another node or a string that is not UTF-8.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(self.as_bytes()?).ok()
    }

    /// A dictionary's child of `key`.
    #[must_use]
    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<&Node> {
        self.as_dict()?.get(key)
    }
    /// A dictionary's child of `key`, to change.
    pub fn get_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut Node> {
        self.as_dict_mut()?.get_mut(key)
    }

    /// The child at `i` of a container (an array's index, a dictionary's or hash map's place in its order).
    #[must_use]
    pub fn child(&self, i: usize) -> Option<&Node> {
        match self {
            Node::Array(v) => v.get(i),
            Node::Dict(d) => d.entries.get(i).map(|(_, n)| n),
            Node::Hash32(h) | Node::Hash64(h) => h.entries.get(i).map(|(_, n)| n),
            _ => None,
        }
    }
    /// The child at `i`, to change.
    pub fn child_mut(&mut self, i: usize) -> Option<&mut Node> {
        match self {
            Node::Array(v) => v.get_mut(i),
            Node::Dict(d) => d.entries.get_mut(i).map(|(_, n)| n),
            Node::Hash32(h) | Node::Hash64(h) => h.entries.get_mut(i).map(|(_, n)| n),
            _ => None,
        }
    }
    /// The child at `i` taken out of a container, `None` past its end or for a scalar.
    pub fn remove_at(&mut self, i: usize) -> Option<Node> {
        match self {
            Node::Array(v) => (i < v.len()).then(|| v.remove(i)),
            Node::Dict(d) => d.remove_at(i),
            Node::Hash32(h) | Node::Hash64(h) => h.remove_at(i),
            _ => None,
        }
    }

    /// The number of a bool, int, uint, float or the 64-bit ones, as an f64 (a 64-bit int rounded to the nearest).
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        Some(match *self {
            Node::Bool(b) => f64::from(u8::from(b)),
            Node::Int(v) => f64::from(v),
            Node::UInt(v) => f64::from(v),
            Node::Float(v) => f64::from(v),
            Node::Int64(v) => v as f64,
            Node::UInt64(v) => v as f64,
            Node::Double(v) => v,
            _ => return None,
        })
    }
}

impl Dict {
    /// An empty dictionary.
    #[must_use]
    pub fn new() -> Dict {
        Dict::default()
    }
    /// How many entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether it has none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// The place of `key` in the order, `None` when it has none.
    #[must_use]
    pub fn position(&self, key: impl AsRef<[u8]>) -> Option<usize> {
        let key = key.as_ref();
        self.entries.binary_search_by(|(k, _)| k.as_slice().cmp(key)).ok()
    }
    /// The value of `key`.
    #[must_use]
    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<&Node> {
        self.position(key).map(|i| &self.entries[i].1)
    }
    /// The value of `key`, to change.
    pub fn get_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut Node> {
        self.position(key).map(|i| &mut self.entries[i].1)
    }
    /// The entry at place `i`.
    #[must_use]
    pub fn entry(&self, i: usize) -> Option<(&[u8], &Node)> {
        self.entries.get(i).map(|(k, n)| (k.as_slice(), n))
    }
    /// `node` put in under `key`, at its sorted place: `false` (and `node` dropped) when the key is there already.
    pub fn insert(&mut self, key: impl Into<Vec<u8>>, node: Node) -> bool {
        let key = key.into();
        match self.entries.binary_search_by(|(k, _)| k.cmp(&key)) {
            Ok(_) => false,
            Err(at) => {
                self.entries.insert(at, (key, node));
                true
            }
        }
    }
    /// `key` given `node`: its value replaced when it has one, else put in.
    pub fn set(&mut self, key: impl Into<Vec<u8>>, node: Node) {
        let key = key.into();
        match self.entries.binary_search_by(|(k, _)| k.cmp(&key)) {
            Ok(at) => self.entries[at].1 = node,
            Err(at) => self.entries.insert(at, (key, node)),
        }
    }
    /// The value of `key` taken out.
    pub fn remove(&mut self, key: impl AsRef<[u8]>) -> Option<Node> {
        let at = self.position(key)?;
        Some(self.entries.remove(at).1)
    }
    /// The entry at place `i` taken out.
    pub fn remove_at(&mut self, i: usize) -> Option<Node> {
        (i < self.entries.len()).then(|| self.entries.remove(i).1)
    }
    /// The entries in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &Node)> {
        self.entries.iter().map(|(k, n)| (k.as_slice(), n))
    }
    /// The entries in key order, their values to change.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&[u8], &mut Node)> {
        self.entries.iter_mut().map(|(k, n)| (k.as_slice(), n))
    }
    /// The keys in order.
    pub fn keys(&self) -> impl Iterator<Item = &[u8]> {
        self.entries.iter().map(|(k, _)| k.as_slice())
    }
    /// Entries in any order made a dictionary: sorted by key; `None` when a key is there twice.
    #[must_use]
    pub fn from_entries(mut entries: Vec<(Vec<u8>, Node)>) -> Option<Dict> {
        sort_unique(&mut entries)?;
        Some(Dict { entries })
    }
}

impl HashMap {
    /// An empty hash map.
    #[must_use]
    pub fn new() -> HashMap {
        HashMap::default()
    }
    /// How many entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether it has none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// The place of `hash` in the order, `None` when it has none.
    #[must_use]
    pub fn position(&self, hash: u64) -> Option<usize> {
        self.entries.binary_search_by(|(h, _)| h.cmp(&hash)).ok()
    }
    /// The value of `hash`.
    #[must_use]
    pub fn get(&self, hash: u64) -> Option<&Node> {
        self.position(hash).map(|i| &self.entries[i].1)
    }
    /// The value of `hash`, to change.
    pub fn get_mut(&mut self, hash: u64) -> Option<&mut Node> {
        self.position(hash).map(|i| &mut self.entries[i].1)
    }
    /// The entry at place `i`.
    #[must_use]
    pub fn entry(&self, i: usize) -> Option<(u64, &Node)> {
        self.entries.get(i).map(|(h, n)| (*h, n))
    }
    /// `node` put in under `hash`, at its sorted place: `false` (and `node` dropped) when the hash is there already.
    pub fn insert(&mut self, hash: u64, node: Node) -> bool {
        match self.entries.binary_search_by(|(h, _)| h.cmp(&hash)) {
            Ok(_) => false,
            Err(at) => {
                self.entries.insert(at, (hash, node));
                true
            }
        }
    }
    /// The value of `hash` taken out.
    pub fn remove(&mut self, hash: u64) -> Option<Node> {
        let at = self.position(hash)?;
        Some(self.entries.remove(at).1)
    }
    /// The entry at place `i` taken out.
    pub fn remove_at(&mut self, i: usize) -> Option<Node> {
        (i < self.entries.len()).then(|| self.entries.remove(i).1)
    }
    /// The entries in hash order.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &Node)> {
        self.entries.iter().map(|(h, n)| (*h, n))
    }
    /// The entries in hash order, their values to change.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u64, &mut Node)> {
        self.entries.iter_mut().map(|(h, n)| (*h, n))
    }
    /// Entries in any order made a hash map: sorted by hash; `None` when a hash is there twice.
    #[must_use]
    pub fn from_entries(mut entries: Vec<(u64, Node)>) -> Option<HashMap> {
        sort_unique(&mut entries)?;
        Some(HashMap { entries })
    }
}

/// Entries sorted by key, the order a file gave them kept when it is sorted already; `None` with a key twice.
fn sort_unique<K: Ord>(entries: &mut [(K, Node)]) -> Option<()> {
    if !entries.windows(2).all(|w| w[0].0 < w[1].0) {
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        if entries.windows(2).any(|w| w[0].0 == w[1].0) {
            return None;
        }
    }
    Some(())
}

// ---- reading

struct Reader<'a> {
    p: &'a [u8],
    be: bool,
    nodes: u64,
    bytes: u64,
    keys: Vec<&'a [u8]>,
    strs: Vec<&'a [u8]>,
}

impl<'a> Reader<'a> {
    fn fits(&self, at: u64, len: u64) -> bool {
        at <= self.p.len() as u64 && len <= self.p.len() as u64 - at
    }
    // (the callers check fits() first)
    fn u32(&self, at: usize) -> u32 {
        let b: [u8; 4] = self.p[at..at + 4].try_into().unwrap_or_default();
        if self.be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    }
    fn u64(&self, at: usize) -> u64 {
        let (a, b) = (u64::from(self.u32(at)), u64::from(self.u32(at + 4)));
        if self.be { a << 32 | b } else { b << 32 | a }
    }
    fn u24(&self, at: usize) -> u32 {
        let q = &self.p[at..at + 3];
        if self.be {
            u32::from(q[0]) << 16 | u32::from(q[1]) << 8 | u32::from(q[2])
        } else {
            u32::from(q[2]) << 16 | u32::from(q[1]) << 8 | u32::from(q[0])
        }
    }

    /// A key or string table at `off` (0: none).
    fn table(&self, off: u32) -> Result<Vec<&'a [u8]>, BymlError> {
        if off == 0 {
            return Ok(Vec::new());
        }
        let off64 = u64::from(off);
        if !self.fits(off64, 4) || self.p[off as usize] != 0xC2 {
            return Err(BymlError::BadTable);
        }
        let off = off as usize;
        let count = self.u24(off + 1);
        if !self.fits(off64 + 4, (u64::from(count) + 1) * 4) {
            return Err(BymlError::TableOutside);
        }
        let first = off64 + 4 + (u64::from(count) + 1) * 4;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let s = off64 + u64::from(self.u32(off + 4 + i * 4));
            if s < first || s >= self.p.len() as u64 {
                return Err(BymlError::StringOutside);
            }
            out.push(crate::bin::cstr_at(self.p, s as usize).ok_or(BymlError::StringNoEnd)?);
        }
        Ok(out)
    }

    /// `len` more bytes copied out of the document (a string referred to many times is a copy each time).
    fn spend(&mut self, len: usize) -> Result<(), BymlError> {
        self.bytes += len as u64 + 1;
        if self.bytes > BYTES { Err(BymlError::TooManyBytes) } else { Ok(()) }
    }

    fn container(&mut self, ty: u8, off: u32, depth: usize) -> Result<Node, BymlError> {
        if depth > DEPTH {
            return Err(BymlError::TooDeep);
        }
        let off64 = u64::from(off);
        if !self.fits(off64, 4) || self.p[off as usize] != ty {
            return Err(BymlError::ContainerMisplaced);
        }
        let off = off as usize;
        let c = self.u24(off + 1);
        let c64 = u64::from(c);
        let need = match ty {
            kind::ARRAY => 4 + ((c64 + 3) & !3) + c64 * 4,
            kind::DICT => 4 + c64 * 8,
            kind::HASH32 => 4 + c64 * 9,
            _ => 4 + c64 * 13,
        };
        if !self.fits(off64, need) {
            return Err(BymlError::ContainerOutside);
        }
        self.nodes += c64;
        if self.nodes > NODES {
            return Err(BymlError::TooManyNodes);
        }
        let c = c as usize;
        match ty {
            kind::ARRAY => {
                let values = off + 4 + ((c + 3) & !3);
                let mut items = Vec::with_capacity(c);
                for i in 0..c {
                    let (t, word) = (self.p[off + 4 + i], self.u32(values + i * 4));
                    items.push(self.value(t, word, depth + 1)?);
                }
                Ok(Node::Array(items))
            }
            kind::DICT => {
                let mut entries = Vec::with_capacity(c);
                for i in 0..c {
                    let e = off + 4 + i * 8;
                    let (key, t, word) = (self.u24(e) as usize, self.p[e + 3], self.u32(e + 4));
                    if key >= self.keys.len() {
                        return Err(BymlError::KeyNotInTable);
                    }
                    let child = self.value(t, word, depth + 1)?;
                    let k = self.keys[key];
                    self.spend(k.len())?;
                    entries.push((k.to_vec(), child));
                }
                Dict::from_entries(entries).map(Node::Dict).ok_or(BymlError::KeyTwice)
            }
            _ => {
                let wide = ty == kind::HASH64;
                let size = if wide { 12 } else { 8 };
                let mut entries = Vec::with_capacity(c);
                for i in 0..c {
                    let e = off + 4 + i * size;
                    let hash = if wide { self.u64(e) } else { u64::from(self.u32(e)) };
                    let (word, t) = (self.u32(e + size - 4), self.p[off + 4 + c * size + i]);
                    entries.push((hash, self.value(t, word, depth + 1)?));
                }
                let map = HashMap::from_entries(entries).ok_or(BymlError::KeyTwice)?;
                Ok(if wide { Node::Hash64(map) } else { Node::Hash32(map) })
            }
        }
    }

    fn value(&mut self, ty: u8, word: u32, depth: usize) -> Result<Node, BymlError> {
        self.nodes += 1;
        if self.nodes > NODES {
            return Err(BymlError::TooManyNodes);
        }
        let w = u64::from(word);
        Ok(match ty {
            kind::ARRAY | kind::DICT | kind::HASH32 | kind::HASH64 => return self.container(ty, word, depth),
            kind::STRING => {
                let s = *self.strs.get(word as usize).ok_or(BymlError::StringNotInTable)?;
                self.spend(s.len())?;
                Node::String(s.to_vec())
            }
            kind::BINARY => {
                if !self.fits(w, 4) || !self.fits(w + 4, u64::from(self.u32(word as usize))) {
                    return Err(BymlError::BinaryOutside);
                }
                let len = self.u32(word as usize) as usize;
                self.spend(len)?;
                let at = word as usize + 4;
                Node::Binary(self.p[at..at + len].to_vec())
            }
            kind::BOOL => Node::Bool(word != 0),
            kind::INT => Node::Int(word as i32),
            kind::FLOAT => Node::Float(f32::from_bits(word)),
            kind::UINT => Node::UInt(word),
            kind::INT64 | kind::UINT64 | kind::DOUBLE => {
                if !self.fits(w, 8) {
                    return Err(BymlError::ValueOutside);
                }
                let bits = self.u64(word as usize);
                match ty {
                    kind::INT64 => Node::Int64(bits as i64),
                    kind::UINT64 => Node::UInt64(bits),
                    _ => Node::Double(f64::from_bits(bits)),
                }
            }
            kind::NULL => Node::Null,
            _ => return Err(BymlError::UnknownType),
        })
    }
}

impl Document {
    /// A document read from its bytes.
    pub fn read(data: &[u8]) -> Result<Document, BymlError> {
        if data.len() < 16 || !(data.starts_with(b"BY") || data.starts_with(b"YB")) {
            return Err(BymlError::NotByml);
        }
        let be = data[0] == b'B';
        let version = if be { u16::from_be_bytes([data[2], data[3]]) } else { u16::from_le_bytes([data[2], data[3]]) };
        if !(2..=7).contains(&version) {
            return Err(BymlError::Version);
        }
        let mut r = Reader { p: data, be, nodes: 0, bytes: 0, keys: Vec::new(), strs: Vec::new() };
        let (keys, strs, root) = (r.u32(4), r.u32(8), r.u32(12));
        r.keys = r.table(keys)?;
        r.strs = r.table(strs)?;
        let root = if root == 0 {
            None
        } else {
            let at = root as usize;
            let ty = data.get(at).copied().filter(|_| r.fits(u64::from(root), 4));
            match ty {
                Some(k @ (kind::ARRAY | kind::DICT | kind::HASH32 | kind::HASH64)) => Some(r.container(k, root, 0)?),
                _ => return Err(BymlError::RootNotContainer),
            }
        };
        Ok(Document { big_endian: be, version, root })
    }

    /// The document as bytes, in its byte order and version.
    pub fn write(&self) -> Result<Vec<u8>, BymlError> {
        let mut w = Writer { b: Vec::new(), be: self.big_endian, keys: Vec::new(), strs: Vec::new() };
        if let Some(root) = &self.root {
            if !root.is_container() {
                return Err(BymlError::RootNotContainer);
            }
            collect(root, &mut w.keys, &mut w.strs)?;
        }
        w.keys.sort_unstable();
        w.keys.dedup();
        w.strs.sort_unstable();
        w.strs.dedup();
        let head = w.reserve(16, 4)?;
        let v = if self.version == 0 { 7 } else { self.version };
        let magic: &[u8; 2] = if w.be { b"BY" } else { b"YB" };
        w.b[head..head + 2].copy_from_slice(magic);
        let vb = if w.be { v.to_be_bytes() } else { v.to_le_bytes() };
        w.b[head + 2..head + 4].copy_from_slice(&vb);
        let (keys, strs) = (std::mem::take(&mut w.keys), std::mem::take(&mut w.strs));
        let key_table = w.table(&keys)?;
        let str_table = w.table(&strs)?;
        w.keys = keys;
        w.strs = strs;
        let root = match &self.root {
            Some(root) => w.container(root, 0)?,
            None => 0,
        };
        w.put32(4, key_table as u32);
        w.put32(8, str_table as u32);
        w.put32(12, root as u32);
        Ok(w.b)
    }
}

// ---- writing

struct Writer<'t> {
    b: Vec<u8>,
    be: bool,
    keys: Vec<&'t [u8]>,
    strs: Vec<&'t [u8]>,
}

/// Every key and string of the tree, for the tables (a NUL in one is refused: the tables end each at its NUL).
fn collect<'t>(node: &'t Node, keys: &mut Vec<&'t [u8]>, strs: &mut Vec<&'t [u8]>) -> Result<(), BymlError> {
    match node {
        Node::String(s) => {
            if s.contains(&0) {
                return Err(BymlError::Nul);
            }
            strs.push(s);
        }
        Node::Array(v) => {
            for c in v {
                collect(c, keys, strs)?;
            }
        }
        Node::Dict(d) => {
            for (k, c) in d.iter() {
                if k.contains(&0) {
                    return Err(BymlError::Nul);
                }
                keys.push(k);
                collect(c, keys, strs)?;
            }
        }
        Node::Hash32(h) | Node::Hash64(h) => {
            for (_, c) in h.iter() {
                collect(c, keys, strs)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn index_of(v: &[&[u8]], s: &[u8]) -> u32 {
    v.binary_search(&s).map_or(0, |i| i as u32)
}

impl Writer<'_> {
    /// `len` zeroed bytes at the next multiple of `align`: their offset.
    fn reserve(&mut self, len: usize, align: usize) -> Result<usize, BymlError> {
        let at = crate::bin::align_up(self.b.len(), align);
        if at + len > MAX {
            return Err(BymlError::TooLarge);
        }
        self.b.resize(at + len, 0);
        Ok(at)
    }
    fn put32(&mut self, at: usize, v: u32) {
        let x = if self.be { v.to_be_bytes() } else { v.to_le_bytes() };
        self.b[at..at + 4].copy_from_slice(&x);
    }
    fn put64(&mut self, at: usize, v: u64) {
        let (hi, lo) = ((v >> 32) as u32, v as u32);
        self.put32(at + if self.be { 4 } else { 0 }, lo);
        self.put32(at + if self.be { 0 } else { 4 }, hi);
    }
    /// The 3 bytes at `at`: a count after its type, a key's index.
    fn put24(&mut self, at: usize, v: u32) {
        for i in 0..3 {
            self.b[at + if self.be { 2 - i } else { i }] = (v >> (8 * i)) as u8;
        }
    }

    /// A key or string table: its offset, 0 for none.
    fn table(&mut self, v: &[&[u8]]) -> Result<usize, BymlError> {
        if v.is_empty() {
            return Ok(0);
        }
        if v.len() > 0xFF_FFFF {
            return Err(BymlError::TooLarge);
        }
        let at = self.reserve(4 + (v.len() + 1) * 4, 4)?;
        self.b[at] = 0xC2;
        self.put24(at + 1, v.len() as u32);
        for (i, s) in v.iter().enumerate() {
            let p = self.reserve(s.len() + 1, 1)?;
            self.b[p..p + s.len()].copy_from_slice(s);
            self.put32(at + 4 + i * 4, (p - at) as u32);
        }
        let end = self.b.len() - at;
        self.put32(at + 4 + v.len() * 4, end as u32);
        self.reserve(0, 4)?;
        Ok(at)
    }

    fn container(&mut self, c: &Node, depth: usize) -> Result<usize, BymlError> {
        let n = c.len();
        if depth > DEPTH {
            return Err(BymlError::TooDeep);
        }
        if n > 0xFF_FFFF {
            return Err(BymlError::TooLarge);
        }
        let (slots, size) = match c {
            Node::Array(_) => (4 + ((n + 3) & !3), 4 + ((n + 3) & !3) + n * 4),
            Node::Dict(_) => (4, 4 + n * 8),
            Node::Hash32(_) => (4, (4 + n * 9 + 3) & !3),
            _ => (4, (4 + n * 13 + 3) & !3),
        };
        let at = self.reserve(size, 4)?;
        self.b[at] = c.kind();
        self.put24(at + 1, n as u32);
        match c {
            Node::Array(v) => {
                for (k, child) in v.iter().enumerate() {
                    let word = self.value(child, depth + 1)?;
                    self.b[at + 4 + k] = child.kind();
                    self.put32(at + slots + k * 4, word);
                }
            }
            Node::Dict(d) => {
                for (k, (key, child)) in d.iter().enumerate() {
                    let word = self.value(child, depth + 1)?;
                    let index = index_of(&self.keys, key);
                    self.put24(at + 4 + k * 8, index);
                    self.b[at + 4 + k * 8 + 3] = child.kind();
                    self.put32(at + 4 + k * 8 + 4, word);
                }
            }
            Node::Hash32(h) => {
                for (k, (hash, child)) in h.iter().enumerate() {
                    let word = self.value(child, depth + 1)?;
                    self.put32(at + 4 + k * 8, hash as u32);
                    self.put32(at + 4 + k * 8 + 4, word);
                    self.b[at + 4 + n * 8 + k] = child.kind();
                }
            }
            Node::Hash64(h) => {
                for (k, (hash, child)) in h.iter().enumerate() {
                    let word = self.value(child, depth + 1)?;
                    self.put64(at + 4 + k * 12, hash);
                    self.put32(at + 4 + k * 12 + 8, word);
                    self.b[at + 4 + n * 12 + k] = child.kind();
                }
            }
            _ => return Err(BymlError::RootNotContainer),
        }
        Ok(at)
    }

    fn value(&mut self, node: &Node, depth: usize) -> Result<u32, BymlError> {
        Ok(match node {
            Node::String(s) => index_of(&self.strs, s),
            Node::Binary(b) => {
                let len = u32::try_from(b.len()).map_err(|_| BymlError::TooLarge)?;
                let at = self.reserve(4 + b.len(), 4)?;
                self.put32(at, len);
                self.b[at + 4..at + 4 + b.len()].copy_from_slice(b);
                at as u32
            }
            Node::Bool(b) => u32::from(*b),
            Node::Int(v) => *v as u32,
            Node::Float(v) => v.to_bits(),
            Node::UInt(v) => *v,
            Node::Int64(v) => self.wide(*v as u64)?,
            Node::UInt64(v) => self.wide(*v)?,
            Node::Double(v) => self.wide(v.to_bits())?,
            Node::Null => 0,
            Node::Array(_) | Node::Dict(_) | Node::Hash32(_) | Node::Hash64(_) => self.container(node, depth)? as u32,
        })
    }

    fn wide(&mut self, bits: u64) -> Result<u32, BymlError> {
        let at = self.reserve(8, 8)?;
        self.put64(at, bits);
        Ok(at as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        let mut row = Dict::new();
        row.insert("__RowId", Node::string("Obj_A"));
        row.insert("Life", Node::Int(-3));
        row.insert("Speed", Node::Float(1.5));
        row.insert("Big", Node::UInt64(1 << 40));
        row.insert("Ratio", Node::Double(0.25));
        row.insert("Blob", Node::Binary(vec![1, 2, 3]));
        row.insert("Off", Node::Null);
        row.insert("On", Node::Bool(true));
        let mut map = HashMap::new();
        map.insert(7, Node::UInt(9));
        map.insert(3, Node::Int64(-1));
        row.insert("Map", Node::Hash32(map));
        let mut wide = HashMap::new();
        wide.insert(u64::MAX, Node::string("Obj_A"));
        row.insert("Wide", Node::Hash64(wide));
        Document { big_endian: false, version: 7, root: Some(Node::Array(vec![Node::Dict(row), Node::Array(vec![])])) }
    }

    #[test]
    fn writes_and_reads_back_both_byte_orders() {
        for be in [false, true] {
            let mut doc = sample();
            doc.big_endian = be;
            let bytes = doc.write().unwrap();
            assert_eq!(&bytes[..2], if be { b"BY" } else { b"YB" });
            let back = Document::read(&bytes).unwrap();
            assert_eq!(back, doc);
            assert_eq!(back.write().unwrap(), bytes, "a document read and written is the same bytes");
        }
    }

    #[test]
    fn dictionaries_stay_sorted_and_refuse_a_key_twice() {
        let mut d = Dict::new();
        assert!(d.insert("b", Node::Null));
        assert!(d.insert("a", Node::Null));
        assert!(!d.insert("a", Node::Int(1)));
        assert_eq!(d.keys().collect::<Vec<_>>(), [&b"a"[..], b"b"]);
        assert_eq!(d.position("b"), Some(1));
        assert!(Dict::from_entries(vec![(b"x".to_vec(), Node::Null), (b"x".to_vec(), Node::Null)]).is_none());
    }

    #[test]
    fn floats_compare_by_bits() {
        assert_eq!(Node::Float(f32::NAN), Node::Float(f32::NAN));
        assert_ne!(Node::Float(0.0), Node::Float(-0.0));
    }

    /// A little-endian document by hand: a dictionary whose entries are out of order, which reads sorted.
    #[test]
    fn reads_an_unsorted_dictionary_sorted() {
        let mut b = Vec::new();
        b.extend_from_slice(b"YB\x07\x00");
        b.extend_from_slice(&16u32.to_le_bytes()); // the key table
        b.extend_from_slice(&0u32.to_le_bytes()); // no string table
        b.extend_from_slice(&36u32.to_le_bytes()); // the root
        // the key table at 16: two keys, their offsets from the table's start and its end's
        b.extend_from_slice(&[0xC2, 2, 0, 0]);
        for off in [16u32, 18, 20] {
            b.extend_from_slice(&off.to_le_bytes());
        }
        b.extend_from_slice(b"a\0b\0");
        assert_eq!(b.len(), 36);
        // the root at 36: a dictionary of two, "b" (key 1) first
        b.extend_from_slice(&[0xC1, 2, 0, 0]);
        b.extend_from_slice(&[1, 0, 0, kind::INT]);
        b.extend_from_slice(&5u32.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, kind::INT]);
        b.extend_from_slice(&4u32.to_le_bytes());
        let doc = Document::read(&b).unwrap();
        let root = doc.root.unwrap();
        let d = root.as_dict().unwrap();
        assert_eq!(d.entry(0), Some((&b"a"[..], &Node::Int(4))));
        assert_eq!(d.entry(1), Some((&b"b"[..], &Node::Int(5))));
        // the same with "b" twice is refused
        let at = b.len() - 8;
        b[at] = 1;
        assert_eq!(Document::read(&b), Err(BymlError::KeyTwice));
    }

    #[test]
    fn refuses_what_is_broken() {
        assert_eq!(Document::read(b"XX"), Err(BymlError::NotByml));
        let mut bytes = sample().write().unwrap();
        bytes[2] = 9;
        assert_eq!(Document::read(&bytes), Err(BymlError::Version));
        let good = sample().write().unwrap();
        assert!(Document::read(&good[..good.len() - 8]).is_err(), "cut short");
        let mut no_root = good.clone();
        no_root[12..16].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(Document::read(&no_root), Err(BymlError::RootNotContainer));
    }

    #[test]
    fn keeps_the_depth_limit() {
        let mut node = Node::Array(vec![]);
        for _ in 0..DEPTH {
            node = Node::Array(vec![node]);
        }
        let ok = Document { big_endian: false, version: 7, root: Some(node.clone()) };
        let bytes = ok.write().unwrap();
        assert!(Document::read(&bytes).is_ok());
        let deep = Document { big_endian: false, version: 7, root: Some(Node::Array(vec![node])) };
        assert_eq!(deep.write(), Err(BymlError::TooDeep));
    }

    #[test]
    fn refuses_a_nul_in_a_string() {
        let doc =
            Document { big_endian: false, version: 7, root: Some(Node::Array(vec![Node::String(b"a\0".to_vec())])) };
        assert_eq!(doc.write(), Err(BymlError::Nul));
    }

    #[test]
    fn a_document_with_no_root() {
        let doc = Document { big_endian: false, version: 2, root: None };
        let bytes = doc.write().unwrap();
        assert_eq!(bytes.len(), 16);
        assert_eq!(Document::read(&bytes).unwrap(), doc);
    }
}
