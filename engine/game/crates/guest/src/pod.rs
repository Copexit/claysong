//! The types a guest address may hold.

use crate::GuestPtr;

/// A type any bytes of guest memory are a valid value of: plain numbers, arrays of them, guest pointers, and
/// `#[repr(C)]` structs of such fields with no padding (made with [`pod!`](crate::pod!)).
///
/// `bool`, `char`, enums and references are not: a guest byte of 2 is no `bool`. Read such a field as its integer
/// and convert it.
///
/// # Safety
///
/// Every bit pattern of `size_of::<Self>()` bytes must be a valid value of the type, and the type must have no
/// padding bytes (a write copies every byte of the value into guest memory).
pub unsafe trait Pod: Copy + Send + Sync + 'static {}

macro_rules! pod_numbers {
    ($($t:ty),*) => {
        // SAFETY: plain integers and floats: every bit pattern is a value, and they have no padding.
        $(unsafe impl Pod for $t {})*
    };
}
pod_numbers!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

// SAFETY: an array of Pod elements has no padding between them (an element's size is a multiple of its alignment)
// and every element's bits are valid.
unsafe impl<T: Pod, const N: usize> Pod for [T; N] {}

// SAFETY: GuestPtr is repr(transparent) over a u64 (the PhantomData has no bytes): any u64 is a guest address, valid
// or not, and an access through it is checked when it is made.
unsafe impl<T: 'static> Pod for GuestPtr<T> {}

/// Declares a `#[repr(C)]` struct that mirrors one of the game's, and makes it [`Pod`].
///
/// Each field must itself be `Pod`, and the struct must have no padding: both are checked when it compiles, so a
/// layout that does not match the game's own fails the build rather than reading the wrong bytes. Field offsets are
/// the game's; write a `// +0x18` comment beside each, as the game's layout gives it.
///
/// ```
/// guest::pod! {
///     /// A sead::Vector3f.
///     pub struct Vec3 {
///         /// +0x0
///         pub x: f32,
///         /// +0x4
///         pub y: f32,
///         /// +0x8
///         pub z: f32,
///     }
/// }
/// assert_eq!(core::mem::size_of::<Vec3>(), 12);
/// ```
#[macro_export]
macro_rules! pod {
    ($(#[$m:meta])* $vis:vis struct $name:ident { $($(#[$fm:meta])* $fvis:vis $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$m])*
        #[repr(C)]
        #[derive(Clone, Copy, Debug, PartialEq)]
        $vis struct $name { $($(#[$fm])* $fvis $field: $ty),* }

        const _: () = assert!(
            ::core::mem::size_of::<$name>() == 0 $(+ ::core::mem::size_of::<$ty>())*,
            concat!("the guest struct ", stringify!($name), " has padding: its fields do not match the game's layout")
        );
        const _: fn() = || {
            fn each_field_is_pod<T: $crate::Pod>() {}
            $(each_field_is_pod::<$ty>();)*
        };
        // SAFETY: repr(C) with no padding (asserted above) and every field Pod (asserted above): every bit pattern
        // of its bytes is a value.
        #[allow(unsafe_code)]
        unsafe impl $crate::Pod for $name {}
    };
}

#[cfg(test)]
mod tests {
    crate::pod! {
        /// A test struct.
        pub struct Pair {
            /// +0x0
            pub a: u32,
            /// +0x4
            pub b: f32,
        }
    }

    #[test]
    fn a_pod_struct_has_the_fields_size() {
        assert_eq!(core::mem::size_of::<Pair>(), 8);
    }
}
