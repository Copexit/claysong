//! The events the UI thread posts for a mod: `[nodeId, name, payload]` at its next frame (game/DESIGN.md, "Events").

/// An event's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A Pressable pressed, a List's item chosen.
    Press,
    /// An input's value changed (a List's selection, a Tabs' tab).
    Change,
    /// A TextInput's Enter.
    Submit,
    /// An input took the focus.
    Focus,
    /// It lost it.
    Blur,
    /// Delete on an input: its default asked for.
    Reset,
    /// A window closed by the player.
    Close,
    /// A window dropped where the player dragged it.
    Move,
    /// A window resized by the player.
    Resize,
    /// The pointer over a Canvas.
    Pointer,
    /// A node's laid-out size changed.
    Layout,
    /// A List's items that show (with some to spare) changed.
    Range,
    /// A debug page opened by the host (the player's).
    Open,
    /// A root mounted `for` seconds ran out of them: its exit plays, and the reconciler unmounts it.
    Expire,
}

impl Kind {
    /// Its name as the reconciler gets it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Press => "press",
            Kind::Change => "change",
            Kind::Submit => "submit",
            Kind::Focus => "focus",
            Kind::Blur => "blur",
            Kind::Reset => "reset",
            Kind::Close => "close",
            Kind::Move => "move",
            Kind::Resize => "resize",
            Kind::Pointer => "pointer",
            Kind::Layout => "layout",
            Kind::Range => "range",
            Kind::Open => "open",
            Kind::Expire => "expire",
        }
    }
}

/// What an event carries.
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    /// Nothing.
    None,
    /// A number (an index too).
    Number(f64),
    /// A boolean.
    Bool(bool),
    /// Text.
    Text(String),
    /// `{width, height}`, virtual px.
    Size(f32, f32),
    /// `{x, y}`, virtual px.
    Point(f32, f32),
    /// `{x, y, kind}`: the pointer over a Canvas, its own virtual px, `"move"`, `"down"`, `"up"` or `"leave"`.
    Pointer(f32, f32, &'static str),
    /// `{first, last}`.
    Range(u32, u32),
}

/// One event for a mod's node.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// The mod's UI's serial.
    pub mod_serial: u32,
    /// The mod's node id.
    pub node: u32,
    /// What.
    pub kind: Kind,
    /// With.
    pub payload: Payload,
}
