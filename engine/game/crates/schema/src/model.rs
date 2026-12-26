//! The schema, read and checked: every item of `game/modapi/schema/*.toml`, typed.
//!
//! Each struct is one table of the schema with what the checks found out about it filled in (a function's path, the
//! errors it throws, the feature it has). Names that point at another item (a record's name, a permission's) stay
//! strings: the checks made sure each names an item that exists, and the lookups on [`Schema`] find it.

use std::path::PathBuf;

use crate::ty::Type;

/// The whole schema: what `Schema::load` read from `game/modapi/schema/` and checked.
#[derive(Debug, Clone)]
pub struct Schema {
    /// The repository it was read from (the outputs that read other files of it start here).
    pub root: PathBuf,
    /// The API's version, `major.minor` (`0.1`).
    pub version: String,
    /// The SHA-256 of the schema's files, hex: what every output names (see [`crate::schema_hash`]).
    pub hash: String,
    /// The modules a script imports, `claysong` first.
    pub modules: Vec<Module>,
    /// Where a mod's code runs (`mod`, `worker`, `content`).
    pub contexts: Vec<Named>,
    /// The threads events fire on.
    pub threads: Vec<Named>,
    /// The phases of a frame where events fire and filters run.
    pub phases: Vec<Phase>,
    /// The error classes: the base first, then the ones a call throws.
    pub errors: Vec<ErrorDef>,
    /// The permissions a manifest asks for, in the schema's order.
    pub permissions: Vec<Permission>,
    /// The limits of a structured value, when the schema has them.
    pub value: Option<ValueLimits>,
    /// The handle types (`types.toml`'s `[[handle]]`).
    pub handles: Vec<HandleType>,
    /// The units (`int` or `number` with a meaning).
    pub units: Vec<Unit>,
    /// The enums.
    pub enums: Vec<Enum>,
    /// The records, each after every record it holds.
    pub records: Vec<Record>,
    /// The interfaces: functions written once and bound by several namespaces.
    pub interfaces: Vec<Interface>,
    /// The namespaces, in `api.toml`'s order (a parent before its children).
    pub namespaces: Vec<Namespace>,
    /// Every feature `has()` names, sorted by name.
    pub features: Vec<Feature>,
    /// The rules every flag write keeps.
    pub writes: Writes,
}

impl Schema {
    /// The base error class (every other one extends it).
    #[must_use]
    pub fn error_base(&self) -> &ErrorDef {
        &self.errors[0]
    }

    /// The error classes a call can throw (all but the base), in their code order.
    #[must_use]
    pub fn thrown(&self) -> &[ErrorDef] {
        &self.errors[1..]
    }

    /// The record of that name.
    #[must_use]
    pub fn record(&self, name: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.name == name)
    }

    /// The enum of that name.
    #[must_use]
    pub fn enum_named(&self, name: &str) -> Option<&Enum> {
        self.enums.iter().find(|e| e.name == name)
    }

    /// The handle type of that name.
    #[must_use]
    pub fn handle(&self, name: &str) -> Option<&HandleType> {
        self.handles.iter().find(|h| h.name == name)
    }

    /// The interface of that name.
    #[must_use]
    pub fn interface(&self, name: &str) -> Option<&Interface> {
        self.interfaces.iter().find(|i| i.name == name)
    }

    /// The namespace of that name (`game.flags`).
    #[must_use]
    pub fn namespace(&self, name: &str) -> Option<&Namespace> {
        self.namespaces.iter().find(|n| n.name == name)
    }

    /// A namespace's index in [`Schema::namespaces`].
    #[must_use]
    pub fn namespace_index(&self, name: &str) -> Option<usize> {
        self.namespaces.iter().position(|n| n.name == name)
    }

    /// A phase's index in [`Schema::phases`] (0 for an unknown one, which a checked schema has none of).
    #[must_use]
    pub fn phase_index(&self, name: &str) -> usize {
        self.phases.iter().position(|p| p.name == name).unwrap_or(0)
    }

    /// Every function a script calls, in the tables' order: each namespace's (its interface's included), then each
    /// handle type's own methods.
    pub fn all_functions(&self) -> impl Iterator<Item = (Option<&Namespace>, &Function)> {
        self.namespaces
            .iter()
            .flat_map(|n| n.functions.iter().map(move |f| (Some(n), f)))
            .chain(self.handles.iter().flat_map(|h| h.functions.iter().map(|f| (None, f))))
    }

    /// Every event, namespaces' then handles', in the order they fire: by phase, then by order.
    #[must_use]
    pub fn events_in_order(&self) -> Vec<&Event> {
        let mut evs: Vec<&Event> = self
            .namespaces
            .iter()
            .flat_map(|n| n.events.iter())
            .chain(self.handles.iter().flat_map(|h| h.events.iter()))
            .collect();
        evs.sort_by_key(|e| (self.phase_index(&e.phase), e.order));
        evs
    }

    /// Every filter, by phase then by order.
    #[must_use]
    pub fn filters_in_order(&self) -> Vec<&Filter> {
        let mut fls: Vec<&Filter> = self.namespaces.iter().flat_map(|n| n.filters.iter()).collect();
        fls.sort_by_key(|x| (self.phase_index(&x.phase), x.order));
        fls
    }

    /// The function at that path (`game.flags.get`, `actor.info` of a handle's own), if any.
    #[must_use]
    pub fn function(&self, path: &str) -> Option<&Function> {
        self.all_functions().map(|(_, f)| f).find(|f| f.path == path)
    }
}

/// A thing with a name and its words (a context, a thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// Its name.
    pub name: String,
    /// What it is.
    pub doc: String,
}

/// A phase of the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    /// Its name (`acquire`).
    pub name: String,
    /// The thread it runs on.
    pub thread: String,
    /// Where in the frame it is.
    pub doc: String,
}

/// A module a script imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Its specifier (`claysong/game`).
    pub name: String,
    /// What it holds.
    pub doc: String,
    /// A name kept for a later version: importing it is refused.
    pub reserved: bool,
    /// JavaScript Claysong ships for it: its source, as the schema names it (`modapi/ui/runtime.js`, under `game/`).
    pub js: Option<String>,
    /// Its hand-written declarations (`modapi/ui/claysong-ui.d.ts`, under `game/`).
    pub types: Option<String>,
    /// The page of `docs/modding/` that explains it.
    pub guide: Option<String>,
    /// The features `has()` answers for it (a JavaScript module's own).
    pub features: Vec<String>,
    /// The permissions its members check (a JavaScript module's own).
    pub permissions: Vec<String>,
    /// The namespace whose object is its default export; `None` for a reserved or JavaScript module.
    pub ns: Option<String>,
}

/// An error class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorDef {
    /// Its name (`ArgumentError`).
    pub name: String,
    /// When it is thrown.
    pub doc: String,
    /// Whether it is the base every other extends.
    pub base: bool,
    /// Its own fields, all strings, in order.
    pub fields: Vec<ErrorField>,
}

/// A field of an error class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorField {
    /// Its name (`permission`).
    pub name: String,
    /// What it holds.
    pub doc: String,
}

/// How much a permission lets a mod do, as the player is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Risk {
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// Unsafe: full access to the running game.
    Unsafe,
}

impl Risk {
    /// Every risk, lowest first.
    pub const ALL: [Risk; 4] = [Risk::Low, Risk::Medium, Risk::High, Risk::Unsafe];

    /// Its name in the schema (`low`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
            Risk::Unsafe => "unsafe",
        }
    }

    /// The risk of that name.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }
}

/// A permission a manifest asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    /// Its name as a manifest writes it (`state.read`; `net:<origin>` for a pattern).
    pub name: String,
    /// Its risk.
    pub risk: Risk,
    /// What the player is told at the grant.
    pub told: String,
    /// The API version it arrived in.
    pub since: String,
    /// The host code that checks it, for a permission no schema member needs.
    pub host: Option<String>,
    /// Only Claysong's own system mods may hold it.
    pub system: bool,
    /// A way off the PC (never held with raw game data).
    pub off_pc: bool,
    /// Raw data that stays on the PC: the game's own (its files, its memory) or what identifies the PC (its hardware's
    /// names); never held with a way off it.
    pub raw: bool,
}

/// The limits of a structured value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueLimits {
    /// Arrays and objects inside each other, at most.
    pub depth: i64,
    /// Bytes of JSON text, at most.
    pub bytes: i64,
    /// What a structured value is.
    pub doc: String,
}

/// A unit: an `int` or a `number` with a meaning (`QuarterHearts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// Its name.
    pub name: String,
    /// The number type it is.
    pub of: crate::ty::UnitOf,
    /// The API version it arrived in.
    pub since: String,
    /// What it measures.
    pub doc: String,
}

/// An enum: one of a few names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    /// Its name.
    pub name: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it says.
    pub doc: String,
    /// Its values, in order.
    pub values: Vec<EnumValue>,
}

/// One value of an enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumValue {
    /// Its name (lowerCamelCase).
    pub name: String,
    /// What it means.
    pub doc: String,
}

/// A record: named fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Its name.
    pub name: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it holds.
    pub doc: String,
    /// Its fields, in order.
    pub fields: Vec<Field>,
    /// An options record: an argument whose every field may be left out.
    pub options: bool,
}

/// A field of a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Its name.
    pub name: String,
    /// Its type.
    pub ty: Type,
    /// What it holds.
    pub doc: String,
    /// The API version it arrived in (its record's when not its own).
    pub since: String,
    /// The feature a build may lack, which then reads the field as null.
    pub feature: Option<String>,
}

/// A function's parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    /// Its name.
    pub name: String,
    /// Its type.
    pub ty: Type,
    /// What it is.
    pub doc: String,
    /// Any number of values (log's parts): the last parameter only, a `value`.
    pub variadic: bool,
    /// A `value` that is data, crossing as JSON text.
    pub structured: bool,
    /// The record it is, for a record parameter.
    pub record: Option<String>,
    /// A trailing options record that may be left out.
    pub optional: bool,
    /// A list of records (`list<R>`, R an options record): the record's name, each item read as `record`'s are.
    pub list_of: Option<String>,
    /// A callback's TypeScript type (`() => void` unless the schema says).
    pub ts: Option<String>,
}

/// A function's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Returns {
    /// Its type.
    pub ty: Type,
    /// What it is.
    pub doc: String,
}

/// The name list an `UnknownNameError` names, and the argument that was not in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownName {
    /// The list (`flags`).
    pub list: String,
    /// The parameter's name.
    pub param: String,
    /// The parameter's index.
    pub index: usize,
}

/// A function a script calls: a namespace's, an interface's bound to a namespace, or a handle's own method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name.
    pub name: String,
    /// Its path (`game.flags.get`; `has` in the module `claysong`; `actor.info` for a handle's own).
    pub path: String,
    /// The API version it arrived in.
    pub since: String,
    /// The permission it needs, `none` for none.
    pub permission: String,
    /// Where it may be called.
    pub contexts: Vec<String>,
    /// What it does.
    pub doc: String,
    /// Its parameters.
    pub params: Vec<Param>,
    /// Its result, if any.
    pub returns: Option<Returns>,
    /// Every error class it throws, in code order.
    pub throws: Vec<String>,
    /// Its feature (its path), none in the module `claysong` and for a handle's own.
    pub feature: Option<String>,
    /// Whether its result is frozen and the same within a frame (`cache = "frame"`).
    pub cache_frame: bool,
    /// The name list of its `UnknownNameError`.
    pub unknown_name: Option<UnknownName>,
    /// The interface it is a function of, bound here.
    pub interface: Option<String>,
    /// Its binding's index among the interface's bindings.
    pub binding: Option<usize>,
    /// Its TypeScript signature, when the schema gives one.
    pub ts: Option<String>,
    /// Whether it returns a Promise the service settles later.
    pub is_async: bool,
    /// The index of its callback parameter.
    pub callback: Option<usize>,
    /// Whether its result is a Subscription of its callback.
    pub subscribes: bool,
    /// The handle type whose own method it is.
    pub handle: Option<String>,
    /// The handle type whose objects have it as a method too (its first parameter).
    pub method: Option<String>,
    /// Whether it is also that handle's `[Symbol.dispose]`.
    pub dispose: bool,
    /// Its own features for parts of what it takes (`<path>.<word>`).
    pub options: Vec<String>,
}

/// An event: an object with `on(listener)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Its name.
    pub name: String,
    /// Its path (`game.frame`; `action.pressed` for a handle's).
    pub path: String,
    /// The API version it arrived in.
    pub since: String,
    /// The permission subscribing needs, `none` for none.
    pub permission: String,
    /// The phase it fires at.
    pub phase: String,
    /// The phase's thread.
    pub thread: String,
    /// Its place among the phase's events.
    pub order: i64,
    /// The record it carries.
    pub payload: String,
    /// What it tells.
    pub doc: String,
    /// Its feature (its path; none for a handle's).
    pub feature: Option<String>,
    /// Whether it fires for one mod at a time (`scope = "mod"`).
    pub to_mod: bool,
    /// The handle type it is an event of.
    pub handle: Option<String>,
    /// The options record `on()` takes as a filter.
    pub filter: Option<String>,
    /// The filter's fields, each a payload field of the same type.
    pub filter_fields: Vec<String>,
    /// Whether `on()` needs the filter.
    pub filter_required: bool,
    /// `on()` also takes, first, the ids it is told of (`on("a", fn)`, `on(["a", "b"], fn)`): payloads whose `id` is
    /// one of them, each one of the mod's own (this TypeScript type: `SettingId`).
    pub filter_ids: Option<String>,
}

impl Event {
    /// Its scope as the schema writes it: `mod` or `all`.
    #[must_use]
    pub fn scope(&self) -> &'static str {
        if self.to_mod { "mod" } else { "all" }
    }
}

/// A filter (spec 8.2): a function that changes a draft of a record at a phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Its name.
    pub name: String,
    /// Its path.
    pub path: String,
    /// The API version it arrived in.
    pub since: String,
    /// The permission it needs.
    pub permission: String,
    /// The phase it runs at.
    pub phase: String,
    /// The phase's thread.
    pub thread: String,
    /// Its place among the phase's filters.
    pub order: i64,
    /// The record it filters.
    pub draft: String,
    /// The draft's fields it cannot change.
    pub readonly: Vec<String>,
    /// The claim an exclusive one takes.
    pub claim: Option<String>,
    /// What it filters.
    pub doc: String,
    /// Its feature (its path).
    pub feature: String,
}

/// A constant of a namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constant {
    /// Its name.
    pub name: String,
    /// Its type: a string or a record.
    pub ty: Type,
    /// A string constant's value; a record's is the host's.
    pub value: Option<String>,
    /// Its path.
    pub path: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it is.
    pub doc: String,
}

/// A namespace: a module's object, or one nested in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Namespace {
    /// Its name (`game.flags`).
    pub name: String,
    /// Its module.
    pub module: String,
    /// Its parent namespace, for a nested one.
    pub parent: Option<String>,
    /// Its name on its parent's object (`flags`).
    pub member: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it holds.
    pub doc: String,
    /// Its functions, its interface's first.
    pub functions: Vec<Function>,
    /// Its events.
    pub events: Vec<Event>,
    /// Its constants.
    pub constants: Vec<Constant>,
    /// Its filters.
    pub filters: Vec<Filter>,
    /// The interface it binds.
    pub implements: Option<String>,
    /// TypeScript its module declares beside its members.
    pub ts_types: Option<String>,
}

/// A handle type: a game object or a mod's resource a script holds by reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandleType {
    /// Its name (`Actor`).
    pub name: String,
    /// Its name lowerCamelCase (`actor`), its own methods' path prefix.
    pub lower: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it is.
    pub doc: String,
    /// The method that ends it, for a mod's resource.
    pub release: Option<String>,
    /// Its own methods.
    pub functions: Vec<Function>,
    /// Its own events.
    pub events: Vec<Event>,
    /// The namespace functions that take it first (`method = true`).
    pub methods: Vec<Function>,
    /// The path of the namespace function that is its `[Symbol.dispose]`.
    pub dispose: Option<String>,
    /// Whether `release` names one of its own methods.
    pub own_release: bool,
}

/// An interface: functions written once, bound by each namespace that implements it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// Its name (`Store`).
    pub name: String,
    /// The API version it arrived in.
    pub since: String,
    /// What it is.
    pub doc: String,
    /// Its functions, as written once (no path or feature of a binding).
    pub functions: Vec<Function>,
    /// The namespaces that bind it, in order.
    pub bindings: Vec<String>,
}

/// What a feature names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeatureKind {
    /// A namespace.
    Namespace,
    /// A function.
    Function,
    /// A part of what a function takes.
    Option,
    /// An event.
    Event,
    /// A filter.
    Filter,
    /// A JavaScript module.
    Module,
    /// A record's field.
    Field,
}

impl FeatureKind {
    /// Its name in the outputs (`namespace`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            FeatureKind::Namespace => "namespace",
            FeatureKind::Function => "function",
            FeatureKind::Option => "option",
            FeatureKind::Event => "event",
            FeatureKind::Filter => "filter",
            FeatureKind::Module => "module",
            FeatureKind::Field => "field",
        }
    }
}

/// A feature `has()` and a manifest's `requires` name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    /// Its name (`game.flags.get`).
    pub name: String,
    /// What it names.
    pub kind: FeatureKind,
}

/// The write rules (`game.flags.toml`'s `[[writable]]`, `[[deny]]` and `[[range]]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Writes {
    /// The kinds of flag a mod may write.
    pub writable: Vec<WritableKind>,
    /// The flags no mod writes.
    pub deny: Vec<Deny>,
    /// Flags bounded more than their kind.
    pub ranges: Vec<FlagRange>,
}

/// A kind of flag a mod may write, and its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritableKind {
    /// `bool` or `int`.
    pub kind: String,
    /// The API version it arrived in.
    pub since: String,
    /// The least value.
    pub min: i64,
    /// The most.
    pub max: i64,
    /// How it is written.
    pub doc: String,
}

/// A flag no mod writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deny {
    /// The game's name of the flag.
    pub flag: String,
    /// The API version it arrived in.
    pub since: String,
    /// Why.
    pub doc: String,
}

/// A flag whose values are bounded more than its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagRange {
    /// The flag.
    pub flag: String,
    /// The `PlayerState` field it is.
    pub field: Option<String>,
    /// The API version it arrived in.
    pub since: String,
    /// The least value.
    pub min: i64,
    /// The most.
    pub max: i64,
    /// The flag whose value now is its most.
    pub max_flag: Option<String>,
    /// That flag's `PlayerState` field.
    pub max_field: Option<String>,
    /// Why.
    pub doc: String,
}
