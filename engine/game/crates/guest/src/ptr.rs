//! A guest address of a typed value.

use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;
use core::mem::{align_of, size_of};
use core::sync::atomic::Ordering::SeqCst;

use crate::{GuestError, Pod, checked};

/// A guest address of a value of type `T`.
///
/// It is a plain number, copied freely, and may be null or wrong: every [`read`](Self::read) and
/// [`write`](Self::write) checks it then (not in the null page, aligned for `T`, inside the guest window). A guest
/// pointer stored in guest memory is itself `Pod`, so `GuestPtr<GuestPtr<T>>::read` follows one.
///
/// A struct's field is reached with [`field`](Self::field) and its offset in the game's layout, which callers keep as
/// named constants (the `game-core` crate's `layout` module), never as numbers in feature code.
#[repr(transparent)]
pub struct GuestPtr<T> {
    addr: u64,
    _t: PhantomData<fn() -> T>,
}

impl<T> GuestPtr<T> {
    /// The null pointer.
    pub const NULL: Self = Self::new(0);

    /// The value at guest address `addr`.
    #[must_use]
    pub const fn new(addr: u64) -> Self {
        Self { addr, _t: PhantomData }
    }

    /// The guest address.
    #[must_use]
    pub const fn addr(self) -> u64 {
        self.addr
    }

    /// Whether it is 0 (other addresses in the null page are refused when accessed, but are not "null" here).
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.addr == 0
    }

    /// The same address as a pointer to another type.
    #[must_use]
    pub const fn cast<U>(self) -> GuestPtr<U> {
        GuestPtr::new(self.addr)
    }

    /// The field at `offset` bytes into the value, of type `U`. Wraps on overflow: an address past the window is
    /// refused when it is accessed.
    #[must_use]
    pub const fn field<U>(self, offset: u64) -> GuestPtr<U> {
        GuestPtr::new(self.addr.wrapping_add(offset))
    }

    /// `None` for null, the pointer otherwise.
    #[must_use]
    pub const fn non_null(self) -> Option<Self> {
        if self.addr == 0 { None } else { Some(self) }
    }
}

impl<T: Pod> GuestPtr<T> {
    /// The `i`-th value of an array that starts here.
    #[must_use]
    pub const fn index(self, i: u64) -> Self {
        Self::new(self.addr.wrapping_add(i.wrapping_mul(size_of::<T>() as u64)))
    }

    /// The value at the address now.
    pub fn read(self) -> Result<T, GuestError> {
        let p = checked(self.addr, size_of::<T>() as u64, align_of::<T>())?;
        // SAFETY: checked() returned a host pointer to size_of::<T>() mapped bytes, aligned for T (the guest address
        // is, and the window's base is page-aligned). T is Pod, so any bytes there are a valid T. The read is
        // volatile because the lifted code on other threads may write these bytes at any time.
        Ok(unsafe { core::ptr::read_volatile(p.as_ptr().cast::<T>()) })
    }

    /// Writes `value` at the address, and marks its pages as the lifted code's stores do.
    pub fn write(self, value: T) -> Result<(), GuestError> {
        let p = checked(self.addr, size_of::<T>() as u64, align_of::<T>())?;
        // SAFETY: as in read: size_of::<T>() mapped, aligned bytes. Pod has no padding, so every byte written is
        // initialized. Volatile for the same reason as the read.
        unsafe { core::ptr::write_volatile(p.as_ptr().cast::<T>(), value) };
        host_sys::mem::mark(self.addr, size_of::<T>() as u64);
        Ok(())
    }

    /// `N` values of an array that starts here.
    pub fn read_array<const N: usize>(self) -> Result<[T; N], GuestError> {
        self.cast::<[T; N]>().read()
    }
}

/// Atomic accesses of a guest word, for values other threads read and write at the same time: the game's own atomics
/// (a counter, a flag word another thread ORs into) and the SDK's sync words (a mutex's owner, an event's counter, a
/// queue's count), which the host's sync objects keep their state in. Each is sequentially consistent, as the game's
/// `ldaxr`/`stlxr` loops and the lifted code's atomics are at least; each checks the address as [`GuestPtr::read`] does
/// (not in the null page, aligned, inside the window), and every write marks its pages, so a word on a page the GPU
/// maps is captured with its value. A failed exchange writes nothing and marks nothing.
macro_rules! guest_atomics {
    ($($t:ty => $atomic:ty),* $(,)?) => {$(
        impl GuestPtr<$t> {
            /// The atomic word's host form, after the address checks.
            fn atomic(self) -> Result<&'static $atomic, GuestError> {
                let p = checked(self.addr, size_of::<$t>() as u64, align_of::<$t>())?;
                // SAFETY: checked() returned a host pointer to size_of mapped bytes, aligned for the type (and so for
                // its atomic, which has the same size and alignment). The guest window never moves and outlives every
                // caller, so the reference lives as long as the program. Other threads use the word at the same time:
                // the guest's exclusive and atomic instructions, and its plain aligned loads and stores, which the
                // hardware keeps single-copy atomic beside these.
                Ok(unsafe { <$atomic>::from_ptr(p.as_ptr().cast::<$t>()) })
            }

            /// Marks the word's pages after a write.
            fn written(self) {
                host_sys::mem::mark(self.addr, size_of::<$t>() as u64);
            }

            /// The value now, read atomically.
            pub fn load_atomic(self) -> Result<$t, GuestError> {
                Ok(self.atomic()?.load(SeqCst))
            }

            /// Writes `value` atomically, and marks its pages.
            pub fn store_atomic(self, value: $t) -> Result<(), GuestError> {
                self.atomic()?.store(value, SeqCst);
                self.written();
                Ok(())
            }

            /// Writes `value` atomically, and marks its pages: the value before.
            pub fn swap(self, value: $t) -> Result<$t, GuestError> {
                let before = self.atomic()?.swap(value, SeqCst);
                self.written();
                Ok(before)
            }

            /// Writes `new` when the value is `current`, atomically: `Ok(Ok(current))` when it did (its pages marked),
            /// `Ok(Err(now))` with the value found when it did not.
            pub fn compare_exchange(self, current: $t, new: $t) -> Result<Result<$t, $t>, GuestError> {
                let r = self.atomic()?.compare_exchange(current, new, SeqCst, SeqCst);
                if r.is_ok() {
                    self.written();
                }
                Ok(r)
            }

            /// Adds `v` atomically (wrapping), and marks its pages: the value before.
            pub fn fetch_add(self, v: $t) -> Result<$t, GuestError> {
                let before = self.atomic()?.fetch_add(v, SeqCst);
                self.written();
                Ok(before)
            }

            /// Subtracts `v` atomically (wrapping), and marks its pages: the value before.
            pub fn fetch_sub(self, v: $t) -> Result<$t, GuestError> {
                let before = self.atomic()?.fetch_sub(v, SeqCst);
                self.written();
                Ok(before)
            }

            /// ORs `bits` into the value atomically, and marks its pages: the value before.
            pub fn fetch_or(self, bits: $t) -> Result<$t, GuestError> {
                let before = self.atomic()?.fetch_or(bits, SeqCst);
                self.written();
                Ok(before)
            }

            /// ANDs `bits` into the value atomically, and marks its pages: the value before.
            pub fn fetch_and(self, bits: $t) -> Result<$t, GuestError> {
                let before = self.atomic()?.fetch_and(bits, SeqCst);
                self.written();
                Ok(before)
            }
        }
    )*};
}
guest_atomics!(
    u8 => core::sync::atomic::AtomicU8,
    u16 => core::sync::atomic::AtomicU16,
    u32 => core::sync::atomic::AtomicU32,
    u64 => core::sync::atomic::AtomicU64,
);

/// Sleeping on a 32-bit guest word until another thread changes it, as the SDK's waits do (`WaitOnAddress` on the
/// host: `hos_guest_wait32`, `hos_guest_wake32`).
impl GuestPtr<u32> {
    /// Sleeps while the word holds `expected`, at most `ms` milliseconds (`None`: no limit): `Ok(true)` when woken or
    /// the word changed, `Ok(false)` when the time ran out (or the system has no such wait). A wake may be spurious:
    /// read the word again. The address is checked first, as [`GuestPtr::load_atomic`]'s.
    pub fn wait(self, expected: u32, ms: Option<u32>) -> Result<bool, GuestError> {
        self.atomic()?;
        Ok(host_sys::mem::wait32(self.addr, expected, ms))
    }

    /// Wakes one thread sleeping on the word ([`GuestPtr::wait`]).
    pub fn wake_one(self) -> Result<(), GuestError> {
        self.atomic()?;
        host_sys::mem::wake32(self.addr, false);
        Ok(())
    }

    /// Wakes every thread sleeping on the word.
    pub fn wake_all(self) -> Result<(), GuestError> {
        self.atomic()?;
        host_sys::mem::wake32(self.addr, true);
        Ok(())
    }
}

impl<T: 'static> GuestPtr<GuestPtr<T>> {
    /// The pointer stored at the address, followed: `None` when it is null.
    pub fn read_non_null(self) -> Result<Option<GuestPtr<T>>, GuestError> {
        Ok(self.read()?.non_null())
    }
}

impl<T> Clone for GuestPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for GuestPtr<T> {}
impl<T> PartialEq for GuestPtr<T> {
    fn eq(&self, other: &Self) -> bool {
        self.addr == other.addr
    }
}
impl<T> Eq for GuestPtr<T> {}
impl<T> Hash for GuestPtr<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.addr.hash(state);
    }
}
impl<T> fmt::Debug for GuestPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GuestPtr({:#x})", self.addr)
    }
}
impl<T> Default for GuestPtr<T> {
    fn default() -> Self {
        Self::NULL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const BASE: u64 = 0x8000_0000;

    fn setup() {
        fake::reset();
        fake::map(BASE, 0x100);
    }

    #[test]
    fn reads_what_was_written_and_marks_it() {
        setup();
        let p = GuestPtr::<u32>::new(BASE + 0x10);
        p.write(0xdead_beef).unwrap();
        assert_eq!(p.read(), Ok(0xdead_beef));
        assert_eq!(fake::marks(), [(BASE + 0x10, 4)]);
        assert_eq!(fake::read(BASE + 0x10, 4), 0xdead_beefu32.to_le_bytes());
    }

    #[test]
    fn refuses_null_misaligned_and_unmapped() {
        setup();
        assert_eq!(GuestPtr::<u64>::new(0).read(), Err(GuestError::Null { addr: 0 }));
        assert_eq!(GuestPtr::<u64>::new(0x18).read(), Err(GuestError::Null { addr: 0x18 }), "a field of null");
        assert_eq!(GuestPtr::<u64>::new(BASE + 4).read(), Err(GuestError::Misaligned { addr: BASE + 4, align: 8 }));
        assert_eq!(
            GuestPtr::<u64>::new(BASE + 0xfc).read(),
            Err(GuestError::Misaligned { addr: BASE + 0xfc, align: 8 })
        );
        assert_eq!(GuestPtr::<u64>::new(BASE + 0x100).read(), Err(GuestError::Unmapped { addr: BASE + 0x100, len: 8 }));
        assert!(GuestPtr::<u32>::new(BASE + 0xfc).read().is_ok(), "the last word");
        assert!(fake::marks().is_empty(), "a refused write marks nothing");
    }

    #[test]
    fn atomics_read_swap_and_or_with_marks() {
        setup();
        let w = GuestPtr::<u32>::new(BASE + 0x20);
        w.store_atomic(5).unwrap();
        assert_eq!(w.load_atomic(), Ok(5));
        assert_eq!(w.compare_exchange(4, 9), Ok(Err(5)), "a stale value: nothing written");
        assert_eq!(w.compare_exchange(5, 9), Ok(Ok(5)));
        assert_eq!(w.fetch_or(0x10), Ok(9));
        assert_eq!(w.load_atomic(), Ok(0x19));
        assert_eq!(
            fake::marks(),
            [(BASE + 0x20, 4), (BASE + 0x20, 4), (BASE + 0x20, 4)],
            "the three writes, not the miss"
        );
        let b = GuestPtr::<u8>::new(BASE + 0x23);
        assert_eq!(b.load_atomic(), Ok(0));
        b.store_atomic(1).unwrap();
        assert_eq!(fake::read(BASE + 0x20, 4), [0x19, 0, 0, 1]);
        assert_eq!(
            GuestPtr::<u32>::new(BASE + 2).load_atomic(),
            Err(GuestError::Misaligned { addr: BASE + 2, align: 4 })
        );
        assert!(GuestPtr::<u32>::new(0x40).fetch_or(1).is_err());
    }

    #[test]
    fn every_atomic_write_marks_and_a_failed_exchange_does_not() {
        setup();
        let w = GuestPtr::<u32>::new(BASE + 0x30);
        w.store_atomic(5).unwrap();
        assert_eq!(w.swap(7), Ok(5));
        assert_eq!(w.fetch_add(3), Ok(7));
        assert_eq!(w.fetch_sub(1), Ok(10));
        assert_eq!(w.fetch_and(0x8), Ok(9));
        assert_eq!(w.compare_exchange(1, 2), Ok(Err(8)));
        assert_eq!(w.load_atomic(), Ok(8));
        assert_eq!(fake::marks(), [(BASE + 0x30, 4); 5], "store, swap, add, sub, and: a mark each; the miss none");
        let d = GuestPtr::<u64>::new(BASE + 0x38);
        assert_eq!(d.fetch_sub(1), Ok(0));
        assert_eq!(d.load_atomic(), Ok(u64::MAX), "wrapping");
    }

    #[test]
    fn a_wait_on_a_word_is_checked_and_reaches_the_host() {
        setup();
        let w = GuestPtr::<u32>::new(BASE + 0x40);
        w.store_atomic(3).unwrap();
        assert_eq!(w.wait(2, Some(1)), Ok(true), "not what was expected: at once");
        assert_eq!(w.wait(3, Some(1)), Ok(false), "no one moves it: the time runs out");
        assert_eq!(
            GuestPtr::<u32>::new(BASE + 0x42).wait(0, None),
            Err(GuestError::Misaligned { addr: BASE + 0x42, align: 4 })
        );
        assert!(GuestPtr::<u32>::new(0x40).wake_all().is_err(), "the null page");
        w.wake_one().unwrap();
        w.wake_all().unwrap();
        assert_eq!(fake::wakes(), [(BASE + 0x40, false), (BASE + 0x40, true)]);
    }

    #[test]
    fn follows_a_pointer_and_its_fields() {
        setup();
        fake::write_u64(BASE, BASE + 0x40);
        fake::write_u32(BASE + 0x48, 7);
        let holder = GuestPtr::<GuestPtr<[u32; 4]>>::new(BASE);
        let obj = holder.read_non_null().unwrap().unwrap();
        assert_eq!(obj.field::<u32>(8).read(), Ok(7));
        assert_eq!(GuestPtr::<GuestPtr<u8>>::new(BASE + 0x80).read_non_null(), Ok(None));
        assert_eq!(GuestPtr::<u32>::new(BASE + 0x40).index(2).addr(), BASE + 0x48);
    }
}
