use std::fmt;

use serde::{Deserialize, Serialize};

/// Hybrid Logical Clock timestamp providing total deterministic ordering across peers.
///
/// Ordered lexicographically by `(physical_ms, logical, node_id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc {
    /// Physical wall-clock component in milliseconds since the Unix epoch.
    pub physical_ms: u64,
    /// Monotonic logical counter for sub-millisecond or clock-skewed causality.
    pub logical: u32,
    /// Deterministic 64-bit node identifier prefix for tie-breaking concurrent events.
    pub node_id: u64,
}

impl Hlc {
    /// The minimum sentinel HLC value (`0/0/0`), representing no recorded event yet.
    pub const ZERO: Self = Self {
        physical_ms: 0,
        logical: 0,
        node_id: 0,
    };

    /// Constructs a new `Hlc`.
    #[must_use]
    pub const fn new(physical_ms: u64, logical: u32, node_id: u64) -> Self {
        Self {
            physical_ms,
            logical,
            node_id,
        }
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{:016x}",
            self.physical_ms, self.logical, self.node_id
        )
    }
}

/// Stateful monotonic Hybrid Logical Clock generator for a local node.
#[derive(Debug, Clone)]
pub struct HlcClock {
    last: Hlc,
    node_id: u64,
}

impl HlcClock {
    /// Creates a new `HlcClock` bound to a node prefix.
    #[must_use]
    pub const fn new(node_id: u64) -> Self {
        Self {
            last: Hlc::new(0, 0, node_id),
            node_id,
        }
    }

    /// Restores an `HlcClock` from a previously persisted highest HLC.
    #[must_use]
    pub const fn from_persisted(node_id: u64, last: Hlc) -> Self {
        Self { last, node_id }
    }

    /// Returns the last generated or observed HLC.
    #[must_use]
    pub const fn last(&self) -> Hlc {
        self.last
    }

    /// Advances the clock for a local write using the current wall-clock time in ms.
    ///
    /// Guarantees strict monotonicity (`next > previous`) even if the system wall
    /// clock steps backward.
    pub fn tick(&mut self, now_ms: u64) -> Hlc {
        let next = if now_ms > self.last.physical_ms {
            Hlc::new(now_ms, 0, self.node_id)
        } else {
            Hlc::new(
                self.last.physical_ms,
                self.last.logical.saturating_add(1),
                self.node_id,
            )
        };
        self.last = next;
        next
    }

    /// Merges a received remote `Hlc` into this clock using current local wall time in ms.
    ///
    /// Guarantees the returned HLC is strictly greater than both the local previous
    /// HLC and `remote`.
    pub fn receive(&mut self, now_ms: u64, remote: Hlc) -> Hlc {
        let max_phys = now_ms.max(self.last.physical_ms).max(remote.physical_ms);
        let logical = if max_phys == self.last.physical_ms && max_phys == remote.physical_ms {
            self.last.logical.max(remote.logical).saturating_add(1)
        } else if max_phys == self.last.physical_ms {
            self.last.logical.saturating_add(1)
        } else if max_phys == remote.physical_ms {
            remote.logical.saturating_add(1)
        } else {
            0
        };
        let next = Hlc::new(max_phys, logical, self.node_id);
        self.last = next;
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_stays_monotonic_when_wall_clock_regresses() {
        let mut clock = HlcClock::new(42);
        let t1 = clock.tick(1_000);
        let t2 = clock.tick(1_000);
        let t3 = clock.tick(900);
        let t4 = clock.tick(1_005);

        assert!(t1 < t2);
        assert!(t2 < t3);
        assert!(t3 < t4);
        assert_eq!(t3.physical_ms, 1_000);
        assert_eq!(t3.logical, 2);
        assert_eq!(t4.logical, 0);
    }

    #[test]
    fn receive_advances_past_future_remote_clock() {
        let mut clock = HlcClock::new(1);
        let local = clock.tick(1_000);
        let remote = Hlc::new(5_000, 7, 99);
        let merged = clock.receive(1_001, remote);

        assert!(merged > local);
        assert!(merged > remote);
        assert_eq!(merged.physical_ms, 5_000);
        assert_eq!(merged.logical, 8);
        assert_eq!(merged.node_id, 1);
    }
}
