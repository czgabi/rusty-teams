//! Waits between failed starts of live updates: doubling from a base up to a cap, with jitter so
//! several sockets that failed together do not retry in step.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

/// The wait after `failures` failed starts in a row: `base`, then doubled each time, at most `cap`.
pub(crate) fn doubling(base: Duration, cap: Duration, failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    base.saturating_mul(1u32 << doublings).min(cap)
}

/// `wait` moved by up to a tenth either way.
pub(crate) fn jittered(wait: Duration) -> Duration {
    let unit = RandomState::new().build_hasher().finish() as f64 / u64::MAX as f64;
    wait.mul_f64(0.9 + 0.2 * unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_up_to_the_cap() {
        let base = Duration::from_secs(15);
        let cap = Duration::from_secs(300);
        let waits: Vec<u64> = (1..=8)
            .map(|failures| doubling(base, cap, failures).as_secs())
            .collect();
        assert_eq!(waits, [15, 30, 60, 120, 240, 300, 300, 300]);
        assert_eq!(doubling(base, cap, 0), base);
        assert_eq!(doubling(base, cap, u32::MAX), cap);
    }

    #[test]
    fn jitter_stays_within_a_tenth() {
        let wait = Duration::from_secs(100);
        for _ in 0..200 {
            let moved = jittered(wait);
            assert!(
                (Duration::from_secs(90)..=Duration::from_secs(110)).contains(&moved),
                "{moved:?}"
            );
        }
    }
}
