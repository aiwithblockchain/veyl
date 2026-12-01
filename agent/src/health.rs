//! In-memory error table for `get_status` (see `agent/docs/agent-health.md`).
//!
//! One fixed set of keys, one entry per key, process-local and never persisted.
//! The key is an enum on purpose: it is the only thing that keeps the table
//! bounded, since no caller can invent a new key at runtime.
//!
//! The table is cleared by a restart, which is why `get_status` also reports
//! `uptime_secs` — an empty table means "nothing since this process started",
//! not "always healthy".

use std::collections::HashMap;
use std::sync::Mutex;

use crate::logging::{redact_sensitive, truncate};

/// Cap for a stored error line; the ops platform only needs the reason, not a
/// history. Same 300-char limit the control plane applies to `last_error`.
const MAX_ERROR_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HealthKey {
    /// A window where the nft counter could not be read.
    NftRead,
    /// A traffic report the control plane rejected or never received.
    Report,
    /// The metering state file could not be read (permissions, IO). It may be
    /// perfectly good, so the meter neither overwrites nor replaces it.
    StateRead,
    /// `state.json` (identity: server id, token, leaf fingerprint) could not be
    /// read. Startup waits on this file, so a failure here blocks the node.
    IdentityRead,
    /// `state.json` could not be written. The run continues on memory, but a
    /// restart loses the identity and may have to re-enroll.
    IdentityWrite,
    /// An enrollment request to the control plane failed (agent.rs). `count` is
    /// the number of failed requests since the last success, including the
    /// quick retries inside one round.
    Enroll,
    /// `jtis.json` (the consumed business-ticket replay set) could not be
    /// loaded: the file is corrupt or unreadable. The set starts empty, so the
    /// 60-second replay window reopens silently unless this row shows it.
    JtiRead,
    /// `jtis.json` could not be written. After a restart the old tickets could
    /// be replayed.
    JtiWrite,
    /// The metering state file could not be written (disk full, permissions).
    /// The meter keeps running on memory, so without this the table stays green
    /// while a restart loses up to `save_secs` of traffic.
    StateWrite,
    /// A report the control plane acknowledged but did not bill (`deduped`):
    /// its `last_seq` was already at least ours. Kept apart from `Report` —
    /// "not delivered" and "delivered, not billed" are different incidents.
    TrafficDeduped,
    /// The control plane did not accept the node's `server_token` (HTTP 401).
    /// The node still serves users but is no longer metering, which the report
    /// row's raw body does not make obvious.
    AgentAuth,
    /// Applying the desired sing-box config (rotation.rs) did not take: the
    /// config check, restart, or liveness probe failed.
    SingboxApply,
    /// A log file write failed, or rotation could not move the old file out of
    /// the way (logging.rs).
    Logging,
    /// Fetching the desired state from the control plane failed (all retries
    /// exhausted or a terminal 409). The node keeps serving what it has, so
    /// without this row the table stays green while the node runs stale.
    Desired,
    /// A credential rotation failed as a whole (apply/verify or the control
    /// plane's acknowledgement). A busy engine is a tool-level refusal, not a
    /// rotation failure, and is not recorded here.
    Rotate,
}

impl HealthKey {
    /// Every key this table can hold, wired or not. Kept as the checklist for
    /// when a module gets connected.
    pub const ALL: [HealthKey; 15] = [
        Self::NftRead,
        Self::Report,
        Self::StateRead,
        Self::StateWrite,
        Self::IdentityRead,
        Self::IdentityWrite,
        Self::Enroll,
        Self::JtiRead,
        Self::JtiWrite,
        Self::TrafficDeduped,
        Self::AgentAuth,
        Self::SingboxApply,
        Self::Logging,
        Self::Desired,
        Self::Rotate,
    ];

    /// Only keys that actually have a recorder. A key that is declared but not
    /// wired must be absent from the report, never a zeroed entry: "not
    /// measured" and "measured, no failures" are different answers, and a
    /// zeroed entry would draw a false green light.
    pub const WIRED: &'static [HealthKey] = &[
        Self::NftRead,
        Self::Report,
        Self::StateRead,
        Self::StateWrite,
        Self::IdentityRead,
        Self::IdentityWrite,
        Self::Enroll,
        Self::JtiRead,
        Self::JtiWrite,
        Self::TrafficDeduped,
        Self::AgentAuth,
        Self::Logging,
        Self::SingboxApply,
        Self::Desired,
        Self::Rotate,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NftRead => "nft_read",
            Self::Report => "report",
            Self::StateRead => "state_read",
            Self::StateWrite => "state_write",
            Self::IdentityRead => "identity_read",
            Self::IdentityWrite => "identity_write",
            Self::Enroll => "enroll",
            Self::JtiRead => "jti_read",
            Self::JtiWrite => "jti_write",
            Self::TrafficDeduped => "traffic_deduped",
            Self::AgentAuth => "agent_auth",
            Self::SingboxApply => "singbox_apply",
            Self::Logging => "logging",
            Self::Desired => "desired",
            Self::Rotate => "rotate",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthEntry {
    /// Failures since the last success. A successful run clears it: a recovered
    /// module must not keep a red badge.
    pub count: u64,
    /// Unix seconds of the most recent failure; cleared by the next success.
    pub last_at: u64,
    pub last_error: String,
    /// Unix seconds of the most recent success, 0 when this process has not
    /// seen one. Kept across a `count` reset so "never ran" stays
    /// distinguishable from "ran fine".
    pub last_ok_at: u64,
    /// Failures since this process started, never cleared by a success: `count`
    /// answers "is it failing now", this answers "has it ever failed". Like the
    /// rest of the table it is process lifetime only and is not persisted.
    pub total: u64,
    /// Unix seconds of the most recent failure, kept across a success for the
    /// same reason as `total`.
    pub last_failure_at: u64,
}

#[derive(Debug, Default)]
pub struct Health {
    entries: Mutex<HashMap<HealthKey, HealthEntry>>,
}

impl Health {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one failure: bump the count, keep only the latest message.
    pub fn record(&self, key: HealthKey, now: u64, error: &str) {
        let message = truncate(&redact_sensitive(error), MAX_ERROR_CHARS);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries.entry(key).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.total = entry.total.saturating_add(1);
        entry.last_at = now;
        entry.last_failure_at = now;
        entry.last_error = message;
    }

    /// Move the failure clocks of an ongoing run without changing anything
    /// else. A run of failures records once (`count`) and keeps the first
    /// message; this is how "last failure" stays current for a dashboard
    /// without turning one incident into dozens of counted failures.
    pub fn touch_failure(&self, key: HealthKey, now: u64) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        // Never invent an entry: a touch without a preceding `record` would
        // show a red row with no reason on it.
        if let Some(entry) = entries.get_mut(&key) {
            entry.last_at = now;
            entry.last_failure_at = now;
        }
    }

    /// Record one success: clear the failure evidence and stamp the success.
    /// "Failure evidence" includes `last_at`, otherwise a dashboard that keys
    /// off it would keep showing red while `count` says zero.
    pub fn record_success(&self, key: HealthKey, now: u64) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries.entry(key).or_default();
        entry.count = 0;
        entry.last_at = 0;
        entry.last_error.clear();
        entry.last_ok_at = now;
    }

    /// Every **wired** key in a fixed order, with a zeroed entry for keys that
    /// have not failed. Unwired keys are absent on purpose: see `WIRED`.
    pub fn entries(&self) -> Vec<(HealthKey, HealthEntry)> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        HealthKey::WIRED
            .iter()
            .map(|key| (*key, entries.get(key).cloned().unwrap_or_default()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_keeps_only_its_latest_error_and_counts_every_one() {
        let health = Health::new();
        health.record(HealthKey::NftRead, 1_000, "first");
        health.record(HealthKey::NftRead, 1_030, "second");

        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::NftRead)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(entry.count, 2, "every failure is counted");
        assert_eq!(entry.last_at, 1_030, "the table is not a history");
        assert_eq!(entry.last_error, "second");
    }

    #[test]
    fn a_success_clears_the_failure_evidence_and_stamps_the_time() {
        let health = Health::new();
        health.record(HealthKey::NftRead, 1_000, "boom");
        health.record(HealthKey::NftRead, 1_030, "boom again");

        health.record_success(HealthKey::NftRead, 1_060);
        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::NftRead)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(entry.count, 0, "a recovered module must not stay red");
        assert_eq!(entry.last_at, 0, "no failure time is left to colour on");
        assert!(entry.last_error.is_empty());
        assert_eq!(entry.last_ok_at, 1_060);
        assert_eq!(entry.total, 2, "a success does not erase the history");
        assert_eq!(
            entry.last_failure_at, 1_030,
            "the last failure time survives a success"
        );

        // A later failure starts a fresh run, keeps the last success, and adds
        // to the process-wide total.
        health.record(HealthKey::NftRead, 1_100, "down again");
        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::NftRead)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(entry.count, 1);
        assert_eq!(entry.total, 3);
        assert_eq!(entry.last_failure_at, 1_100);
        assert_eq!(entry.last_ok_at, 1_060, "the last good run is still known");
    }

    #[test]
    fn only_wired_keys_are_reported() {
        let health = Health::new();
        let entries = health.entries();
        assert_eq!(
            entries.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            HealthKey::WIRED.to_vec(),
            "a wired key reports count 0; an unwired one must not appear at all"
        );
        assert!(entries.iter().all(|(_, entry)| entry.count == 0));
        assert!(
            entries
                .iter()
                .all(|(_, entry)| entry.total == 0 && entry.last_failure_at == 0),
            "a key that never failed reports zero, not a blank"
        );
    }

    #[test]
    fn every_declared_key_is_wired() {
        for key in HealthKey::WIRED {
            assert!(
                HealthKey::ALL.contains(key),
                "{key:?} is wired but not declared"
            );
        }
        assert_eq!(
            HealthKey::WIRED.len(),
            HealthKey::ALL.len(),
            "every declared key has a recorder; a key added without one would show up here"
        );
        assert_eq!(HealthKey::SingboxApply.as_str(), "singbox_apply");
        assert_eq!(HealthKey::Logging.as_str(), "logging");
        assert_eq!(HealthKey::Enroll.as_str(), "enroll");
    }

    #[test]
    fn the_metering_keys_use_the_names_the_ops_page_labels() {
        // The ops page maps these exact strings to Chinese labels; a rename
        // here silently shows the raw key instead.
        assert_eq!(HealthKey::StateRead.as_str(), "state_read");
        assert_eq!(HealthKey::IdentityRead.as_str(), "identity_read");
        assert_eq!(HealthKey::IdentityWrite.as_str(), "identity_write");
        assert_eq!(HealthKey::JtiRead.as_str(), "jti_read");
        assert_eq!(HealthKey::JtiWrite.as_str(), "jti_write");
        assert!(HealthKey::WIRED.contains(&HealthKey::JtiRead));
        assert!(HealthKey::WIRED.contains(&HealthKey::JtiWrite));
        assert_eq!(HealthKey::StateWrite.as_str(), "state_write");
        assert_eq!(HealthKey::TrafficDeduped.as_str(), "traffic_deduped");
        assert_eq!(HealthKey::AgentAuth.as_str(), "agent_auth");
        assert!(HealthKey::WIRED.contains(&HealthKey::AgentAuth));
        assert!(HealthKey::WIRED.contains(&HealthKey::StateRead));
        assert!(HealthKey::WIRED.contains(&HealthKey::IdentityRead));
        assert!(HealthKey::WIRED.contains(&HealthKey::IdentityWrite));
        assert!(HealthKey::WIRED.contains(&HealthKey::StateWrite));
        assert!(HealthKey::WIRED.contains(&HealthKey::TrafficDeduped));
    }

    #[test]
    fn touching_a_failure_moves_only_the_clocks() {
        let health = Health::new();
        health.record(HealthKey::Logging, 1_000, "write: disk full");
        health.touch_failure(HealthKey::Logging, 1_030);

        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::Logging)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(
            entry.count, 1,
            "one run of failures stays one counted failure"
        );
        assert_eq!(entry.total, 1);
        assert_eq!(entry.last_at, 1_030);
        assert_eq!(entry.last_failure_at, 1_030);
        assert_eq!(
            entry.last_error, "write: disk full",
            "the reason is not rewritten"
        );

        // A key that was never recorded stays a zeroed row, not a red one with
        // no message.
        health.touch_failure(HealthKey::Report, 2_000);
        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::Report)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(entry, HealthEntry::default());
    }

    #[test]
    fn a_long_error_is_truncated_and_redacted() {
        let health = Health::new();
        let secret = format!("password=hunter2 {}", "x".repeat(2_000));
        health.record(HealthKey::Report, 5, &secret);

        let entry = health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::Report)
            .map(|(_, entry)| entry)
            .unwrap();
        assert!(!entry.last_error.contains("hunter2"));
        assert!(entry.last_error.chars().count() <= MAX_ERROR_CHARS + 1);
    }
}
