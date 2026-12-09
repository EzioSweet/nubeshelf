//! A monotonically increasing request sequence, shared by clone.
//!
//! The guard against out-of-order answers: every `refresh_config` bumps the
//! sequence before it asks, and only the reply whose sequence is still current
//! may write state. A slow earlier reply therefore cannot overwrite a faster
//! later one. Clones share one cell, so the identity of the cell is also the
//! identity of the store that owns it (see `SiteStore`'s `PartialEq`).

use std::cell::Cell;
use std::rc::Rc;

/// One sequence per store; clones share the cell.
#[derive(Clone, Default)]
pub struct RequestSeq(Rc<Cell<u64>>);

impl RequestSeq {
    /// The next sequence number. Starts at 1, so `0` is never current.
    pub fn next(&self) -> u64 {
        let next = self.0.get().wrapping_add(1);
        self.0.set(next);
        next
    }

    /// Whether `seq` is still the latest issued sequence.
    pub fn is_current(&self, seq: u64) -> bool {
        self.0.get() == seq
    }

    /// Whether both handles point at the same cell — i.e. belong to the same
    /// store. This is the identity `SiteStore`'s `PartialEq` compares.
    pub(crate) fn same(&self, other: &RequestSeq) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_sequence_is_current() {
        // Brief-verbatim case.
        let seq = RequestSeq::default();
        let first = seq.next();
        let second = seq.next();
        assert!(!seq.is_current(first));
        assert!(seq.is_current(second));
    }

    #[test]
    fn clones_share_the_sequence_and_identity() {
        let seq = RequestSeq::default();
        let clone = seq.clone();
        let issued = clone.next();
        assert!(seq.is_current(issued));
        assert!(seq.same(&clone));
        assert!(!seq.same(&RequestSeq::default()));
    }
}
