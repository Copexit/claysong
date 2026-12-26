//! [`named_enum!`]: the two directions between a field-less enum and its names written once, so they cannot drift.

/// `name()`, `by_name()` and `ALL` for a field-less enum from one list of its variants and their names, so the two
/// directions cannot drift: `named_enum!(Scope { Global => "global", Save => "save" });`.
#[macro_export]
macro_rules! named_enum {
    ($ty:ident { $($v:ident => $name:literal),+ $(,)? }) => {
        impl $ty {
            /// Every variant, in order.
            pub const ALL: &'static [$ty] = &[$($ty::$v),+];

            /// Its name.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self {
                    $($ty::$v => $name),+
                }
            }

            /// The variant of that name.
            #[must_use]
            pub fn by_name(s: &str) -> Option<Self> {
                match s {
                    $($name => Some($ty::$v),)+
                    _ => None,
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Scope {
        Global,
        Save,
    }
    named_enum!(Scope { Global => "global", Save => "save" });

    #[test]
    fn each_name_reads_back_as_its_variant() {
        for &s in Scope::ALL {
            assert_eq!(Scope::by_name(s.name()), Some(s));
        }
        assert_eq!(Scope::by_name("profile"), None);
    }
}
