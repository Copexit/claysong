//! The errors an API call can throw: the error classes of the module `claysong` (the schema's `[[error]]`s).

use std::fmt;

/// An error class a script imports from `claysong` and tells apart with `instanceof`; a native mod matches it.
///
/// The numbers are stable codes (the C runtime's statuses, in the schema's order): a log, the control bridge and a
/// test may compare them, so a class keeps its number for good and a new one takes the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u16)]
pub enum ErrorClass {
    /// An argument has the wrong type, is out of range, is missing or is one too many.
    Argument = 1,
    /// The call is not allowed where it was made (a game call from a worker, or from a stopped mod).
    Context = 2,
    /// The mod does not hold the permission the call needs.
    Permission = 3,
    /// The feature does not exist in this game build.
    NotAvailable = 4,
    /// A name (a flag, a map, an item) is not in this game build's name list.
    UnknownName = 5,
    /// Another mod holds the exclusive claim this call needs.
    Claim = 6,
    /// The handle is no longer live.
    StaleHandle = 7,
    /// A call to another mod's export failed.
    ModCall = 8,
    /// A connection or a request failed or was refused by the network's rules.
    Net = 9,
    /// Guest memory refused a read or a write.
    Memory = 10,
    /// The mod's stored data was written by a newer version than the one running.
    NewerData = 11,
    /// A store's `set` would pass its scope's quota.
    Quota = 12,
    /// Claysong refuses this change to the game, whenever it is asked.
    WriteRefused = 13,
    /// A limit of the sandbox was hit.
    Limit = 14,
    /// The mod has no file of that path.
    NotFound = 15,
    /// Claysong broke its own promise: a bug in Claysong.
    Host = 16,
    /// A change of the Insert menu's settings was refused (`claysong/settings-host`).
    SettingsHost = 17,
    /// An edit of the Mods tab was refused (`claysong/mods-host`).
    ModsHost = 18,
}

impl ErrorClass {
    /// Every class, in code order.
    pub const ALL: [ErrorClass; 18] = [
        ErrorClass::Argument,
        ErrorClass::Context,
        ErrorClass::Permission,
        ErrorClass::NotAvailable,
        ErrorClass::UnknownName,
        ErrorClass::Claim,
        ErrorClass::StaleHandle,
        ErrorClass::ModCall,
        ErrorClass::Net,
        ErrorClass::Memory,
        ErrorClass::NewerData,
        ErrorClass::Quota,
        ErrorClass::WriteRefused,
        ErrorClass::Limit,
        ErrorClass::NotFound,
        ErrorClass::Host,
        ErrorClass::SettingsHost,
        ErrorClass::ModsHost,
    ];

    /// The class's name as a script sees it (`ArgumentError`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ErrorClass::Argument => "ArgumentError",
            ErrorClass::Context => "ContextError",
            ErrorClass::Permission => "PermissionError",
            ErrorClass::NotAvailable => "NotAvailableError",
            ErrorClass::UnknownName => "UnknownNameError",
            ErrorClass::Claim => "ClaimError",
            ErrorClass::StaleHandle => "StaleHandleError",
            ErrorClass::ModCall => "ModCallError",
            ErrorClass::Net => "NetError",
            ErrorClass::Memory => "MemoryError",
            ErrorClass::NewerData => "NewerDataError",
            ErrorClass::Quota => "QuotaError",
            ErrorClass::WriteRefused => "WriteRefusedError",
            ErrorClass::Limit => "LimitError",
            ErrorClass::NotFound => "NotFoundError",
            ErrorClass::Host => "HostError",
            ErrorClass::SettingsHost => "SettingsHostError",
            ErrorClass::ModsHost => "ModsHostError",
        }
    }

    /// The class of that name, `None` for none.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The stable code.
    #[must_use]
    pub fn code(self) -> u16 {
        self as u16
    }
}

/// An error an API call returned: its class, its message, and the class's own fields (a `QuotaError`'s scope, a
/// `ClaimError`'s holder), in the order the schema lists them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct ApiError {
    /// The class.
    pub class: ErrorClass,
    /// What went wrong, in words a mod's author reads.
    pub message: String,
    /// The class's fields, by the schema's order (`None`: not set).
    pub fields: [Option<String>; 2],
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.class.name(), self.message)
    }
}

impl ApiError {
    /// An error of `class` with `message`.
    pub fn new(class: ErrorClass, message: impl Into<String>) -> Self {
        Self { class, message: message.into(), fields: [None, None] }
    }

    /// The same, with the class's first field.
    #[must_use]
    pub fn with_field(mut self, i: usize, value: impl Into<String>) -> Self {
        if let Some(f) = self.fields.get_mut(i) {
            *f = Some(value.into());
        }
        self
    }

    /// Its stable code (the class's).
    #[must_use]
    pub fn code(&self) -> u16 {
        self.class.code()
    }

    /// An `ArgumentError`.
    pub fn argument(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Argument, message)
    }

    /// A `ContextError`.
    pub fn context(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Context, message)
    }

    /// A `PermissionError` naming the permission missing.
    pub fn permission(permission: &str) -> Self {
        Self::new(ErrorClass::Permission, format!("the mod does not hold the permission {permission}"))
    }

    /// A `NotAvailableError` naming the feature missing.
    pub fn not_available(feature: &str) -> Self {
        Self::new(ErrorClass::NotAvailable, format!("{feature} is not available in this game build"))
    }

    /// An `UnknownNameError`: `name` is not in the list `list`.
    pub fn unknown_name(list: &str, name: &str) -> Self {
        Self::new(ErrorClass::UnknownName, format!("{name:?} is not one of this game build's {list}"))
    }

    /// A `LimitError`.
    pub fn limit(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Limit, message)
    }

    /// A `StaleHandleError`.
    pub fn stale(what: &str) -> Self {
        Self::new(ErrorClass::StaleHandle, format!("the {what} is no longer live"))
    }

    /// A `HostError`: a bug in Claysong.
    pub fn host(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Host, message)
    }

    /// A `ModCallError`: a call to `callee`'s export failed for `reason` (`not-running`, `no-export`, `value`,
    /// `threw`, `refused`).
    pub fn mod_call(callee: &str, reason: &str, message: impl Into<String>) -> Self {
        Self::new(ErrorClass::ModCall, message).with_field(0, callee).with_field(1, reason)
    }

    /// A `NetError`: a connection or a request for `url` failed for `reason` (`refused`, `address`, `redirect`,
    /// `failed`, `timeout`, `limit`, `not-text`, `unavailable`).
    pub fn net(url: &str, reason: &str, message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Net, message).with_field(0, url).with_field(1, reason)
    }
}

impl ApiError {
    /// A `SettingsHostError`: `code` why, `text` in a sentence to show.
    pub fn settings_host(code: &str, text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(ErrorClass::SettingsHost, text.clone()).with_field(0, code).with_field(1, text)
    }

    /// A `ModsHostError`: `code` why, `text` in a sentence to show.
    pub fn mods_host(code: &str, text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(ErrorClass::ModsHost, text.clone()).with_field(0, code).with_field(1, text)
    }
}

/// What an API call returns.
pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_the_c_runtimes_and_names_round_trip() {
        assert_eq!(ErrorClass::Argument.code(), 1);
        assert_eq!(ErrorClass::Host.code(), 16);
        for (i, c) in ErrorClass::ALL.iter().enumerate() {
            assert_eq!(usize::from(c.code()), i + 1);
            assert_eq!(ErrorClass::by_name(c.name()), Some(*c));
        }
    }
}
