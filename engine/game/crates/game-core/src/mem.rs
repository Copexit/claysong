//! Bounded reads and writes of the game's records: a pointer read from the game, plus a field's offset.
//!
//! Every game service walks the game's live records (the actor list, Hero, the flags, the state) while the game's own
//! threads keep changing them. So every read here is bounded and never faults: an address in the null pointer's page
//! (below 1 MB), outside the guest window, or a pointer whose field's address would wrap past 2^64 (a half-built or
//! torn record's pointer, such as `0xFFFF_FFFF_FFFF_FFFF`, whose field would wrap around to a low address) reads as
//! nothing and is never written. What is read is what the memory held at that moment; the game's own writes are not
//! locked against.
//!
//! This is the C's `game_peek`, `game_peek_at` and `game_guest_at` (host/game/flags.c). Reads copy bytes, as the C's
//! `memcpy` did, so a field need not be aligned. Offsets are never written as numbers here: they are [`Field`]s of
//! [`crate::layout`].

use core::marker::PhantomData;

use guest::NULL_PAGE_END;

/// A plain number of the game's, read from and written to guest memory as its little-endian bytes.
pub trait Scalar: Copy + Send + Sync + 'static {
    /// Its size in bytes.
    const SIZE: usize;
    /// The value of its little-endian bytes (`b` is exactly [`Self::SIZE`] long).
    fn from_le(b: &[u8]) -> Self;
    /// Its little-endian bytes into `out` (exactly [`Self::SIZE`] long).
    fn to_le(self, out: &mut [u8]);
}

macro_rules! scalars {
    ($($t:ty),*) => {$(
        impl Scalar for $t {
            const SIZE: usize = core::mem::size_of::<$t>();
            fn from_le(b: &[u8]) -> Self {
                let mut a = [0u8; core::mem::size_of::<$t>()];
                a.copy_from_slice(b);
                <$t>::from_le_bytes(a)
            }
            fn to_le(self, out: &mut [u8]) {
                out.copy_from_slice(&self.to_le_bytes());
            }
        }
    )*};
}
scalars!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

/// The guest address of the `len` bytes at `base + off`, when all of them may be touched: `None` when the sum wraps,
/// lies in the null pointer's page, or leaves the guest window (`game_guest_at`).
#[must_use]
pub fn at(base: u64, off: u64, len: u64) -> Option<u64> {
    let a = base.checked_add(off)?;
    if a < NULL_PAGE_END {
        return None;
    }
    host_sys::mem::range(a, len)?;
    Some(a)
}

/// Copies the bytes at `base + off` into `out`: `false` (and `out` untouched) when any of them may not be read.
#[must_use]
pub fn read_bytes(base: u64, off: u64, out: &mut [u8]) -> bool {
    let Some(a) = at(base, off, out.len() as u64) else { return false };
    // (guest::read_bytes checks the whole range before it copies a byte, so a refusal leaves out untouched)
    guest::read_bytes(a, out).is_ok()
}

/// Copies `bytes` to `base + off`, and marks the pages written: `false` (nothing written) when any byte may not be.
#[must_use]
pub fn write_bytes(base: u64, off: u64, bytes: &[u8]) -> bool {
    let Some(a) = at(base, off, bytes.len() as u64) else { return false };
    guest::write_bytes(a, bytes).is_ok()
}

/// The number at `base + off`, `None` when it may not be read.
#[must_use]
pub fn read<T: Scalar>(base: u64, off: u64) -> Option<T> {
    let mut b = [0u8; 8];
    let b = &mut b[..T::SIZE];
    read_bytes(base, off, b).then(|| T::from_le(b))
}

/// Writes the number at `base + off`: `false` when it may not be written.
///
/// An aligned 4- or 8-byte number is one store, so a reader on another thread sees the old value or the new one,
/// never half of each (the C's relaxed atomic store); others are copied byte by byte.
#[must_use]
pub fn write<T: Scalar>(base: u64, off: u64, v: T) -> bool {
    let Some(a) = at(base, off, T::SIZE as u64) else { return false };
    let mut b = [0u8; 8];
    v.to_le(&mut b[..T::SIZE]);
    match T::SIZE {
        4 if a % 4 == 0 => guest::GuestPtr::<u32>::new(a).write(u32::from_le_bytes([b[0], b[1], b[2], b[3]])).is_ok(),
        8 if a % 8 == 0 => guest::GuestPtr::<u64>::new(a).write(u64::from_le_bytes(b)).is_ok(),
        _ => guest::write_bytes(a, &b[..T::SIZE]).is_ok(),
    }
}

/// A pointer at `base + off`: `None` when it may not be read or is 0.
#[must_use]
pub fn read_ptr(base: u64, off: u64) -> Option<u64> {
    read::<u64>(base, off).filter(|&p| p != 0)
}

/// A `#[repr(C)]` mirror of one of the game's structs (made with [`guest::pod!`]) at `base + off`, `None` when it
/// may not be read or is not aligned for its type.
#[must_use]
pub fn read_pod<T: guest::Pod>(base: u64, off: u64) -> Option<T> {
    let a = at(base, off, core::mem::size_of::<T>() as u64)?;
    guest::GuestPtr::<T>::new(a).read().ok()
}

/// Writes a mirror of one of the game's structs at `base + off`, and marks its pages: `false` when it may not be.
#[must_use]
pub fn write_pod<T: guest::Pod>(base: u64, off: u64, v: T) -> bool {
    let Some(a) = at(base, off, core::mem::size_of::<T>() as u64) else { return false };
    guest::GuestPtr::<T>::new(a).write(v).is_ok()
}

/// A field of one of the game's records: its offset and its type. Every offset of the game's is one of these, named
/// in [`crate::layout`]; feature code reads `layout::actor::LIFE.read(actor)`, never a number.
pub struct Field<T> {
    off: u64,
    _t: PhantomData<fn() -> T>,
}

impl<T> Field<T> {
    /// The field `off` bytes into its record.
    #[must_use]
    pub const fn new(off: u64) -> Self {
        Self { off, _t: PhantomData }
    }

    /// Its offset.
    #[must_use]
    pub const fn offset(self) -> u64 {
        self.off
    }

    /// The guest address of the field of the record at `base`, `None` when it wraps or lies in the null page
    /// (the window is not checked: the field's reads check it).
    #[must_use]
    pub fn addr(self, base: u64) -> Option<u64> {
        base.checked_add(self.off).filter(|&a| a >= NULL_PAGE_END)
    }
}

impl<T: Scalar> Field<T> {
    /// The field of the record at `base`, `None` when it may not be read.
    #[must_use]
    pub fn read(self, base: u64) -> Option<T> {
        read(base, self.off)
    }

    /// Writes the field of the record at `base`: `false` when it may not be written.
    #[must_use]
    pub fn write(self, base: u64, v: T) -> bool {
        write(base, self.off, v)
    }
}

impl Field<u64> {
    /// The pointer the field holds, `None` when it may not be read or is null.
    #[must_use]
    pub fn read_ptr(self, base: u64) -> Option<u64> {
        read_ptr(base, self.off)
    }
}

impl<T: guest::Pod> Field<T> {
    /// A struct field of the record at `base` (see [`read_pod`]).
    #[must_use]
    pub fn read_pod(self, base: u64) -> Option<T> {
        read_pod(base, self.off)
    }
}

impl<T> Clone for Field<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Field<T> {}
impl<T> core::fmt::Debug for Field<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Field(+{:#x})", self.off)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const BASE: u64 = 0x8000_0000;

    #[test]
    fn a_field_that_wraps_or_falls_in_the_null_page_is_refused() {
        fake::reset();
        fake::map(BASE, 0x100);
        assert_eq!(at(u64::MAX - 4, 0x10, 4), None, "a torn pointer's field wraps around");
        assert_eq!(at(0, 0x18, 4), None, "a field of null");
        assert_eq!(at(BASE, 0xfc, 8), None, "past the window");
        assert_eq!(at(BASE, 0xf8, 8), Some(BASE + 0xf8));
    }

    #[test]
    fn numbers_read_unaligned_and_write_whole() {
        fake::reset();
        fake::map(BASE, 0x100);
        fake::write(BASE + 1, &0x1122_3344u32.to_le_bytes());
        assert_eq!(read::<u32>(BASE, 1), Some(0x1122_3344), "unaligned, as memcpy");
        assert!(write::<u32>(BASE, 0x10, 7));
        assert_eq!(fake::read(BASE + 0x10, 4), 7u32.to_le_bytes());
        assert_eq!(fake::marks(), [(BASE + 0x10, 4)]);
        assert!(!write::<u64>(BASE, 0xfc, 1), "half outside: nothing written");
        const F: Field<u16> = Field::new(0x20);
        assert!(F.write(BASE, 0xbeef));
        assert_eq!(F.read(BASE), Some(0xbeef));
    }

    #[test]
    fn a_null_pointer_reads_as_none() {
        fake::reset();
        fake::map(BASE, 0x100);
        const P: Field<u64> = Field::new(8);
        assert_eq!(P.read_ptr(BASE), None);
        fake::write_u64(BASE + 8, BASE + 0x40);
        assert_eq!(P.read_ptr(BASE), Some(BASE + 0x40));
    }
}
