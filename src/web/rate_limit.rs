//! In-process sliding-window rate limiting for the authentication endpoints.
//!
//! One instance lives in `AppState` and is shared by every worker thread, so the counters are
//! per-process: a restart forgets them, which is acceptable because the window is five minutes.
//! Scopes are caller-chosen strings — a connecting IP, and the fixed `global` scope — so the map is
//! keyed on data an unauthenticated caller controls and is therefore capped (see `MAX_SCOPES`).
//!
//! Call pattern for the handlers (Tasks 3–5), for every gated attempt:
//! 1. `allow_attempt(ip, now)` — a `false` answers 429 without checking the credential.
//! 2. On a rejected credential, `record_failure(ip, now)` **and** `record_failure(GLOBAL_SCOPE, now)`.
//! 3. On success, `record_success(ip)` (and `record_success(GLOBAL_SCOPE)` where the whole instance
//!    should recover, e.g. an admin login).
//!
//! The global scope is recorded explicitly rather than folded into `record_failure`, so a handler
//! that gates on something other than an IP cannot double-count it by accident.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// Failures remembered per scope inside the window.
const PER_SCOPE_LIMIT: usize = 5;
/// Failures remembered for the `global` scope inside the window.
const GLOBAL_LIMIT: usize = 30;
/// The window every limit is measured over.
pub const WINDOW_SECS: i64 = 300;
/// The window the `global` scope is measured over; the same as the per-scope one by design.
pub const GLOBAL_WINDOW_SECS: i64 = WINDOW_SECS;
/// The scope every authentication failure also counts against, so a distributed caller cannot
/// exceed the per-IP limit by spreading attempts across many addresses.
pub const GLOBAL_SCOPE: &str = "global";
/// Hard cap on distinct scopes. Once pruning expired entries does not free room, the limiter drops
/// its records and refuses the attempt instead of growing: unbounded memory from anonymous IPs is
/// the failure this bounds, at the cost of resetting counters (see `allow_attempt`).
pub const MAX_SCOPES: usize = 1024;

pub struct RateLimiter {
    /// scope -> failure timestamps (unix seconds), oldest first.
    failures: Mutex<HashMap<String, Vec<i64>>>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Whether an attempt in `scope` at `now` is allowed, i.e. neither `scope` nor the global scope
    /// has reached its failure limit inside the window.
    ///
    /// Callers must ask before doing the work, and call `record_failure` only for a rejected
    /// attempt; a successful authentication calls `record_success`.
    pub fn allow_attempt(&self, scope: &str, now: i64) -> bool {
        let mut failures = self.lock();
        prune(&mut failures, now);
        if !failures.contains_key(scope) && failures.len() >= MAX_SCOPES {
            // Full of in-window scopes. Refuse this attempt and drop the records rather than grow
            // without bound: the map is keyed on caller-chosen names, so growth is attacker-chosen.
            // Reaching this takes `MAX_SCOPES` distinct source addresses, each of which had to
            // complete a TCP handshake — far more than the casual scanner the cap is here for.
            failures.clear();
            return false;
        }
        if count(&failures, GLOBAL_SCOPE, now) >= GLOBAL_LIMIT {
            return false;
        }
        scope == GLOBAL_SCOPE || count(&failures, scope, now) < limit_for(scope)
    }

    /// Records a rejected attempt in `scope` at `now`. Callers that also police the global budget
    /// record `GLOBAL_SCOPE` separately (see the module docs).
    pub fn record_failure(&self, scope: &str, now: i64) {
        let mut failures = self.lock();
        prune(&mut failures, now);
        if !failures.contains_key(scope) && failures.len() >= MAX_SCOPES {
            failures.clear();
        }
        let stamps = failures.entry(scope.to_string()).or_default();
        let limit = limit_for(scope);
        stamp(stamps, now, limit);
    }

    /// Clears the failures of `scope`, called when that scope authenticates successfully.
    pub fn record_success(&self, scope: &str) {
        self.lock().remove(scope);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Vec<i64>>> {
        self.failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    fn scope_count(&self) -> usize {
        self.lock().len()
    }

    #[cfg(test)]
    fn contains(&self, scope: &str) -> bool {
        self.lock().contains_key(scope)
    }

    #[cfg(test)]
    fn failure_count(&self, scope: &str) -> usize {
        self.lock().get(scope).map(Vec::len).unwrap_or(0)
    }
}

/// Drops every failure older than the window, and every scope left empty by that.
fn prune(failures: &mut HashMap<String, Vec<i64>>, now: i64) {
    failures.retain(|scope, stamps| {
        retain_within(stamps, now, window_for(scope));
        !stamps.is_empty()
    });
}

/// Failures of `scope` still inside its window.
fn count(failures: &HashMap<String, Vec<i64>>, scope: &str, now: i64) -> usize {
    let Some(stamps) = failures.get(scope) else {
        return 0;
    };
    let window = window_for(scope);
    stamps
        .iter()
        .filter(|&&at| !expired(at, now, window))
        .count()
}

fn stamp(stamps: &mut Vec<i64>, now: i64, limit: usize) {
    stamps.push(now);
    // Keep only the newest failures that can still be counted against this scope's limit, so a
    // per-IP record never holds more than `PER_SCOPE_LIMIT` timestamps.
    if stamps.len() > limit {
        let excess = stamps.len() - limit;
        stamps.drain(..excess);
    }
}

fn retain_within(stamps: &mut Vec<i64>, now: i64, window: i64) {
    stamps.retain(|&at| !expired(at, now, window));
}

fn limit_for(scope: &str) -> usize {
    if scope == GLOBAL_SCOPE {
        GLOBAL_LIMIT
    } else {
        PER_SCOPE_LIMIT
    }
}

fn window_for(scope: &str) -> i64 {
    if scope == GLOBAL_SCOPE {
        GLOBAL_WINDOW_SECS
    } else {
        WINDOW_SECS
    }
}

/// A failure stops counting exactly `window` seconds after it happened.
fn expired(at: i64, now: i64, window: i64) -> bool {
    at + window <= now
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distinct scope names, so a test never collides with another scope by accident.
    fn scope(name: usize) -> String {
        format!("ip-{name}")
    }

    #[test]
    fn allows_five_failures_then_blocks_the_sixth_attempt() {
        let limiter = RateLimiter::new();
        for i in 1..=5 {
            assert!(limiter.allow_attempt("ip", 0), "attempt {i}");
            limiter.record_failure("ip", i);
        }
        assert!(!limiter.allow_attempt("ip", 5));
        // Still blocked for the whole window, and a success clears it.
        assert!(!limiter.allow_attempt("ip", WINDOW_SECS - 1));
        limiter.record_success("ip");
        assert!(limiter.allow_attempt("ip", WINDOW_SECS - 1));
    }

    #[test]
    fn failures_stop_counting_after_the_window() {
        let limiter = RateLimiter::new();
        for i in 0..5 {
            limiter.record_failure("ip", i);
        }
        assert!(!limiter.allow_attempt("ip", 4));
        // Exactly `WINDOW_SECS` after the first failure, that one no longer counts, so four remain
        // and the attempt is allowed again.
        assert!(limiter.allow_attempt("ip", WINDOW_SECS));
        // Five failures inside a fresh window block again, even though the old ones are gone.
        let t = WINDOW_SECS + 1;
        for _ in 0..5 {
            assert!(limiter.allow_attempt("other", t));
            limiter.record_failure("other", t);
        }
        assert!(!limiter.allow_attempt("other", t));
    }

    #[test]
    fn record_success_clears_only_that_scope() {
        let limiter = RateLimiter::new();
        limiter.record_failure("ip-a", 0);
        limiter.record_failure("ip-b", 0);
        limiter.record_success("ip-a");
        assert!(!limiter.contains("ip-a"));
        assert!(limiter.contains("ip-b"));
    }

    #[test]
    fn scopes_do_not_leak_into_each_other() {
        let limiter = RateLimiter::new();
        for i in 0..5 {
            limiter.record_failure(&scope(1), i);
        }
        assert!(!limiter.allow_attempt(&scope(1), 5));
        assert!(limiter.allow_attempt(&scope(2), 5));
    }

    #[test]
    fn global_scope_blocks_every_ip_after_thirty_failures() {
        let limiter = RateLimiter::new();
        for i in 0..GLOBAL_LIMIT as i64 {
            assert!(limiter.allow_attempt(GLOBAL_SCOPE, i));
            limiter.record_failure(GLOBAL_SCOPE, i);
        }
        assert!(!limiter.allow_attempt(GLOBAL_SCOPE, GLOBAL_LIMIT as i64 - 1));
        // An IP with no failures of its own is still refused while the global window is full.
        assert!(!limiter.allow_attempt(&scope(7), GLOBAL_LIMIT as i64 - 1));
        assert!(!limiter.allow_attempt("another", GLOBAL_LIMIT as i64 - 1));
        // Once every global failure has aged out of the window, that IP is judged on its own record
        // again (the newest was stamped at GLOBAL_LIMIT - 1).
        let after_window = GLOBAL_WINDOW_SECS + GLOBAL_LIMIT as i64;
        assert!(limiter.allow_attempt(&scope(7), after_window));
    }

    #[test]
    fn global_scope_recovers_on_success() {
        let limiter = RateLimiter::new();
        for i in 0..GLOBAL_LIMIT as i64 {
            limiter.record_failure(GLOBAL_SCOPE, i);
        }
        assert!(!limiter.allow_attempt(&scope(8), GLOBAL_LIMIT as i64 - 1));
        limiter.record_success(GLOBAL_SCOPE);
        assert!(limiter.allow_attempt(&scope(8), GLOBAL_LIMIT as i64 - 1));
    }

    #[test]
    fn a_per_ip_failure_does_not_by_itself_fill_the_global_scope() {
        // Documented contract, not an accident: handlers record the global scope explicitly (see the
        // module docs). Folding it into `record_failure` would double-count it wherever a handler
        // already did, tripping the global cap at half its documented size.
        let limiter = RateLimiter::new();
        for i in 0..GLOBAL_LIMIT as i64 {
            limiter.record_failure(&scope(i as usize), i);
        }
        assert!(limiter.allow_attempt(&scope(99), GLOBAL_LIMIT as i64 - 1));
    }

    #[test]
    fn the_map_stays_bounded_and_refuses_when_full() {
        let limiter = RateLimiter::new();
        let t0 = 10_000;
        // Two rounds: fill past the cap, get refused, and fill again. The bound has to hold every
        // time the map refills, not only the first time.
        for round in 0..2 {
            let base = t0 + round * 10;
            let mut refused = 0;
            for i in 0..MAX_SCOPES + 8 {
                if limiter.allow_attempt(&scope(i), base) {
                    limiter.record_failure(&scope(i), base);
                } else {
                    refused += 1;
                    limiter.record_failure(&scope(i), base);
                }
                assert!(
                    limiter.scope_count() <= MAX_SCOPES,
                    "round {round} scope {i}"
                );
            }
            // Nothing expired, so the cap was hit and the overflow attempts were refused rather than
            // silently allowed.
            assert!(refused > 0, "round {round}: overflow was allowed through");
        }

        // The cap is a memory bound, not a permanent lockout: once the recorded failures have aged
        // out, ordinary traffic is judged on its own record again.
        let later = t0 + 10 + WINDOW_SECS;
        assert!(limiter.allow_attempt("fresh", later));
        limiter.record_failure("fresh", later);
        assert!(limiter.allow_attempt("fresh-2", later));
        assert!(limiter.scope_count() <= MAX_SCOPES);
    }

    #[test]
    fn a_scope_never_stores_more_failures_than_its_own_limit() {
        let limiter = RateLimiter::new();
        // A caller who keeps failing on one IP cannot grow that record past the per-scope limit.
        for i in 0..60 {
            limiter.record_failure("ip", i);
        }
        assert_eq!(limiter.failure_count("ip"), PER_SCOPE_LIMIT);
        for i in 0..60 {
            limiter.record_failure(GLOBAL_SCOPE, i);
        }
        assert_eq!(limiter.failure_count(GLOBAL_SCOPE), GLOBAL_LIMIT);
        // And the newest failures are the ones kept, so the window still closes: at 305 only the
        // five newest (55..59) are inside the window, and five is the limit.
        assert!(!limiter.allow_attempt("ip", 305));
        assert!(limiter.allow_attempt("ip", 359));
    }

    #[test]
    fn expired_scopes_are_pruned_so_the_map_does_not_accumulate() {
        let limiter = RateLimiter::new();
        for i in 0..50usize {
            limiter.record_failure(&scope(i), i as i64);
        }
        assert_eq!(limiter.scope_count(), 50);
        // A later query at any scope prunes the whole map, not just the scope asked about.
        assert!(limiter.allow_attempt("late", WINDOW_SECS * 2));
        assert_eq!(limiter.scope_count(), 0);
    }
}
