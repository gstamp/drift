//! Identifiers issued by the state that owns them (P3.7).
//!
//! An [`IdGen`] lives in the owner (the app, a hub, a panel set) and is passed
//! to whatever issues IDs from it. A process-wide counter would hand out one
//! sequence to every window and test, and would not say who owns the IDs.

use std::marker::PhantomData;

/// Hands out `T`s in increasing order, starting at 0. `T` is a newtype over
/// `u64`, so one owner's IDs cannot be mixed up with another kind's. Starting
/// at 0 keeps the first panel at 0, as it was before IDs were owned.
#[derive(Debug)]
pub struct IdGen<T> {
    next: u64,
    _issued: PhantomData<fn() -> T>,
}

impl<T> Default for IdGen<T> {
    fn default() -> Self {
        Self {
            next: 0,
            _issued: PhantomData,
        }
    }
}

impl<T: From<u64>> IdGen<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next ID. Wraps only after 2^64 calls.
    pub fn issue(&mut self) -> T {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        T::from(id)
    }

    /// The ID the next `issue` will return, without issuing it.
    pub fn peek(&self) -> T {
        T::from(self.next)
    }

    /// Keeps `issue` from returning `used` or any lower ID. For IDs that were
    /// chosen by a planner from a snapshot rather than issued here.
    pub fn skip_past(&mut self, used: u64) {
        self.next = self.next.max(used.wrapping_add(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct Thing(u64);

    impl From<u64> for Thing {
        fn from(id: u64) -> Self {
            Self(id)
        }
    }

    #[test]
    fn ids_count_up_from_zero_per_generator() {
        let mut first = IdGen::<Thing>::new();
        let mut second = IdGen::<Thing>::new();
        assert_eq!(first.issue(), Thing(0));
        assert_eq!(first.issue(), Thing(1));
        assert_eq!(second.issue(), Thing(0));
    }
}
