//! Lending a borrow to code the interpreter calls back: the API's services and the main thread's token reach a mod's
//! native functions (QuickJS calls them with only its context) for the length of one host call, and no longer.
//!
//! [`LentRef::lend`] keeps a `&T` for the length of a closure; inside it, [`LentRef::with`] hands it out, as often and
//! as nested as the code asks (shared borrows may alias). A lend puts back what was lent before when it ends, so lends
//! nest. Only shared borrows are lent: the services keep their state behind interior mutability (`&self` throughout),
//! so a script's call into the API from a callback the API is calling now aliases nothing mutable.

use std::cell::Cell;
use std::ptr::NonNull;

/// A `&T` lent for the length of a call.
pub(crate) struct LentRef<T: ?Sized + 'static> {
    ptr: Cell<Option<NonNull<T>>>,
}

impl<T: ?Sized + 'static> Default for LentRef<T> {
    fn default() -> Self {
        Self { ptr: Cell::new(None) }
    }
}

impl<T: ?Sized + 'static> LentRef<T> {
    /// `t` lent while `f` runs.
    pub fn lend<R>(&self, t: &T, f: impl FnOnce() -> R) -> R {
        // (the pointer lives in the cell only while `f` runs: it is put back to what it was before `f` returns, and a
        // panic aborts the game, so no unwind skips that; `t` stays borrowed by this frame meanwhile)
        let before = self.ptr.replace(Some(NonNull::from(t)));
        let r = f();
        self.ptr.set(before);
        r
    }

    /// The lent borrow for the length of `f`, if any.
    pub fn with<R>(&self, f: impl FnOnce(Option<&T>) -> R) -> R {
        match self.ptr.get() {
            // SAFETY: lent by `lend` for at least as long as this call (put back before `lend` returns, and `lend`
            // holds the `&T` it was given until then); only shared borrows are made of it, which may alias.
            Some(p) => f(Some(unsafe { p.as_ref() })),
            None => f(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_lend_ends_with_its_call() {
        let lent: LentRef<u32> = LentRef::default();
        let x = 5;
        lent.lend(&x, || lent.with(|v| assert_eq!(v, Some(&5))));
        lent.with(|v| assert!(v.is_none()));
    }

    #[test]
    fn a_lend_is_reached_again_from_inside_its_own_use() {
        // (what a callback the API calls now does: it calls the API again while the outer call holds the services)
        let lent: LentRef<std::cell::RefCell<Vec<i32>>> = LentRef::default();
        let v = std::cell::RefCell::new(vec![1]);
        lent.lend(&v, || {
            lent.with(|outer| {
                let outer = outer.expect("lent");
                outer.borrow_mut().push(2);
                lent.with(|inner| inner.expect("lent again").borrow_mut().push(3));
                outer.borrow_mut().push(4);
            });
        });
        assert_eq!(v.into_inner(), [1, 2, 3, 4]);
    }

    #[test]
    fn lends_nest_and_put_back_the_outer_one() {
        let lent: LentRef<dyn Fn() -> i32> = LentRef::default();
        let one = || 1;
        let two = || 2;
        lent.lend(&one, || {
            lent.lend(&two, || assert_eq!(lent.with(|f| f.map(|f| f())), Some(2)));
            assert_eq!(lent.with(|f| f.map(|f| f())), Some(1));
        });
    }
}
