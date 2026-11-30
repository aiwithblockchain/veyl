//! Outbound traffic metering: an nft chain that counts bytes on the default
//! route's interface, a persisted accumulator, and event-triggered reports to
//! `POST /v1/agent/traffic`.
//!
//! Contract: `docs/design/traffic-billing.md` §6.2–§6.6 and §7.2. Three rules
//! shape this file:
//! - the agent never sends a billing cycle; the control plane derives it from
//!   its own clock when the report arrives;
//! - every error is logged and swallowed: sing-box, credentials and the MCP
//!   endpoint must keep working when metering does not;
//! - when the persisted state is gone, the current counter becomes the new
//!   baseline. Some traffic is then under-counted; nothing is counted twice.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::now_unix;
use crate::config::TrafficConfig;
use crate::control::{ControlApi, ControlError};
use crate::health::{Health, HealthKey};
use crate::host::Host;

/// Dedicated table: the host's own firewall is never touched, and `nft` only
/// ever lists this one.
pub const TABLE: &str = "veyl_meter";
pub const CHAIN: &str = "out";
/// Report at least this often even on an idle machine. Only the byte threshold
/// is configurable; this is the design doc's fixed window.
pub const REPORT_IDLE_SECS: u64 = 30 * 60;

/// Cap for `metering_error`, which is rendered on the ops page. Same idea as
/// the health table's limit, just shorter: one line, not a paragraph.
const MAX_STATE_ERROR_CHARS: usize = 200;

/// How long the shutdown's final tick may spend on its report. The caller caps
/// the whole flush as a backstop; this shorter cap leaves room for the save.
const SHUTDOWN_TICK_TIMEOUT: Duration = Duration::from_secs(5);

/// One report that has been handed to the network but not acknowledged. It is
/// persisted before the request goes out: if the response is lost, the retry
/// must carry the exact same `(seq, bytes)` or the control plane cannot dedupe
/// it, and bytes that arrived in the meantime would be dropped forever.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAttempt {
    pub seq: u64,
    pub bytes: u64,
}

/// Persisted accumulator. `seq` is per server, monotonic and never reset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrafficState {
    /// Required: a file without it cannot be trusted to be a counter baseline.
    pub counter_last: u64,
    #[serde(default)]
    pub pending_bytes: u64,
    #[serde(default)]
    pub last_saved_at: u64,
    #[serde(default)]
    pub last_ok_at: u64,
    /// Unix seconds of the last *successful counter read*. Distinct from
    /// `last_ok_at`, which is the last successful report: a counter that keeps
    /// reading fine while reporting fails is a different incident.
    #[serde(default)]
    pub last_read_at: u64,
    /// Reset by the next successful read. Drives the "is the agent reading at
    /// all" answer in `get_status`; the in-memory health table carries the
    /// reason.
    ///
    /// Deliberately not persisted: a run that spans a restart was never
    /// observed by the new process, so a restored "7 consecutive failures"
    /// would describe a process that no longer exists. Loading starts at 0.
    #[serde(skip)]
    pub consecutive_read_failures: u32,
    /// Required: a report without a seq cannot be deduped by the control plane.
    pub seq: u64,
    /// In-flight report; `pending_bytes` may grow past it while it is sent.
    #[serde(default)]
    pub pending_attempt: Option<PendingAttempt>,
}

/// Outcome of reading the persisted state. The three failure modes get
/// different treatment: a parse failure is gone and starts over, an IO failure
/// may just be transient and must not destroy the file.
pub enum StateLoad {
    /// No file yet: the normal first run.
    Missing,
    Loaded(TrafficState),
    /// The file exists but cannot be parsed. `pending_bytes` / `seq` are a
    /// best-effort salvage from the raw JSON, for the log only.
    Corrupt {
        error: anyhow::Error,
        pending_bytes: Option<u64>,
        seq: Option<u64>,
    },
    /// The file exists but could not be read (permissions, IO). It may be
    /// perfectly good, so it is neither overwritten nor replaced.
    Unreadable(anyhow::Error),
}

/// Atomic state file (temp file + rename + fsync, 0600).
#[derive(Debug, Clone)]
pub struct TrafficStore {
    path: PathBuf,
}

impl TrafficStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `None` means "never written"; a corrupt file is an error. Both take the
    /// conservative branch in [`TrafficMeter`].
    pub fn load(&self) -> Result<Option<TrafficState>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .with_context(|| format!("parse {}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("read {}", self.path.display())),
        }
    }

    /// Distinguishes "corrupt, safe to replace" from "unreadable, keep it".
    pub fn load_state(&self) -> StateLoad {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return StateLoad::Missing,
            Err(e) => {
                return StateLoad::Unreadable(
                    anyhow::Error::from(e).context(format!("read {}", self.path.display())),
                )
            }
        };
        match serde_json::from_str(&text) {
            Ok(state) => StateLoad::Loaded(state),
            Err(e) => {
                // The realistic corruption is a valid JSON object missing (or
                // mistyping) a required field, so the two numbers can often
                // still be read for the log line.
                let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                StateLoad::Corrupt {
                    error: anyhow::Error::from(e).context(format!("parse {}", self.path.display())),
                    pending_bytes: value.get("pending_bytes").and_then(Value::as_u64),
                    seq: value.get("seq").and_then(Value::as_u64),
                }
            }
        }
    }

    /// Move a corrupt file out of the way as `traffic.json.corrupt-<unix>`.
    /// Returns the backup path so the caller can log it.
    pub fn quarantine_corrupt(&self, at: u64) -> Result<PathBuf> {
        let backup = self.path.with_extension(format!("json.corrupt-{at}"));
        std::fs::rename(&self.path, &backup)
            .with_context(|| format!("move {} to {}", self.path.display(), backup.display()))?;
        Ok(backup)
    }

    pub fn save(&self, state: &TrafficState) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create traffic state dir {}", parent.display()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(state)?;
        {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&tmp)
                .with_context(|| format!("create {}", tmp.display()))?;
            file.write_all(text.as_bytes())
                .with_context(|| format!("write {}", tmp.display()))?;
            file.sync_all()
                .with_context(|| format!("fsync {}", tmp.display()))?;
        }
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("rename {} -> {}", tmp.display(), self.path.display()))?;
        // Best effort: without it the rename can be lost by a power cut, and a
        // directory fsync that fails is not worth failing the save over.
        if let Some(parent) = self.path.parent() {
            sync_dir(parent);
        }
        Ok(())
    }
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

pub struct TrafficMeter {
    host: Arc<dyn Host>,
    control: Arc<dyn ControlApi>,
    store: TrafficStore,
    params: TrafficConfig,
    state: Mutex<Option<TrafficState>>,
    /// Consecutive failed reports, reset by the next 2xx. Drives a single info
    /// line when reporting recovers; without it the log simply goes quiet and
    /// a healed outage looks the same as a wedged one.
    report_failures: AtomicU32,
    /// Consecutive deduped acks, reset by the next ordinary one. Only used to
    /// throttle the log line: a dedupe storm would otherwise print every
    /// window.
    dedupe_acks: AtomicU32,
    /// Process-lifetime rebuild bookkeeping for `get_status`. Rebuilds are a
    /// repair, not a read failure, so they stay out of the health table; a
    /// loop that rebuilds every window still has to be visible somewhere.
    rebuilds: Mutex<RebuildTracker>,
    /// State files moved aside as corrupt. Each one dropped whatever
    /// `pending_bytes` it held, which no counter can recover.
    quarantines: Mutex<QuarantineTracker>,
    /// Why the last read of the state file failed, until a read or a baseline
    /// succeeds. A file that is present but unreadable is invisible in the
    /// numbers, so `get_status` reports this separately.
    state_error: Mutex<Option<String>>,
    /// Consecutive windows whose state file could not be read. Same idea as
    /// `report_failures`: one line when it starts, then every ~30 minutes, and
    /// one line when it heals.
    state_read_failures: AtomicU32,
    /// Consecutive failed state saves, reset by the next successful one. Same
    /// shape as `report_failures`: the first failure and every ~30 minutes are
    /// logged, recovery gets one info line.
    save_failures: AtomicU32,
    /// Consecutive failed counter reads, reset by the next successful one. It
    /// cannot come from `state.consecutive_read_failures`: before a baseline
    /// exists there is no state at all, so that counter stays 0 and every
    /// window would look like the first failure.
    read_failures: AtomicU32,
    /// In-memory failure table, shared with `get_status`. Never persisted.
    health: Arc<Health>,
}

#[derive(Debug, Default)]
struct RebuildTracker {
    count: u64,
    last_at: u64,
}

#[derive(Debug, Default)]
struct QuarantineTracker {
    count: u64,
    last_at: u64,
    lost_bytes: u64,
}

impl RebuildTracker {
    /// Record one rebuild and return the running count. The caller decides
    /// what to log from it.
    fn note(&mut self, now: u64) -> u64 {
        self.count = self.count.saturating_add(1);
        self.last_at = now;
        self.count
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RebuildLog {
    Warn,
    /// The third rebuild: warn and raise one error.
    WarnAndError,
    /// From the fourth on the line would only repeat itself.
    Quiet,
}

fn rebuild_log(count: u64) -> RebuildLog {
    match count {
        1..=2 => RebuildLog::Warn,
        3 => RebuildLog::WarnAndError,
        _ => RebuildLog::Quiet,
    }
}

/// How the n-th consecutive report failure is logged. Logging every failure
/// was 120 lines an hour for a permanent 401; journald is the last channel
/// left when the log file itself cannot be written, so it must not fill up
/// with the same line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureLog {
    /// The first failure of a run: warn with the details.
    First,
    /// The tenth: escalate to error, and say the batch is still safe.
    Escalated,
    /// Every 60th after that (~30 minutes at the default window).
    Periodic,
    /// Stay quiet; the counter moved but the line would just repeat.
    Quiet,
}

/// The health-table text for a 401 from the control plane: its `reason` when
/// the body is the usual JSON, a fixed line otherwise. `None` for every other
/// error — this row is about the token being refused, not about the network.
fn agent_auth_error(error: &ControlError) -> Option<String> {
    let ControlError::Status { status: 401, body } = error else {
        return None;
    };
    let reason = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|reason| !reason.is_empty());
    Some(match reason {
        Some(reason) => format!("令牌不被控制面认可（{reason}）"),
        None => "令牌不被控制面认可（HTTP 401）".to_string(),
    })
}

fn report_failure_log(failures: u32) -> FailureLog {
    match failures {
        1 => FailureLog::First,
        10 => FailureLog::Escalated,
        n if n > 10 && n % 60 == 0 => FailureLog::Periodic,
        _ => FailureLog::Quiet,
    }
}

/// Same shape for deduped acks: the first in a run is worth its own line, then
/// one per ~30 minutes. Everything between goes to debug.
fn dedupe_log(dedupes: u32) -> bool {
    dedupes == 1 || (dedupes > 1 && dedupes.is_multiple_of(60))
}

/// How the n-th consecutive state-file read failure is logged. Same shape as
/// the report limiter: the first says what broke, then one line per ~30
/// minutes; a window that reads gets its own line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateErrorLog {
    Error,
    Periodic,
    Quiet,
}

fn state_error_log(failures: u32) -> StateErrorLog {
    match failures {
        1 => StateErrorLog::Error,
        n if n.is_multiple_of(60) => StateErrorLog::Periodic,
        _ => StateErrorLog::Quiet,
    }
}

/// How the n-th consecutive counter-read failure is logged. Same shape as the
/// other limiters: the first says what broke, then one line per ~30 minutes.
/// The input is the process-wide `read_failures`, not the state field: a node
/// without a baseline has no state to count in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadFailureLog {
    First,
    Periodic,
    Quiet,
}

fn read_failure_log(failures: u32) -> ReadFailureLog {
    match failures {
        1 => ReadFailureLog::First,
        n if n.is_multiple_of(60) => ReadFailureLog::Periodic,
        _ => ReadFailureLog::Quiet,
    }
}

/// How the n-th consecutive state-save failure is logged: the first and every
/// 60th (~30 minutes at the default window). Everything between is silent.
fn save_failure_log(failures: u32) -> FailureLog {
    match failures {
        1 => FailureLog::First,
        n if n.is_multiple_of(60) => FailureLog::Periodic,
        _ => FailureLog::Quiet,
    }
}

impl TrafficMeter {
    pub fn new(
        host: Arc<dyn Host>,
        control: Arc<dyn ControlApi>,
        state_path: impl Into<PathBuf>,
        params: TrafficConfig,
        health: Arc<Health>,
    ) -> Self {
        Self {
            host,
            control,
            store: TrafficStore::new(state_path),
            params,
            state: Mutex::new(None),
            report_failures: AtomicU32::new(0),
            dedupe_acks: AtomicU32::new(0),
            rebuilds: Mutex::new(RebuildTracker::default()),
            quarantines: Mutex::new(QuarantineTracker::default()),
            state_error: Mutex::new(None),
            state_read_failures: AtomicU32::new(0),
            save_failures: AtomicU32::new(0),
            read_failures: AtomicU32::new(0),
            health,
        }
    }

    pub async fn tick_now(&self) {
        self.tick(now_unix()).await;
    }

    /// One last window plus an unconditional save, for an orderly shutdown
    /// (systemd sends SIGTERM before it kills the process). `tick` also reads
    /// the counter, so the window that was still open gets counted, and it may
    /// send a report — acceptable just before exit.
    ///
    /// The report is the only step that can hang (the control plane may be
    /// slow or unreachable, exactly when a last window matters most). Its
    /// timeout is therefore inside this function: cancelling `tick` may lose
    /// the report, but never the save that follows it.
    pub async fn shutdown_flush(&self) {
        self.shutdown_flush_with(SHUTDOWN_TICK_TIMEOUT).await;
    }

    async fn shutdown_flush_with(&self, tick_timeout: Duration) {
        let now = now_unix();
        let _ = tokio::time::timeout(tick_timeout, self.tick(now)).await;
        // `save` logs its own failure; a broken disk must not block the exit.
        self.save(now);
    }

    /// One 30-second window: read the counter, accumulate, then save and/or
    /// report if due. Never returns an error; every failure is a log line.
    pub async fn tick(&self, now: u64) {
        let counter = match read_counter(self.host.as_ref()).await {
            Ok(CounterRead::Read(counter)) => counter,
            Ok(CounterRead::Repaired(reason)) => {
                // A table created before this process ever read a counter is a
                // first install, not a rebuild: nothing was counted yet, so
                // nothing can be lost. Once a read succeeded, any repair means
                // a counter we were using was reset.
                let established = self.state.lock().unwrap().is_some();
                if established {
                    let count = self.rebuilds.lock().unwrap().note(now);
                    match rebuild_log(count) {
                        RebuildLog::Warn => tracing::warn!(
                            reason,
                            rebuilds = count,
                            "traffic: counter table rebuilt; the counter starts over"
                        ),
                        RebuildLog::WarnAndError => {
                            tracing::warn!(
                                reason,
                                rebuilds = count,
                                "traffic: counter table rebuilt; the counter starts over"
                            );
                            tracing::error!(
                                reason,
                                rebuilds = count,
                                "traffic: the counter table was rebuilt 3 times in this process; each rebuild loses the bytes counted so far"
                            );
                        }
                        RebuildLog::Quiet => {}
                    }
                } else {
                    tracing::info!(
                        reason,
                        "traffic: counter table created; skipping this window"
                    );
                }
                return;
            }
            Err(e) => {
                self.health.record(HealthKey::NftRead, now, &e.to_string());
                {
                    let mut guard = self.state.lock().unwrap();
                    // 展示用：有基线时累加，页面上能看到连续失败次数。
                    // 日志用的是下面的进程级计数——没有基线时这里根本没有 state。
                    if let Some(state) = guard.as_mut() {
                        state.consecutive_read_failures =
                            state.consecutive_read_failures.saturating_add(1);
                    }
                }
                let failures = self.read_failures.fetch_add(1, Ordering::Relaxed) + 1;
                match read_failure_log(failures) {
                    ReadFailureLog::First => tracing::warn!(
                        error = %e,
                        failures,
                        "traffic: counter read failed; skipping this window"
                    ),
                    ReadFailureLog::Periodic => tracing::warn!(
                        error = %e,
                        failures,
                        "traffic: counter read is still failing; skipping this window"
                    ),
                    ReadFailureLog::Quiet => {}
                }
                return;
            }
        };
        self.health.record_success(HealthKey::NftRead, now);
        // 进程级失败计数在这一刻清零；它覆盖「还没有基线」的那些窗口。
        let process_failures = self.read_failures.swap(0, Ordering::Relaxed);

        let (save_due, new_attempt, report, recovered) = {
            let mut guard = self.state.lock().unwrap();
            if guard.is_none() {
                // An unreadable state file yields no baseline: leave everything
                // alone and try again next window instead of overwriting it.
                match self.seed(now, counter) {
                    Some(state) => *guard = Some(state),
                    None => return,
                }
            }
            let state = guard.as_mut().expect("seeded above");
            state.last_read_at = now;
            let recovered = state.consecutive_read_failures;
            state.consecutive_read_failures = 0;
            // A smaller reading means the table was recreated: everything the
            // new counter holds is new traffic. This branch is the *only* thing
            // that absorbs a rebuild — `read_counter` reports the window it
            // rebuilds in as a failure, so nothing else carries those bytes.
            // Removing or "simplifying" it double-counts or drops a rebuild.
            let delta = if counter < state.counter_last {
                counter
            } else {
                counter - state.counter_last
            };
            state.counter_last = counter;
            state.pending_bytes = state.pending_bytes.saturating_add(delta);

            let save_due = now.saturating_sub(state.last_saved_at) >= self.params.save_secs;
            let idle_due = now.saturating_sub(state.last_ok_at) >= REPORT_IDLE_SECS;
            // A zero-byte report is deliberate: the control plane pools the
            // allowance of machines that have a report in the cycle, so an idle
            // node must still say "nothing new" every 30 minutes.
            let due = state.pending_bytes >= self.params.report_bytes || idle_due;
            let mut new_attempt = false;
            if due && state.pending_attempt.is_none() {
                // Freeze the batch *before* the request leaves.
                state.pending_attempt = Some(PendingAttempt {
                    seq: state.seq,
                    bytes: state.pending_bytes,
                });
                new_attempt = true;
            }
            let report = state
                .pending_attempt
                .as_ref()
                .map(|attempt| (attempt.seq, attempt.bytes));
            (save_due, new_attempt, report, recovered)
        };

        let recovered = recovered.max(process_failures);
        if recovered > 0 {
            tracing::info!(
                failures = recovered,
                "traffic: counter read recovered; the earlier failures are cleared"
            );
        }

        // The attempt is on disk before the network can see it; a retry after a
        // crash resends the same batch instead of a larger, unacknowledged one.
        // If that write fails, sending anyway would leave the disk asking for a
        // bigger batch after a restart, which the control plane would dedupe.
        if (save_due || new_attempt) && !self.save(now) {
            if new_attempt {
                // This attempt has never left the process and is not on disk.
                // Drop the freeze: the next window re-freezes the (now larger)
                // batch and tries the write again, instead of sending something
                // the disk does not know about.
                if let Some(state) = self.state.lock().unwrap().as_mut() {
                    state.pending_attempt = None;
                }
                if let Some((seq, delta_bytes)) = report {
                    tracing::warn!(
                        seq,
                        delta_bytes,
                        "traffic: state was not written to disk; not reporting this window, the batch is not frozen"
                    );
                }
                return;
            }
            // A resend: this attempt was persisted when it was created, so the
            // failed write only concerns newer bytes. Send it anyway.
            if let Some((seq, delta_bytes)) = report {
                tracing::warn!(
                    seq,
                    delta_bytes,
                    "traffic: state was not written to disk; still sending the batch that is already on disk"
                );
            }
        }
        let Some((seq, delta_bytes)) = report else {
            return;
        };

        match self.control.traffic(seq, delta_bytes).await {
            Ok(ack) => {
                self.health.record_success(HealthKey::Report, now);
                self.health.record_success(HealthKey::AgentAuth, now);
                let failures = self.report_failures.swap(0, Ordering::Relaxed);
                {
                    let mut guard = self.state.lock().unwrap();
                    if let Some(state) = guard.as_mut() {
                        let acknowledged = state.pending_attempt.take();
                        let bytes = acknowledged.map(|a| a.bytes).unwrap_or(delta_bytes);
                        state.pending_bytes = state.pending_bytes.saturating_sub(bytes);
                        state.seq = state.seq.saturating_add(1);
                        state.last_ok_at = now;
                    }
                }
                self.save(now);
                // A deduped 200 means the control plane already held a `seq` at
                // least this high and billed none of these bytes. Whether that
                // is an incident depends on why we sent it:
                // - a batch we froze *this* window (and never failed) being
                //   deduped means the control plane was already past our seq:
                //   the bytes were not billed — alarm;
                // - a resend of an earlier attempt being deduped is the normal
                //   "response was lost" path: the first send did bill it.
                if ack.deduped {
                    let first_send = new_attempt && failures == 0;
                    if first_send {
                        self.health.record(
                            HealthKey::TrafficDeduped,
                            now,
                            "the control plane already had a newer seq; this batch was not billed",
                        );
                    } else {
                        // The bytes were billed by the first send; nothing to
                        // colour red for.
                        self.health.record_success(HealthKey::TrafficDeduped, now);
                    }
                    let dedupes = self.dedupe_acks.fetch_add(1, Ordering::Relaxed) + 1;
                    if dedupe_log(dedupes) {
                        if first_send {
                            tracing::warn!(
                                seq,
                                delta_bytes,
                                dedupes,
                                "traffic: report deduplicated on its first send; these bytes were not billed"
                            );
                        } else {
                            tracing::info!(
                                seq,
                                delta_bytes,
                                failures,
                                dedupes,
                                "traffic: retried report deduplicated; the first send already billed it"
                            );
                        }
                    } else {
                        tracing::debug!(seq, delta_bytes, dedupes, "traffic: report deduplicated");
                    }
                } else {
                    self.dedupe_acks.store(0, Ordering::Relaxed);
                    self.health.record_success(HealthKey::TrafficDeduped, now);
                }
                if failures > 0 {
                    tracing::info!(
                        failures,
                        seq,
                        "traffic: reporting recovered; the earlier failures are cleared"
                    );
                }
                tracing::debug!(seq, delta_bytes, "traffic: reported");
            }
            Err(e) => {
                let failures = self.report_failures.fetch_add(1, Ordering::Relaxed) + 1;
                self.health.record(HealthKey::Report, now, &e.to_string());
                // A 401 is not a transport problem: the node keeps serving but
                // has stopped metering. Say so in its own row so it does not
                // hide inside the report error's JSON.
                if let Some(reason) = agent_auth_error(&e) {
                    self.health.record(HealthKey::AgentAuth, now, &reason);
                }
                // 409 `server_destroyed` is deliberately not special-cased. The
                // control plane only sets `destroyed_at` after the droplet is
                // gone, so a live agent should never see it; when it does, our
                // records are wrong while the machine still serves traffic. A
                // one-way "stop reporting" latch would hide that leak for good,
                // so the next window simply tries again.
                // Keep the attempt and the seq untouched: the next window
                // resends exactly this batch, so a report the control plane did
                // record (but whose response was lost) is deduped instead of
                // blocking the bytes that arrived after it.
                match report_failure_log(failures) {
                    FailureLog::First => tracing::warn!(
                        seq,
                        delta_bytes,
                        error = %e,
                        "traffic: report failed; retrying the same batch next window"
                    ),
                    FailureLog::Escalated => tracing::error!(
                        seq,
                        delta_bytes,
                        failures,
                        error = %e,
                        "traffic: the report has failed 10 consecutive times; still retrying, the batch is not lost"
                    ),
                    FailureLog::Periodic => tracing::warn!(
                        seq,
                        delta_bytes,
                        failures,
                        error = %e,
                        "traffic: the report is still failing; retrying the same batch"
                    ),
                    FailureLog::Quiet => {}
                }
            }
        }
    }

    /// Load the persisted state, or establish a fresh baseline from the current
    /// counter. `None` means this window has no usable state and must not
    /// update anything: an unreadable file is kept and retried next window.
    fn seed(&self, now: u64, counter: u64) -> Option<TrafficState> {
        match self.store.load_state() {
            StateLoad::Loaded(state) => {
                self.set_state_error(None);
                self.note_state_read_ok();
                self.health.record_success(HealthKey::StateRead, now);
                Some(state)
            }
            StateLoad::Missing => {
                tracing::warn!(
                    event = "metering_state_lost",
                    counter,
                    "traffic: no state file; using the current counter as the new baseline"
                );
                self.health.record_success(HealthKey::StateRead, now);
                let (state, saved) = self.new_baseline(now, counter);
                if saved {
                    self.set_state_error(None);
                    self.note_state_read_ok();
                } else {
                    // 与 Corrupt 分支同一口径：没落盘的基线必须让页面看见。
                    self.set_state_error(Some(
                        "写入失败：no state file, and the new baseline could not be saved".into(),
                    ));
                }
                Some(state)
            }
            StateLoad::Corrupt {
                error,
                pending_bytes,
                seq,
            } => match self.store.quarantine_corrupt(now) {
                Ok(backup) => {
                    // The numbers are salvage only; the baseline discards them.
                    tracing::error!(
                        event = "metering_state_lost",
                        counter,
                        pending_bytes = pending_bytes.unwrap_or_default(),
                        seq = seq.unwrap_or_default(),
                        backup = %backup.display(),
                        error = %error,
                        "traffic: state file is corrupt; moved it aside and starting from the current counter (the bytes it held are lost)"
                    );
                    {
                        let mut tracker = self.quarantines.lock().unwrap();
                        tracker.count = tracker.count.saturating_add(1);
                        tracker.last_at = now;
                        tracker.lost_bytes = tracker
                            .lost_bytes
                            .saturating_add(pending_bytes.unwrap_or(0));
                    }
                    // 读操作本身成功了，坏的只是文件内容（隔离计数另有记录）。
                    self.health.record_success(HealthKey::StateRead, now);
                    // 先建基线再看它有没有落盘：写失败时页面不能同时说「没有错误」。
                    let (state, saved) = self.new_baseline(now, counter);
                    if saved {
                        self.set_state_error(None);
                        self.note_state_read_ok();
                    } else {
                        self.set_state_error(Some(
                            "写入失败：corrupt state file was replaced, but the new baseline could not be saved"
                                .into(),
                        ));
                    }
                    Some(state)
                }
                Err(e) => {
                    // Could not move it aside, so overwriting could destroy a
                    // file that is merely misparsed by this build.
                    let reason =
                        format!("读取失败：corrupt state file could not be moved aside: {e}");
                    self.health.record(
                        HealthKey::StateRead,
                        now,
                        &format!("read failed: {reason}"),
                    );
                    self.set_state_error(Some(reason.clone()));
                    self.note_state_read_failure(counter, &reason);
                    None
                }
            },
            StateLoad::Unreadable(error) => {
                let reason = format!("读取失败：{error}");
                self.health
                    .record(HealthKey::StateRead, now, &format!("read failed: {reason}"));
                self.set_state_error(Some(reason.clone()));
                self.note_state_read_failure(counter, &reason);
                None
            }
        }
    }

    fn note_state_read_failure(&self, counter: u64, error: &str) {
        let failures = self.state_read_failures.fetch_add(1, Ordering::Relaxed) + 1;
        match state_error_log(failures) {
            StateErrorLog::Error => tracing::error!(
                counter,
                failures,
                error,
                "traffic: state file is unusable; keeping it and retrying next window"
            ),
            StateErrorLog::Periodic => tracing::warn!(
                counter,
                failures,
                error,
                "traffic: state file still cannot be read; retrying next window"
            ),
            StateErrorLog::Quiet => {}
        }
    }

    fn note_state_read_ok(&self) {
        let failures = self.state_read_failures.swap(0, Ordering::Relaxed);
        if failures > 0 {
            tracing::info!(
                failures,
                "traffic: state file is readable again; the earlier failures are cleared"
            );
        }
    }

    fn set_state_error(&self, reason: Option<String>) {
        *self.state_error.lock().unwrap() = reason.map(|reason| {
            // Shown on the ops page; a raw OS error can be long.
            crate::logging::truncate(
                &crate::logging::redact_sensitive(&reason),
                MAX_STATE_ERROR_CHARS,
            )
        });
    }

    /// Fresh baseline from the current counter. The bool says whether it reached
    /// disk; the health table is recorded here either way, so callers only use
    /// the flag to decide what `metering_error` should say.
    fn new_baseline(&self, now: u64, counter: u64) -> (TrafficState, bool) {
        // `seq` starts from the clock instead of 0: the control plane discards
        // `seq <= last_seq`, so a reset to 0 after a lost state file would look
        // like a duplicate and silently drop every report until the counter
        // caught up with the old sequence.
        let mut state = TrafficState {
            counter_last: counter,
            pending_bytes: 0,
            last_saved_at: now,
            last_ok_at: now,
            last_read_at: now,
            consecutive_read_failures: 0,
            seq: now.max(1),
            pending_attempt: None,
        };
        match self.store.save(&state) {
            Ok(()) => {
                self.health.record_success(HealthKey::StateWrite, now);
                (state, true)
            }
            Err(e) => {
                // No file on disk means the next window must try again rather
                // than think it just saved.
                state.last_saved_at = 0;
                self.health
                    .record(HealthKey::StateWrite, now, &format!("write failed: {e}"));
                tracing::warn!(error = %e, "traffic: could not write the initial state");
                (state, false)
            }
        }
    }

    /// Persist the in-memory state. Returns false when the file was not
    /// written; `last_saved_at` only moves on success.
    fn save(&self, now: u64) -> bool {
        let mut guard = self.state.lock().unwrap();
        let Some(state) = guard.as_mut() else {
            return false;
        };
        let previous = state.last_saved_at;
        state.last_saved_at = now;
        match self.store.save(state) {
            // Frequent by design, so success is only recorded, never logged.
            Ok(()) => {
                self.health.record_success(HealthKey::StateWrite, now);
                let failures = self.save_failures.swap(0, Ordering::Relaxed);
                if failures > 0 {
                    tracing::info!(
                        failures,
                        "traffic: state save recovered; the earlier failures are cleared"
                    );
                }
                true
            }
            Err(e) => {
                state.last_saved_at = previous;
                self.health
                    .record(HealthKey::StateWrite, now, &format!("write failed: {e}"));
                let failures = self.save_failures.fetch_add(1, Ordering::Relaxed) + 1;
                match save_failure_log(failures) {
                    FailureLog::First => {
                        tracing::warn!(error = %e, failures, "traffic: state save failed")
                    }
                    FailureLog::Periodic => tracing::warn!(
                        error = %e,
                        failures,
                        "traffic: state save is still failing; the window is kept in memory"
                    ),
                    _ => {}
                }
                false
            }
        }
    }

    /// Rebuild counters for `get_status`: process lifetime, never persisted.
    fn rebuild_info(&self) -> (u64, u64) {
        let tracker = self.rebuilds.lock().unwrap();
        (tracker.count, tracker.last_at)
    }

    #[cfg(test)]
    fn snapshot(&self) -> Option<TrafficState> {
        self.state.lock().unwrap().clone()
    }

    #[cfg(test)]
    fn report_failures(&self) -> u32 {
        self.report_failures.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn state_read_failures(&self) -> u32 {
        self.state_read_failures.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn read_failures(&self) -> u32 {
        self.read_failures.load(Ordering::Relaxed)
    }
}

/// Read-only view of the meter for the MCP `get_status` tool. Deliberately
/// separate from `ControlApi`: reading local state must not need a server
/// token, and nothing here can change what is reported.
pub trait MeteringView: Send + Sync {
    fn status(&self) -> Option<MeteringStatus>;
    fn health(&self) -> Arc<Health>;
    /// Why the last read of the state file failed, until a read or a baseline
    /// succeeds. The numbers cannot show this: an unreadable file simply looks
    /// like a node that has not read yet.
    fn state_error(&self) -> Option<String>;
}

/// What `get_status` shows for metering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeteringStatus {
    pub state: TrafficState,
    /// True when this process has read the counter at least once. False means
    /// the numbers were restored from the state file because reads are failing
    /// (restart during an outage): `last_read_at` is still the honest answer,
    /// but the meter has not adopted these numbers as a baseline.
    pub observed: bool,
    /// Table rebuilds since this process started. Every rebuild resets the
    /// counter, so a number that keeps climbing is a metering hole even while
    /// the health table is green.
    pub rebuilds: u64,
    pub last_rebuild_at: u64,
    /// Corrupt state files moved aside in this process; their `pending_bytes`
    /// was lost with them.
    pub quarantines: u64,
    pub last_quarantine_at: u64,
    pub quarantine_lost_bytes: u64,
}

impl MeteringView for TrafficMeter {
    fn status(&self) -> Option<MeteringStatus> {
        let (rebuilds, last_rebuild_at) = self.rebuild_info();
        let (quarantines, last_quarantine_at, quarantine_lost_bytes) = {
            let tracker = self.quarantines.lock().unwrap();
            (tracker.count, tracker.last_at, tracker.lost_bytes)
        };
        if let Some(state) = self.state.lock().unwrap().clone() {
            return Some(MeteringStatus {
                state,
                observed: true,
                rebuilds,
                last_rebuild_at,
                quarantines,
                last_quarantine_at,
                quarantine_lost_bytes,
            });
        }
        // Read-only fallback: a restart whose first windows all fail must not
        // hide the last time the counter was readable — that is how an outage
        // gets misread as a cold node. The meter itself keeps its in-memory
        // state empty until a real read succeeds.
        self.store
            .load()
            .ok()
            .flatten()
            .map(|state| MeteringStatus {
                state,
                observed: false,
                rebuilds,
                last_rebuild_at,
                quarantines,
                last_quarantine_at,
                quarantine_lost_bytes,
            })
    }

    fn health(&self) -> Arc<Health> {
        self.health.clone()
    }

    fn state_error(&self) -> Option<String> {
        self.state_error.lock().unwrap().clone()
    }
}

/// Resolve the interface on every read: a default-route change would otherwise
/// freeze the counter without any error.
///
/// Exactly two outcomes: `Ok(bytes)` is a real reading of the counter, and
/// `Err` means this window has no reading at all. A rebuild is a repair, not a
/// reading — the window it happens in is reported as a failure and the next
/// window picks the new counter up through the negative-delta branch in
/// `TrafficMeter::tick`.
/// Outcome of one counter window.
enum CounterRead {
    /// A real reading of the counter.
    Read(u64),
    /// The table was created or repaired. This window has no reading, but that
    /// is maintenance, not a metering failure: a brand-new node must not show
    /// a red `nft_read` before its first window.
    Repaired(&'static str),
}

async fn read_counter(host: &dyn Host) -> Result<CounterRead> {
    let iface = default_iface(host).await?;
    match read_table(host).await? {
        TableRead::Counter {
            iface: rule_iface,
            bytes,
        } if rule_iface == iface => Ok(CounterRead::Read(bytes)),
        TableRead::Counter {
            iface: rule_iface, ..
        } => {
            tracing::info!(
                rule_iface,
                iface = %iface,
                "traffic: counter follows a stale interface; rebuilding"
            );
            rebuild(host, &iface, true)
                .await
                .with_context(|| "recreating the counter after a stale interface")?;
            Ok(CounterRead::Repaired(
                "counter followed a stale interface; recreated",
            ))
        }
        TableRead::Missing => {
            rebuild(host, &iface, false)
                .await
                .with_context(|| "creating the counter table")?;
            Ok(CounterRead::Repaired("counter table was missing; created"))
        }
        TableRead::Incomplete => {
            tracing::warn!("traffic: counter table is incomplete; recreating");
            rebuild(host, &iface, true)
                .await
                .with_context(|| "completing an incomplete counter table")?;
            Ok(CounterRead::Repaired(
                "counter table was incomplete; recreated",
            ))
        }
        TableRead::Broken(reason) => bail!("counter table unreadable: {reason}"),
    }
}

/// Startup probe: prove the counter can be read before enrollment, so a node
/// that cannot meter fails its build instead of reporting zero bytes forever.
///
/// Retries until one attempt succeeds or the budget is spent. A cold node needs
/// the second round (the first creates the table and is a failed read); a
/// restored node normally answers on the first.
pub async fn probe(host: &dyn Host) -> Result<u64> {
    const ATTEMPTS: usize = 3;
    const RETRY_DELAY: Duration = Duration::from_secs(1);
    const BUDGET: Duration = Duration::from_secs(25);

    let attempts = async {
        let mut last: Option<anyhow::Error> = None;
        for attempt in 1..=ATTEMPTS {
            match read_counter(host).await {
                Ok(CounterRead::Read(bytes)) => {
                    // Logged on success too: on a restored node nothing else
                    // records that the probe ran at all.
                    tracing::info!(bytes, attempts = attempt, "metering probe ok");
                    return Ok(bytes);
                }
                Ok(CounterRead::Repaired(reason)) => {
                    // A repair is not a reading: the next round reads the fresh
                    // table. Retry like a failed attempt.
                    tracing::debug!(
                        attempt,
                        reason,
                        "traffic: metering probe repaired the table"
                    );
                    last = Some(anyhow::anyhow!(reason));
                }
                Err(e) => {
                    tracing::debug!(attempt, error = %e, "traffic: metering probe attempt failed");
                    last = Some(e);
                }
            }
            if attempt < ATTEMPTS {
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
        Err(last.expect("at least one attempt ran"))
    };

    // `Host::run` gives a single command 30 s; this bounds the whole probe
    // below that, and `kill_on_drop` reclaims a child still running.
    match tokio::time::timeout(BUDGET, attempts).await {
        Ok(result) => result,
        Err(_) => bail!("metering probe timed out after {}s", BUDGET.as_secs()),
    }
}

async fn default_iface(host: &dyn Host) -> Result<String> {
    let out = host
        .run("ip", &["route".into(), "show".into(), "default".into()])
        .await?;
    if !out.success() {
        bail!(
            "ip route show default exited with {}: {}",
            out.status.unwrap_or(-1),
            out.summary()
        );
    }
    parse_default_iface(&out.stdout)
        .with_context(|| format!("no usable `dev` in: {}", out.stdout.trim()))
}

/// One read of the counter table, classified so that only a genuinely absent
/// table is rebuilt. A failed or unparsable read must never be folded into
/// `Missing`: rebuilding resets the counter, so doing it on every window would
/// report zero bytes forever, with no error at all.
async fn read_table(host: &dyn Host) -> Result<TableRead> {
    let out = host
        .run(
            "nft",
            &[
                "-j".into(),
                "list".into(),
                "table".into(),
                "inet".into(),
                TABLE.into(),
            ],
        )
        .await?;
    if out.success() {
        return Ok(match parse_counter(&out.stdout) {
            Some((iface, bytes)) => TableRead::Counter { iface, bytes },
            None if table_is_incomplete(&out.stdout) => TableRead::Incomplete,
            None => TableRead::Broken(format!(
                "unparsable counter output: {}",
                snippet(&out.stdout)
            )),
        });
    }
    // The command failed. Ask whether the table exists at all: a kernel
    // without nftables, or a permission problem, must not be mistaken for
    // "this node has never been set up". (A missing binary never reaches
    // here: `Host::run` returns Err and `?` short-circuits.)
    //
    // The JSON listing is the primary signal: the text one has no
    // machine-readable contract, and a false negative there rebuilds the
    // table every window, resetting the counter while only logging info.
    let json_listing = host
        .run("nft", &["-j".into(), "list".into(), "tables".into()])
        .await?;
    let json_verdict = if json_listing.success() {
        json_lists_table(&json_listing.stdout)
    } else {
        None
    };
    if json_verdict == Some(true) {
        return Ok(TableRead::Broken(format!(
            "`nft list table` failed while the table exists: {}",
            snippet(&out.summary())
        )));
    }

    // Text listing: the fallback when the JSON command fails or its output
    // is not the shape we expect. It is also consulted when the JSON parsed
    // but did not list the table — either signal saying "present" is enough
    // to keep us from rebuilding over a table that is really there.
    let listing = host.run("nft", &["list".into(), "tables".into()]).await?;
    if listing.success() {
        if lists_table(&listing.stdout) {
            return Ok(TableRead::Broken(format!(
                "`nft list table` failed while the table exists: {}",
                snippet(&out.summary())
            )));
        }
        tracing::info!(
            json_listing = %snippet(&json_listing.stdout),
            listing = %snippet(&listing.stdout),
            "traffic: no counter table; creating it"
        );
        return Ok(TableRead::Missing);
    }
    // No usable text listing. A JSON that parsed and explicitly did not
    // list the table is still an answer; only two unusable listings are
    // reason to leave the counter alone. This is the one Missing path that
    // rebuilds on a single signal, so it is a warn: someone should see that
    // the text listing was unavailable when the counter was recreated.
    if json_verdict == Some(false) {
        tracing::warn!(
            json_listing = %snippet(&json_listing.stdout),
            "traffic: no counter table; creating it"
        );
        return Ok(TableRead::Missing);
    }
    Ok(TableRead::Broken(format!(
        "`nft list table` failed ({}); `nft list tables` failed too ({})",
        snippet(&out.summary()),
        snippet(&listing.summary())
    )))
}

/// `table_expected` is true when the caller knows a table is there and the
/// delete has to succeed. It only changes how a failed delete is logged:
/// on the first run "no such file" is normal, but a table that survives the
/// delete means the `add rule` below appends a second counter instead of
/// replacing the old one.
async fn rebuild(host: &dyn Host, iface: &str, table_expected: bool) -> Result<()> {
    match host
        .run(
            "nft",
            &["delete".into(), "table".into(), "inet".into(), TABLE.into()],
        )
        .await
    {
        Ok(out) if out.success() => {
            tracing::debug!(
                result = %snippet(&out.summary()),
                "traffic: dropped the old counter table"
            );
        }
        Ok(out) => {
            let result = snippet(&out.summary());
            if table_expected {
                tracing::warn!(
                    result = %result,
                    "traffic: could not drop the existing counter table; the new rule may be \
                     appended instead of replacing it"
                );
            } else {
                tracing::debug!(result = %result, "traffic: no counter table to drop");
            }
        }
        // `Host::run` itself failed (spawn error, timeout). The `add` below
        // fails too, so this is recorded rather than acted on.
        Err(e) => tracing::warn!(error = %e, "traffic: could not run `nft delete`"),
    }
    let steps: [&[&str]; 3] = [
        &["add", "table", "inet", TABLE],
        &[
            "add", "chain", "inet", TABLE, CHAIN, "{", "type", "filter", "hook", "output",
            "priority", "0", ";", "policy", "accept", ";", "}",
        ],
        &[
            "add", "rule", "inet", TABLE, CHAIN, "oifname", iface, "counter",
        ],
    ];
    for step in steps {
        let args: Vec<String> = step.iter().map(|s| s.to_string()).collect();
        let out = host.run("nft", &args).await?;
        if !out.success() {
            bail!("nft {} failed: {}", args.join(" "), out.summary());
        }
    }
    tracing::info!(iface, "traffic: created the outbound counter table");
    Ok(())
}

/// What one counter read told us. `Missing` and `Incomplete` may rebuild the
/// table; `Broken` never does.
enum TableRead {
    /// The table is not there — a first run, or someone deleted it.
    Missing,
    /// The table exists but holds no rule: a rebuild was interrupted (the agent
    /// was killed between `add table` and `add rule`). There is no counter, so
    /// there are no bytes to lose and recreating it is safe. Without this arm
    /// the agent would read `Broken` every window and never recover.
    Incomplete,
    Counter { iface: String, bytes: u64 },
    /// `nft` ran but its output cannot be used, or it failed while the table
    /// exists. Rebuilding here would zero the counter every window.
    Broken(String),
}

/// Enough of a command's stdout for a log line, without dumping a whole table.
fn snippet(stdout: &str) -> String {
    const MAX: usize = 120;
    let trimmed = stdout.trim();
    let mut out: String = trimmed.chars().take(MAX).collect();
    if trimmed.chars().count() > MAX {
        out.push('…');
    }
    out
}

/// `nft -j list tables` → whether our table is listed.
///
/// `None` means the output is not the JSON shape we expect, so the caller must
/// fall back to [`lists_table`]. Only `Some(false)` is an explicit "not there".
fn json_lists_table(json: &str) -> Option<bool> {
    let value: Value = serde_json::from_str(json).ok()?;
    let entries = value.get("nftables")?.as_array()?;
    Some(entries.iter().any(|entry| {
        entry.get("table").is_some_and(|table| {
            table.get("family").and_then(Value::as_str) == Some("inet")
                && table.get("name").and_then(Value::as_str) == Some(TABLE)
        })
    }))
}

/// `nft list tables` prints one `table <family> <name>` line per table. Used
/// only when the JSON listing is unavailable; its format has no contract.
fn lists_table(stdout: &str) -> bool {
    let want = format!("table inet {TABLE}");
    stdout.lines().any(|line| line.trim() == want)
}

/// A table that exists but has no rule: an interrupted rebuild left it behind.
///
/// Verified on a real node: both a bare table and a table holding only a chain
/// make `nft -j list table` exit 0 and return `metainfo` + `table` (+ `chain`),
/// with no `rule` entry. See `agent/docs/traffic-metering.md` §5.
///
/// The schema gate is deliberate. If a future nft reports a different shape, we
/// must not read "I could not find a rule" as "there is no rule" — that would
/// recreate a table that may be counting traffic.
fn table_is_incomplete(json: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return false;
    };
    let Some(entries) = value.get("nftables").and_then(Value::as_array) else {
        return false;
    };
    let schema_ok = entries.iter().any(|entry| {
        entry
            .pointer("/metainfo/json_schema_version")
            .and_then(Value::as_i64)
            == Some(1)
    });
    let our_table = entries.iter().any(|entry| {
        entry.get("table").is_some_and(|table| {
            table.get("family").and_then(Value::as_str) == Some("inet")
                && table.get("name").and_then(Value::as_str) == Some(TABLE)
        })
    });
    let has_rule = entries.iter().any(|entry| entry.get("rule").is_some());
    schema_ok && our_table && !has_rule
}

/// `ip route show default` → the `dev` of the first default route. Names like
/// `eth0@if3` (veth peers) are cut at the `@`.
pub fn parse_default_iface(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first() != Some(&"default") {
            continue;
        }
        let Some(pos) = tokens.iter().position(|t| *t == "dev") else {
            continue;
        };
        let raw = tokens.get(pos + 1)?;
        let name = raw.split('@').next().unwrap_or(raw);
        if valid_iface(name) {
            return Some(name.to_string());
        }
    }
    None
}

fn valid_iface(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b':'))
}

/// `nft -j list table inet veyl_meter` → the interface our rule matches and
/// its byte counter.
pub fn parse_counter(json: &str) -> Option<(String, u64)> {
    let value: Value = serde_json::from_str(json).ok()?;
    for entry in value.get("nftables")?.as_array()? {
        let Some(rule) = entry.get("rule") else {
            continue;
        };
        let Some(expr) = rule.get("expr").and_then(Value::as_array) else {
            continue;
        };
        let mut iface = None;
        let mut bytes = None;
        for item in expr {
            if let Some(counter) = item.get("counter") {
                bytes = counter.get("bytes").and_then(Value::as_u64);
            }
            if let Some(m) = item.get("match") {
                if m.pointer("/left/meta/key").and_then(Value::as_str) == Some("oifname") {
                    iface = m.get("right").and_then(Value::as_str).map(str::to_string);
                }
            }
        }
        if let (Some(iface), Some(bytes)) = (iface, bytes) {
            return Some((iface, bytes));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{ControlError, DesiredState, ReportRequest, TrafficAck};
    use crate::test_support::FakeHost;
    use async_trait::async_trait;

    #[derive(Default)]
    struct RecordingControl {
        reports: Mutex<Vec<(u64, u64)>>,
        fail: Mutex<bool>,
        /// Record the report, then fail the request: the control plane counted
        /// it but the agent never sees the 2xx.
        lose_response: Mutex<bool>,
        /// The control plane says the server row is destroyed (409).
        destroyed: Mutex<bool>,
        /// Acknowledge with `deduped: true`: the bytes were not billed.
        deduped: Mutex<bool>,
        /// Answer with this HTTP status and body instead of a normal ack.
        pending_status: Mutex<Option<(u16, String)>>,
        /// Never answer: models a control plane that is slow, or reachable but
        /// hung, while the node is trying to shut down.
        hang: Mutex<bool>,
    }

    #[async_trait]
    impl ControlApi for RecordingControl {
        async fn report(&self, _body: &ReportRequest) -> Result<(), ControlError> {
            Ok(())
        }

        async fn desired_state(&self) -> Result<DesiredState, ControlError> {
            Err(ControlError::Transport("not used in this test".into()))
        }

        async fn traffic(&self, seq: u64, delta_bytes: u64) -> Result<TrafficAck, ControlError> {
            if *self.hang.lock().unwrap() {
                std::future::pending::<()>().await;
            }
            if *self.destroyed.lock().unwrap() {
                return Err(ControlError::Status {
                    status: 409,
                    body: r#"{"ok":false,"reason":"server_destroyed"}"#.into(),
                });
            }
            if let Some((status, body)) = self.pending_status.lock().unwrap().clone() {
                return Err(ControlError::Status { status, body });
            }
            if *self.lose_response.lock().unwrap() {
                self.reports.lock().unwrap().push((seq, delta_bytes));
                return Err(ControlError::Transport("response lost".into()));
            }
            if *self.fail.lock().unwrap() {
                return Err(ControlError::Transport("offline".into()));
            }
            self.reports.lock().unwrap().push((seq, delta_bytes));
            Ok(TrafficAck {
                deduped: *self.deduped.lock().unwrap(),
            })
        }
    }

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-traffic-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn params(report_bytes: u64) -> TrafficConfig {
        TrafficConfig {
            read_secs: 30,
            save_secs: 300,
            report_bytes,
        }
    }

    fn nft_json(iface: &str, bytes: u64) -> String {
        format!(
            r#"{{"nftables":[{{"metainfo":{{"version":"1.0.9","release_name":"x"}}}},{{"table":{{"family":"inet","name":"veyl_meter"}}}},{{"chain":{{"family":"inet","table":"veyl_meter","name":"out","type":"filter","hook":"output","prio":0,"policy":"accept"}}}},{{"rule":{{"family":"inet","table":"veyl_meter","chain":"out","expr":[{{"match":{{"op":"==","left":{{"meta":{{"key":"oifname"}}}},"right":"{iface}"}}}},{{"counter":{{"packets":7,"bytes":{bytes}}}}}]}}}}]}}"#
        )
    }

    /// Verbatim `nft -j list tables` from a real node (nft 1.0.9, "Old Doc
    /// Yak #3"); see `agent/docs/traffic-metering.md` §5.
    fn nft_tables_json() -> String {
        r#"{"nftables": [{"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}}, {"table": {"family": "inet", "name": "veyl_meter", "handle": 1}}]}"#.to_string()
    }

    fn nft_calls(host: &FakeHost) -> Vec<Vec<String>> {
        host.commands()
            .into_iter()
            .filter(|(program, _)| program == "nft")
            .map(|(_, args)| args)
            .collect()
    }

    /// Verbatim `nft -j list table` from a real node for a table with nothing
    /// in it (an interrupted rebuild stopped right after `add table`).
    fn nft_bare_table_json() -> String {
        r#"{"nftables": [{"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}}, {"table": {"family": "inet", "name": "veyl_meter", "handle": 7}}]}"#.to_string()
    }

    /// Verbatim `nft -j list table` from a real node for a table that holds a
    /// chain but no rule (the rebuild died before `add rule`).
    fn nft_chain_only_json() -> String {
        r#"{"nftables": [{"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}}, {"table": {"family": "inet", "name": "veyl_meter", "handle": 7}}, {"chain": {"family": "inet", "table": "veyl_meter", "name": "out", "handle": 1, "type": "filter", "hook": "output", "prio": 0, "policy": "accept"}}]}"#.to_string()
    }

    fn setup(name: &str) -> (PathBuf, Arc<FakeHost>, Arc<RecordingControl>) {
        let dir = tmpdir(name);
        let host = Arc::new(FakeHost::new());
        host.set_command_output(
            "ip",
            0,
            "default via 10.0.0.1 dev ens3 proto dhcp src 10.0.0.5 metric 100\n",
            "",
        );
        let control = Arc::new(RecordingControl::default());
        (dir, host, control)
    }

    /// How many times the counter table was (re)created. One rebuild issues
    /// three `nft add` calls (table, chain, rule); only the table one counts.
    fn rebuilds(host: &FakeHost) -> usize {
        host.commands()
            .into_iter()
            .filter(|(program, args)| {
                program == "nft"
                    && args.first().map(String::as_str) == Some("add")
                    && args.get(1).map(String::as_str) == Some("table")
            })
            .count()
    }

    fn nft_health(meter: &TrafficMeter) -> crate::health::HealthEntry {
        meter
            .health()
            .entries()
            .into_iter()
            .find(|(key, _)| *key == crate::health::HealthKey::NftRead)
            .map(|(_, entry)| entry)
            .expect("nft_read is a wired key")
    }

    #[tokio::test]
    async fn accumulates_deltas_and_reports_at_the_threshold() {
        let (dir, host, control) = setup("accumulate");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_060), ""),
                (0, &nft_json("ens3", 1_160), ""),
            ],
        );
        let store = TrafficStore::new(dir.join("traffic.json"));
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            store.path().to_path_buf(),
            params(100),
            Arc::new(Health::new()),
        );

        // First tick seeds the baseline: the counter is not a delta.
        meter.tick(1_000).await;
        assert!(control.reports.lock().unwrap().is_empty());
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 0);

        meter.tick(1_030).await;
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 60);
        assert!(control.reports.lock().unwrap().is_empty());

        meter.tick(1_060).await;
        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 160)],
            "one report with the whole pending batch"
        );
        let state = store.load().unwrap().unwrap();
        assert_eq!(state.pending_bytes, 0);
        assert_eq!(state.seq, 1_001);
        assert_eq!(state.last_ok_at, 1_060);
        assert_eq!(state.counter_last, 1_160);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_counter_that_went_backwards_counts_the_new_value() {
        let (dir, host, control) = setup("reset");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 5_000), ""),
                (0, &nft_json("ens3", 6_000), ""),
                // Table was recreated: the counter starts over.
                (0, &nft_json("ens3", 200), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // baseline 5000
        meter.tick(1_030).await; // +1000
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 1_000);
        meter.tick(1_060).await; // reset to 200 → +200
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 1_200);
        assert_eq!(state.counter_last, 200);
        assert!(control.reports.lock().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_missing_state_file_uses_the_counter_as_the_new_baseline() {
        let (dir, host, control) = setup("missing");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 5_000), ""),
                // Idle for longer than the report window: a zero-byte report
                // still goes out (the control plane pools allowances per row).
                (0, &nft_json("ens3", 5_000), ""),
                (0, &nft_json("ens3", 5_300), ""),
            ],
        );
        let store = TrafficStore::new(dir.join("traffic.json"));
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            store.path().to_path_buf(),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        let seeded = store.load().unwrap().unwrap();
        assert_eq!(
            seeded.counter_last, 5_000,
            "the current counter is the baseline, not a delta"
        );
        assert_eq!(seeded.pending_bytes, 0);
        assert_eq!(seeded.seq, 1_000, "seq is seeded from the clock");

        meter.tick(1_000 + REPORT_IDLE_SECS).await;
        // The doc's algorithm reports on the idle window even with nothing
        // pending: the control plane needs the row, not the bytes.
        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 0)]);
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 0);
        assert_eq!(meter.snapshot().unwrap().seq, 1_001);
        assert_eq!(meter.snapshot().unwrap().last_ok_at, 1_000 + REPORT_IDLE_SECS);

        meter.tick(1_000 + REPORT_IDLE_SECS + 30).await;
        // Below the byte threshold and inside a fresh idle window: wait.
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 300);
        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 0)]);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_report_resends_the_frozen_batch() {
        let (dir, host, control) = setup("retry");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_200), ""),
                (0, &nft_json("ens3", 1_250), ""),
            ],
        );
        let store = TrafficStore::new(dir.join("traffic.json"));
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            store.path().to_path_buf(),
            params(100),
            Arc::new(Health::new()),
        );
        *control.fail.lock().unwrap() = true;

        meter.tick(1_000).await; // baseline
        meter.tick(1_030).await; // +200 → the batch is frozen, the request fails
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 200, "nothing is lost on failure");
        assert_eq!(state.seq, 1_000, "seq is only advanced by a 2xx");
        assert_eq!(state.last_ok_at, 1_000);
        assert_eq!(
            state.pending_attempt,
            Some(PendingAttempt {
                seq: 1_000,
                bytes: 200
            }),
            "the attempted batch is written before the request goes out"
        );
        assert_eq!(
            store.load().unwrap().unwrap().pending_attempt,
            state.pending_attempt,
            "the attempt survives a crash mid-send"
        );
        assert!(control.reports.lock().unwrap().is_empty());

        *control.fail.lock().unwrap() = false;
        meter.tick(1_060).await; // +50 → resend the frozen 200, not 250
        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 200)]);
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 50, "the new 50 bytes are kept");
        assert_eq!(state.seq, 1_001);
        assert_eq!(state.pending_attempt, None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_lost_response_does_not_block_the_bytes_that_follow_it() {
        let (dir, host, control) = setup("lost-response");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
                (0, &nft_json("ens3", 1_150), ""),
                (0, &nft_json("ens3", 1_250), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // baseline
        *control.lose_response.lock().unwrap() = true;
        meter.tick(1_030).await; // +100 → counted by the control plane, 2xx lost
        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 100)]);
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 100);

        *control.lose_response.lock().unwrap() = false;
        meter.tick(1_060).await; // +50 → same seq, same 100 bytes
        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 100), (1_000, 100)],
            "the retry is the duplicate the control plane dedupes"
        );
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 50, "the 50 new bytes are not lost");
        assert_eq!(state.seq, 1_001);

        meter.tick(1_090).await; // +100 → only the bytes after the ack
        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 100), (1_000, 100), (1_001, 150)]
        );
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn seq_increases_by_one_per_accepted_report() {
        let (dir, host, control) = setup("seq");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 0), ""),
                (0, &nft_json("ens3", 500), ""),
                (0, &nft_json("ens3", 1_000), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        meter.tick(1_030).await;
        meter.tick(1_060).await;
        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 500), (1_001, 500)]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_nft_read_is_not_mistaken_for_a_missing_table() {
        let (dir, host, control) = setup("broken-nft");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                // The read fails, but the JSON listing shows the table is there.
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // baseline 1_000
        meter.tick(1_030).await; // unreadable → this window is skipped
        meter.tick(1_060).await; // still unreadable

        let state = meter.snapshot().unwrap();
        assert_eq!(state.counter_last, 1_000, "the counter is left alone");
        assert_eq!(state.pending_bytes, 0);
        assert_eq!(
            rebuilds(&host),
            0,
            "a broken read must never recreate the table"
        );
        assert!(control.reports.lock().unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn an_unparsable_counter_is_an_error_not_a_reset() {
        let (dir, host, control) = setup("unparsable");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 5_000), ""),
                // Exit 0 but no rule we can read: a parser that broke, not a
                // node that has never been set up.
                (0, r#"{"nftables":[]}"#, ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        meter.tick(1_030).await;

        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.counter_last, 5_000,
            "an unreadable counter is not a zero counter"
        );
        assert_eq!(state.pending_bytes, 0);
        assert_eq!(rebuilds(&host), 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_missing_table_is_rebuilt_once() {
        let (dir, host, control) = setup("missing-table");
        host.queue_command_outputs(
            "nft",
            &[
                // First window: the table is not there.
                (1, "", "No such file or directory"),
                // `nft -j list tables` agrees: only metainfo.
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                (0, "table inet filter\n", ""),
                // The rebuild issues four calls of its own: delete, add table,
                // add chain, add rule.
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                // After the rebuild the counter starts from zero and then grows.
                (0, &nft_json("ens3", 500), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        // The window that creates the table is a failed read, not a zero one.
        meter.tick(1_000).await;
        assert!(meter.snapshot().is_none(), "a rebuild is not a reading");
        assert_eq!(rebuilds(&host), 1);

        // The next window reads the fresh counter and adopts it as the
        // baseline: whatever flowed before this point is not counted. That loss
        // is bounded by one window and only happens on the first install.
        // The reading is deliberately non-zero so this cannot pass by accident
        // when the baseline would have been zero anyway.
        meter.tick(1_030).await;
        assert_eq!(rebuilds(&host), 1, "the next window must not rebuild again");
        let state = meter.snapshot().unwrap();
        assert_eq!(state.counter_last, 500);
        assert_eq!(
            state.pending_bytes, 0,
            "the first window after the rebuild is adopted as the baseline"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_json_listing_that_names_the_table_is_not_missing() {
        let (dir, host, _control) = setup("json-present");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none(), "a broken read is not a reading");
        assert_eq!(rebuilds(&host), 0, "a listed table is never recreated");
        let calls = nft_calls(&host);
        assert_eq!(calls.len(), 2, "the text listing is not consulted");
        assert_eq!(calls[1], vec!["-j", "list", "tables"]);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_json_listing_without_the_table_falls_back_to_text_and_rebuilds() {
        let (dir, host, _control) = setup("json-absent");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                (0, "table inet filter\n", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none(), "a rebuild is not a reading");
        assert_eq!(rebuilds(&host), 1, "both listings agree the table is gone");
        let calls = nft_calls(&host);
        assert_eq!(
            calls.len(),
            7,
            "read + JSON listing + text listing + 4 rebuilds"
        );
        assert_eq!(calls[1], vec!["-j", "list", "tables"]);
        assert_eq!(calls[2], vec!["list", "tables"]);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_json_listing_with_no_text_table_is_missing() {
        let (dir, host, _control) = setup("json-list-failed");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (1, "", "unknown option -- -j"),
                (0, "table inet filter\n", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none());
        assert_eq!(rebuilds(&host), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_json_listing_with_a_text_table_is_broken() {
        let (dir, host, _control) = setup("text-present");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (1, "", "unknown option -- -j"),
                (0, "table inet filter\ntable inet veyl_meter\n", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none());
        assert_eq!(rebuilds(&host), 0, "the text fallback saw the table");
        assert_eq!(nft_calls(&host).len(), 3);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn an_explicit_json_absence_with_an_unusable_text_listing_is_missing() {
        let (dir, host, _control) = setup("json-absent-text-failed");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                // The JSON listing parsed and explicitly has no table for us.
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                // The text listing cannot be used at all. JSON is the only
                // signal left, and it said "not there".
                (1, "", "Operation not permitted"),
                // The rebuild issues four calls of its own: delete, add table,
                // add chain, add rule.
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none(), "a rebuild is not a reading");
        assert_eq!(
            rebuilds(&host),
            1,
            "an explicit JSON absence is enough to rebuild even when the text listing fails"
        );
        assert_eq!(nft_calls(&host).len(), 7);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_table_in_another_family_is_not_ours() {
        let (dir, host, _control) = setup("wrong-family");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (
                    0,
                    r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},{"table":{"family":"ip","name":"veyl_meter"}}]}"#,
                    "",
                ),
                (0, "table inet filter\n", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none());
        assert_eq!(rebuilds(&host), 1, "`table ip` is a different table");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_non_json_listing_falls_back_to_the_text_check() {
        let (dir, host, _control) = setup("not-json");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                // Exit 0 but not JSON: the fallback has to answer.
                (0, "table inet veyl_meter\n", ""),
                (0, "table inet veyl_meter\n", ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            Arc::new(RecordingControl::default()),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert!(meter.snapshot().is_none());
        assert_eq!(rebuilds(&host), 0);
        assert_eq!(nft_calls(&host).len(), 3);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_stale_interface_is_a_failed_window_not_a_zero_reading() {
        let (dir, host, control) = setup("stale-iface");
        host.queue_command_outputs(
            "ip",
            &[
                (
                    0,
                    "default via 10.0.0.1 dev ens3 proto dhcp src 10.0.0.5 metric 100\n",
                    "",
                ),
                (
                    0,
                    "default via 10.0.0.1 dev eth0 proto dhcp src 10.0.0.6 metric 100\n",
                    "",
                ),
                (
                    0,
                    "default via 10.0.0.1 dev eth0 proto dhcp src 10.0.0.6 metric 100\n",
                    "",
                ),
            ],
        );
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                // The default route moved, but the rule still counts ens3.
                (0, &nft_json("ens3", 1_000), ""),
                // The rebuild issues four calls of its own: delete, add table,
                // add chain, add rule.
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                // The rebuilt table counts the new interface from zero.
                (0, &nft_json("eth0", 700), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // baseline 1_000 on ens3
        meter.tick(1_030).await; // stale interface → rebuild → failed window

        assert_eq!(rebuilds(&host), 1);
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 0);
        assert_eq!(
            state.counter_last, 1_000,
            "a rebuild is not a reading, so the baseline is untouched"
        );

        meter.tick(1_060).await;
        assert_eq!(
            meter.snapshot().unwrap().pending_bytes,
            700,
            "700 < 1_000, so the negative-delta branch carries the whole new counter"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn failed_reports_are_counted_and_cleared_by_the_next_success() {
        let (dir, host, control) = setup("recovery");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_200), ""),
                (0, &nft_json("ens3", 1_250), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        *control.fail.lock().unwrap() = true;
        meter.tick(1_000).await; // baseline
        meter.tick(1_030).await; // +200 → the report fails
        assert_eq!(meter.report_failures(), 1);

        *control.fail.lock().unwrap() = false;
        meter.tick(1_060).await; // the frozen batch goes through
        assert_eq!(
            meter.report_failures(),
            0,
            "a 2xx clears the counter that drives the recovery log line"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_skipped_window_is_recovered_by_the_next_successful_read() {
        let (dir, host, control) = setup("skip-recovers");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
                (0, &nft_json("ens3", 1_600), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // baseline 1_000
        meter.tick(1_030).await; // unreadable: the window is skipped
        assert_eq!(meter.snapshot().unwrap().pending_bytes, 0);

        meter.tick(1_060).await; // 1_600 → the whole segment lands in one delta
        assert_eq!(
            meter.snapshot().unwrap().pending_bytes,
            600,
            "the counter is cumulative, so the skipped window is not lost"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_destroyed_row_does_not_stop_reporting() {
        let (dir, host, control) = setup("destroyed");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_200), ""),
                (0, &nft_json("ens3", 1_350), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        *control.destroyed.lock().unwrap() = true;
        meter.tick(1_000).await; // baseline
        meter.tick(1_030).await; // +200 → 409

        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 200, "the batch is kept");
        assert_eq!(state.seq, 1_000, "a 409 does not advance the sequence");
        assert_eq!(meter.report_failures(), 1);
        assert!(control.reports.lock().unwrap().is_empty());

        // The control plane's records disagree with reality and the machine is
        // still serving, so the next window must try again instead of going
        // quiet forever.
        *control.destroyed.lock().unwrap() = false;
        meter.tick(1_060).await;

        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 200)]);
        assert_eq!(meter.report_failures(), 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn an_interrupted_rebuild_is_recreated_instead_of_wedging() {
        let (dir, host, control) = setup("incomplete");
        host.queue_command_outputs(
            "nft",
            &[
                // A previous rebuild died right after `add table`.
                (0, &nft_bare_table_json(), ""),
                // The rebuild issues four calls of its own.
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                // Then the table reads normally.
                (0, &nft_json("ens3", 400), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await; // incomplete → recreate → failed window
        assert_eq!(rebuilds(&host), 1, "an incomplete table must be recreated");
        assert!(meter.snapshot().is_none());

        meter.tick(1_030).await;
        assert_eq!(rebuilds(&host), 1, "and only once");
        assert_eq!(meter.snapshot().unwrap().counter_last, 400);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_table_with_a_chain_but_no_rule_is_also_recreated() {
        let (dir, host, control) = setup("chain-only");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_chain_only_json(), ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, &nft_json("ens3", 500), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        assert_eq!(rebuilds(&host), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn an_unknown_json_schema_is_never_treated_as_an_empty_table() {
        // Same shape, but a schema version we have not verified. Recreating on
        // this would destroy a table that may well be counting traffic.
        let json = nft_bare_table_json().replace(r#""json_schema_version": 1"#, r#""json_schema_version": 2"#);
        let (dir, host, control) = setup("schema-gate");
        host.queue_command_outputs("nft", &[(0, &json, "")]);
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;

        assert_eq!(rebuilds(&host), 0, "an unknown schema must never rebuild");
        assert!(meter.snapshot().is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn incomplete_tables_are_recognised() {
        assert!(table_is_incomplete(&nft_bare_table_json()));
        assert!(table_is_incomplete(&nft_chain_only_json()));
        assert!(!table_is_incomplete(&nft_json("ens3", 1)), "a rule means real data");
        let rule_without_counter = r#"{"nftables":[{"metainfo":{"json_schema_version":1}},{"table":{"family":"inet","name":"veyl_meter"}},{"rule":{"family":"inet","table":"veyl_meter","chain":"out","expr":[{"match":{"op":"==","left":{"meta":{"key":"oifname"}},"right":"eth0"}}]}}]}"#;
        assert!(
            !table_is_incomplete(rule_without_counter),
            "any rule blocks the rebuild, even one we cannot read a counter from"
        );
        assert!(!table_is_incomplete("not json"));
        assert!(!table_is_incomplete(r#"{"nftables":[]}"#), "no metainfo, no gate");
        assert!(
            !table_is_incomplete(&nft_bare_table_json().replace("veyl_meter", "someone_else")),
            "not our table"
        );
    }

    #[test]
    fn the_table_listing_is_recognised() {
        assert!(lists_table("table inet filter\ntable inet veyl_meter\n"));
        assert!(!lists_table("table inet filter\n"));
        assert!(!lists_table(""));
        assert!(!lists_table("table ip veyl_meter\n"));
    }

    #[test]
    fn the_json_table_listing_is_recognised() {
        assert_eq!(json_lists_table(&nft_tables_json()), Some(true));
        assert_eq!(
            json_lists_table(r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#),
            Some(false)
        );
        assert_eq!(
            json_lists_table(r#"{"nftables":[{"table":{"family":"ip","name":"veyl_meter"}}]}"#),
            Some(false)
        );
        assert_eq!(
            json_lists_table(r#"{"nftables":[{"table":{"family":"inet","name":"other"}}]}"#),
            Some(false)
        );
        // Anything that is not the shape we expect must let the caller fall
        // back to the text listing rather than claim the table is absent.
        assert_eq!(json_lists_table("table inet veyl_meter\n"), None);
        assert_eq!(json_lists_table(""), None);
        assert_eq!(json_lists_table("{}"), None);
        assert_eq!(json_lists_table(r#"{"nftables":"nope"}"#), None);
    }

    #[test]
    fn log_snippets_are_bounded() {
        assert_eq!(snippet("  \n"), "");
        assert_eq!(snippet("abc"), "abc");
        let long = "x".repeat(500);
        let out = snippet(&long);
        assert_eq!(out.chars().count(), 121, "120 chars plus the ellipsis");
        assert!(out.ends_with('…'));
    }

    #[test]
    fn default_route_interface_is_parsed_not_assumed() {
        assert_eq!(
            parse_default_iface("default via 10.0.0.1 dev ens3 proto dhcp src 10.0.0.5\n")
                .as_deref(),
            Some("ens3")
        );
        assert_eq!(
            parse_default_iface(
                "10.0.0.0/24 dev ens3 proto kernel scope link src 10.0.0.5\ndefault via 10.0.0.1 dev eth0 metric 100\n"
            )
            .as_deref(),
            Some("eth0")
        );
        assert_eq!(
            parse_default_iface("default via 10.0.0.1 dev veth1a@if2 proto dhcp\n").as_deref(),
            Some("veth1a")
        );
        assert_eq!(parse_default_iface(""), None);
        assert_eq!(parse_default_iface("default via 10.0.0.1 proto dhcp\n"), None);
    }

    #[test]
    fn counter_is_read_from_the_json_rule() {
        assert_eq!(
            parse_counter(&nft_json("ens3", 4_294_967_296)),
            Some(("ens3".to_string(), 4_294_967_296))
        );
        assert_eq!(parse_counter("not json"), None);
        assert_eq!(parse_counter(r#"{"nftables":[]}"#), None);
    }

    /// Verbatim `nft -j list table inet veyl_meter` captured on node
    /// `veyl-iiIXYokol5Ss` (nft 1.0.9, "Old Doc Yak #3"), 2026-11-27.
    /// `nft_json()` stays as the arbitrary-bytes fixture the other tests use;
    /// this one only pins the shape a real host produces.
    const REAL_TABLE_JSON: &str = r#"{"nftables": [{"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}}, {"table": {"family": "inet", "name": "veyl_meter", "handle": 1}}, {"chain": {"family": "inet", "table": "veyl_meter", "name": "out", "handle": 1, "type": "filter", "hook": "output", "prio": 0, "policy": "accept"}}, {"rule": {"family": "inet", "table": "veyl_meter", "chain": "out", "handle": 2, "expr": [{"match": {"op": "==", "left": {"meta": {"key": "oifname"}}, "right": "eth0"}}, {"counter": {"packets": 3083298, "bytes": 2935574562}}]}}]}"#;

    #[test]
    fn a_counter_read_from_a_real_node_parses() {
        assert_eq!(
            parse_counter(REAL_TABLE_JSON),
            Some(("eth0".to_string(), 2_935_574_562))
        );
    }

    #[test]
    fn a_default_route_from_a_real_node_parses() {
        assert_eq!(
            parse_default_iface("default via 146.190.144.1 dev eth0 proto static\n").as_deref(), // secret-scan:allow 测试夹具
            Some("eth0")
        );
    }

    #[tokio::test]
    async fn read_failures_are_counted_and_cleared_by_the_next_success() {
        let (dir, host, control) = setup("read-health");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),  // baseline
                (1, "", "Operation not permitted"), // the read fails ...
                (0, &nft_tables_json(), ""),        // ... but the table exists: Broken
                (0, &nft_json("ens3", 2_000), ""),  // recovery
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        let state = meter.snapshot().unwrap();
        assert_eq!(state.last_read_at, 1_000, "the first reading is stamped");
        assert_eq!(state.consecutive_read_failures, 0);

        meter.tick(1_030).await;
        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.consecutive_read_failures, 1,
            "a failed window is counted"
        );
        assert_eq!(
            state.last_read_at, 1_000,
            "the timestamp only moves on a successful read"
        );

        meter.tick(1_060).await;
        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.consecutive_read_failures, 0,
            "the next success clears the run"
        );
        assert_eq!(state.last_read_at, 1_060);

        let entry = meter
            .health()
            .entries()
            .into_iter()
            .find(|(key, _)| *key == crate::health::HealthKey::NftRead)
            .map(|(_, entry)| entry)
            .unwrap();
        assert_eq!(entry.count, 0, "the recovery clears the failed window");
        assert_eq!(entry.last_at, 0, "no failure time is left to colour on");
        assert!(entry.last_error.is_empty());
        assert_eq!(entry.last_ok_at, 1_060, "the successful read is stamped");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_restarted_node_still_reports_the_persisted_last_read() {
        let (dir, host, control) = setup("restart-status");
        TrafficStore::new(dir.join("traffic.json"))
            .save(&TrafficState {
                counter_last: 7_000,
                pending_bytes: 512,
                last_saved_at: 900,
                last_ok_at: 870,
                last_read_at: 900,
                seq: 42,
                ..TrafficState::default()
            })
            .unwrap();

        // Every window of the new process fails: the table exists but is
        // unreadable (a real outage, not a missing table).
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        let status = meter
            .status()
            .expect("the persisted state is still reported");
        assert!(!status.observed, "no read has succeeded in this process");
        assert_eq!(
            status.state.last_read_at, 900,
            "a long outage must not look like a cold start"
        );
        assert!(
            meter.snapshot().is_none(),
            "the fallback is read-only; the file is not adopted as a baseline"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn creating_the_table_is_maintenance_not_a_read_failure() {
        let (dir, host, control) = setup("first-install-health");
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "No such file or directory"),
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                (0, "table inet filter\n", ""),
                // The rebuild: delete, add table, add chain, add rule.
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, &nft_json("ens3", 500), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        assert_eq!(rebuilds(&host), 1);
        let entry = nft_health(&meter);
        assert_eq!(entry.count, 0, "creating the table is not a failed read");
        assert_eq!(entry.last_at, 0);
        assert!(meter.snapshot().is_none(), "a repair is not a reading");

        meter.tick(1_030).await;
        let entry = nft_health(&meter);
        assert_eq!(entry.count, 0);
        assert_eq!(entry.last_ok_at, 1_030, "the first real read is stamped");
        assert_eq!(
            meter.status().expect("the read seeded the state").rebuilds,
            0,
            "creating the table on a cold node is an install, not a rebuild"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_old_state_file_without_the_read_fields_still_loads() {
        let json =
            r#"{"counter_last":5,"pending_bytes":7,"last_saved_at":1,"last_ok_at":2,"seq":3}"#;
        let state: TrafficState = serde_json::from_str(json).unwrap();
        assert_eq!(state.counter_last, 5);
        assert_eq!(state.last_read_at, 0, "serde(default) covers an old file");
        assert_eq!(state.consecutive_read_failures, 0);

        let dir = tmpdir("state-old");
        let store = TrafficStore::new(dir.join("traffic.json"));
        std::fs::write(store.path(), json).unwrap();
        assert!(matches!(store.load_state(), StateLoad::Loaded(_)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_run_of_read_failures_does_not_survive_a_restart() {
        let state = TrafficState {
            last_read_at: 42,
            consecutive_read_failures: 7,
            ..TrafficState::default()
        };
        let json = serde_json::to_value(&state).unwrap();
        assert!(
            json.get("consecutive_read_failures").is_none(),
            "a run belongs to one process; a restart must not inherit it"
        );
        assert_eq!(
            json["last_read_at"], 42,
            "the timestamp stays useful across restarts"
        );

        let back: TrafficState = serde_json::from_value(json).unwrap();
        assert_eq!(back.consecutive_read_failures, 0);
        assert_eq!(back.last_read_at, 42);
    }

    #[tokio::test]
    async fn probe_retries_a_cold_node_until_the_table_reads() {
        let (dir, host, _control) = setup("probe-cold");
        host.queue_command_outputs(
            "nft",
            &[
                // First round: the table is not there, so `read_counter`
                // creates it and reports the window as a failure.
                (1, "", "No such file or directory"),
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                (0, "table inet filter\n", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                // Second round: the freshly created counter reads.
                (0, &nft_json("ens3", 500), ""),
            ],
        );

        assert_eq!(probe(host.as_ref()).await.unwrap(), 500);
        assert_eq!(
            rebuilds(&host),
            1,
            "the probe builds the table exactly once"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn probe_gives_up_after_three_failed_rounds() {
        let (dir, host, _control) = setup("probe-broken");
        // Exit 0 with no rule to read: `Broken`, which never rebuilds.
        host.queue_command_outputs("nft", &[(0, "", ""), (0, "", ""), (0, "", "")]);

        assert!(probe(host.as_ref()).await.is_err());
        assert_eq!(rebuilds(&host), 0, "a broken table is never recreated");
        assert_eq!(
            nft_calls(&host).len(),
            3,
            "one read per attempt and no extra commands"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn probe_accepts_a_restored_node_on_the_first_round() {
        let (dir, host, _control) = setup("probe-restored");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 9_000), "")]);

        assert_eq!(probe(host.as_ref()).await.unwrap(), 9_000);
        assert_eq!(rebuilds(&host), 0);
        assert_eq!(
            nft_calls(&host).len(),
            1,
            "no retry after a successful read"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    fn health_entry(meter: &TrafficMeter, key: HealthKey) -> crate::health::HealthEntry {
        meter
            .health()
            .entries()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, entry)| entry)
            .unwrap_or_else(|| panic!("{key:?} is a wired key"))
    }

    #[test]
    fn report_failure_logging_is_rate_limited() {
        // First failure says what broke; then the log goes quiet until the
        // tenth, which escalates once; after that one line per ~30 minutes.
        assert_eq!(report_failure_log(1), FailureLog::First);
        for n in 2..10 {
            assert_eq!(report_failure_log(n), FailureLog::Quiet, "failure {n}");
        }
        assert_eq!(report_failure_log(10), FailureLog::Escalated);
        for n in 11..60 {
            assert_eq!(report_failure_log(n), FailureLog::Quiet, "failure {n}");
        }
        assert_eq!(report_failure_log(60), FailureLog::Periodic);
        assert_eq!(report_failure_log(61), FailureLog::Quiet);
        assert_eq!(report_failure_log(120), FailureLog::Periodic);
    }

    #[tokio::test]
    async fn a_dedupe_on_the_first_send_is_an_incident() {
        let (dir, host, control) = setup("deduped-first-send");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_060), ""),
                (0, &nft_json("ens3", 1_160), ""),
                (0, &nft_json("ens3", 1_260), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        meter.tick(1_030).await;
        // This batch is sent for the first time and the control plane says it
        // did not bill it: it already held a higher seq.
        *control.deduped.lock().unwrap() = true;
        meter.tick(1_060).await;

        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 160)],
            "the batch is sent once"
        );
        assert_eq!(
            meter.snapshot().unwrap().pending_bytes,
            0,
            "a deduped ack is still acknowledged: the batch leaves pending"
        );
        assert_eq!(
            health_entry(&meter, HealthKey::Report).count,
            0,
            "delivery succeeded; only billing did not"
        );
        let deduped = health_entry(&meter, HealthKey::TrafficDeduped);
        assert_eq!(deduped.count, 1, "unbilled bytes must be visible");
        assert!(deduped.last_error.contains("not billed"));

        // A later ordinary ack clears the evidence.
        *control.deduped.lock().unwrap() = false;
        meter.tick(1_090).await;
        let deduped = health_entry(&meter, HealthKey::TrafficDeduped);
        assert_eq!(deduped.count, 0);
        assert_eq!(deduped.last_ok_at, 1_090);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_dedupe_on_a_retry_is_normal() {
        let (dir, host, control) = setup("deduped-retry");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_060), ""),
                (0, &nft_json("ens3", 1_160), ""),
                (0, &nft_json("ens3", 1_260), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(100),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        meter.tick(1_030).await;
        // The first send lands but its response is lost.
        *control.lose_response.lock().unwrap() = true;
        meter.tick(1_060).await;
        // The retry of that same batch is deduped: the first send did bill it.
        *control.lose_response.lock().unwrap() = false;
        *control.deduped.lock().unwrap() = true;
        meter.tick(1_090).await;

        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 160), (1_000, 160)],
            "the retry carries the same frozen batch"
        );
        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.pending_bytes, 100,
            "only the frozen batch is subtracted; bytes read while the retry was pending wait for the next one"
        );
        assert_eq!(state.seq, 1_001);
        assert_eq!(
            health_entry(&meter, HealthKey::Report).count,
            0,
            "a delivered (deduped) retry is a success"
        );
        let deduped = health_entry(&meter, HealthKey::TrafficDeduped);
        assert_eq!(deduped.count, 0, "the bytes were billed by the first send");
        assert_eq!(deduped.last_ok_at, 1_090);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dedupe_logging_is_rate_limited() {
        assert!(dedupe_log(1));
        for n in 2..60 {
            assert!(!dedupe_log(n), "dedupe {n}");
        }
        assert!(dedupe_log(60));
        assert!(!dedupe_log(61));
        assert!(dedupe_log(120));
    }

    #[tokio::test]
    async fn a_state_file_write_failure_is_visible_in_health() {
        let (dir, host, control) = setup("state-save-fail");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;
        let entry = health_entry(&meter, HealthKey::StateWrite);
        assert_eq!(entry.count, 0);
        assert_eq!(
            entry.last_ok_at, 1_000,
            "a successful write records a success and logs nothing"
        );
        assert_eq!(
            health_entry(&meter, HealthKey::StateRead).count,
            0,
            "a write failure must not colour the read row"
        );

        // Turn the directory into a regular file: the next write cannot land.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();
        assert!(!meter.save(1_030));
        let entry = health_entry(&meter, HealthKey::StateWrite);
        assert_eq!(entry.count, 1);
        assert!(entry.last_error.contains("write failed"));
        assert_eq!(health_entry(&meter, HealthKey::StateRead).count, 0);

        let _ = std::fs::remove_file(&dir);
    }

    #[tokio::test]
    async fn an_unreadable_state_file_is_neither_replaced_nor_reported() {
        let (dir, host, control) = setup("state-unreadable");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        // A directory where the file should be: reading fails with an IO error,
        // which is not the same as "no file yet".
        let path = dir.join("traffic.json");
        std::fs::create_dir_all(&path).unwrap();
        let marker = path.join("marker");
        std::fs::write(&marker, b"keep").unwrap();

        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            path.clone(),
            params(1),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        assert!(marker.exists(), "an unreadable path must not be touched");
        assert!(!dir.join("traffic.json.tmp").exists());
        assert!(
            control.reports.lock().unwrap().is_empty(),
            "no baseline, so nothing may be reported"
        );
        assert!(meter.snapshot().is_none(), "no baseline was adopted");
        let entry = health_entry(&meter, HealthKey::StateRead);
        assert_eq!(entry.count, 1);
        assert!(entry.last_error.contains("read failed"));
        assert_eq!(
            health_entry(&meter, HealthKey::StateWrite).count,
            0,
            "an unreadable file is a read-side problem"
        );
        assert!(meter.state_error().is_some());
        assert!(meter.status().is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_corrupt_state_file_is_backed_up_and_replaced() {
        let (dir, host, control) = setup("state-corrupt");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let path = dir.join("traffic.json");
        // Valid JSON missing the required `seq`: not usable, but the numbers
        // can be salvaged for the log.
        std::fs::write(&path, br#"{"counter_last":900,"pending_bytes":77}"#).unwrap();

        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .collect();
        assert_eq!(backups.len(), 1, "the file is moved aside, not overwritten");
        let state = TrafficStore::new(&path).load().unwrap().unwrap();
        assert_eq!(state.counter_last, 1_000);
        assert_eq!(state.seq, 1_000, "a fresh baseline from the clock");
        assert!(
            meter.state_error().is_none(),
            "a fresh baseline clears the last read error"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_save_stops_the_report_until_the_write_lands() {
        let (dir, host, control) = setup("save-blocks-report");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
                (0, &nft_json("ens3", 1_200), ""),
                (0, &nft_json("ens3", 1_300), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        // The directory becomes a regular file: the next save cannot land.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();

        // The batch is frozen, but the attempt cannot be persisted. It must be
        // unfrozen: a restart would otherwise resend a larger batch than the
        // disk knows, and the control plane would dedupe the whole thing.
        meter.tick(1_030).await;
        assert!(control.reports.lock().unwrap().is_empty());
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 100);
        assert!(
            state.pending_attempt.is_none(),
            "an unpersisted freeze is dropped"
        );
        assert_eq!(
            state.last_saved_at, 1_000,
            "a failed save must not move the save timer"
        );

        // The next window is not due for a periodic save, but a fresh freeze
        // still has to be written before it may be sent.
        meter.tick(1_060).await;
        assert!(control.reports.lock().unwrap().is_empty());
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 200);
        assert!(state.pending_attempt.is_none());
        assert_eq!(health_entry(&meter, HealthKey::StateWrite).count, 2);

        // Once the write can land again, the whole pending batch goes out.
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        meter.tick(1_090).await;
        assert_eq!(*control.reports.lock().unwrap(), vec![(1_000, 300)]);
        let state = meter.snapshot().unwrap();
        assert_eq!(state.pending_bytes, 0);
        assert_eq!(state.seq, 1_001);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_resend_is_sent_even_when_a_periodic_save_fails() {
        let (dir, host, control) = setup("save-fails-resend");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
                (0, &nft_json("ens3", 1_200), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            // A 30-second save cadence so the resend window is also a save window.
            TrafficConfig {
                read_secs: 30,
                save_secs: 30,
                report_bytes: 1,
            },
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        // The first send lands on the control plane but its response is lost.
        *control.fail.lock().unwrap() = true;
        meter.tick(1_030).await;
        assert!(
            control.reports.lock().unwrap().is_empty(),
            "the send was not acknowledged"
        );

        // Newer bytes cannot be saved, but the frozen batch is already on disk.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();
        *control.fail.lock().unwrap() = false;
        meter.tick(1_060).await;

        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(1_000, 100)],
            "a persisted batch is resent even though the periodic save failed"
        );
        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.pending_bytes, 100,
            "only the frozen batch was subtracted"
        );
        assert_eq!(state.seq, 1_001);

        let _ = std::fs::remove_file(&dir);
    }

    #[tokio::test]
    async fn a_failed_save_keeps_the_previous_save_time() {
        let (dir, host, control) = setup("save-time");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;
        assert_eq!(meter.snapshot().unwrap().last_saved_at, 1_000);

        // The directory becomes a regular file, so no save can succeed.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();
        assert!(!meter.save(1_030));
        assert_eq!(
            meter.snapshot().unwrap().last_saved_at,
            1_000,
            "only a successful write moves the timer"
        );

        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn a_state_file_missing_required_fields_is_corrupt() {
        let dir = tmpdir("state-required");
        let path = dir.join("traffic.json");
        let store = TrafficStore::new(&path);

        // Missing `seq`: cannot be deduped by the control plane.
        std::fs::write(&path, br#"{"counter_last":5,"pending_bytes":9}"#).unwrap();
        match store.load_state() {
            StateLoad::Corrupt {
                pending_bytes, seq, ..
            } => {
                assert_eq!(pending_bytes, Some(9), "salvaged for the log");
                assert_eq!(seq, None);
            }
            _ => panic!("a file without seq must be corrupt"),
        }

        // Missing `counter_last`: no trustworthy baseline.
        std::fs::write(&path, br#"{"seq":3}"#).unwrap();
        assert!(matches!(store.load_state(), StateLoad::Corrupt { .. }));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_corrupt_state_that_cannot_be_replaced_keeps_the_write_error() {
        let (dir, host, control) = setup("state-corrupt-unwritable");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let path = dir.join("traffic.json");
        std::fs::write(&path, br#"{"counter_last":900,"pending_bytes":77}"#).unwrap();
        // The tmp path is a directory, so writing the new baseline must fail.
        std::fs::create_dir(dir.join("traffic.json.tmp")).unwrap();

        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        let entry = health_entry(&meter, HealthKey::StateWrite);
        assert!(entry.last_error.contains("write failed"));
        assert!(
            meter.state_error().is_some(),
            "a baseline that never reached disk must not look recovered"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn counter_read_failures_are_logged_but_rate_limited() {
        assert_eq!(read_failure_log(1), ReadFailureLog::First);
        assert_eq!(read_failure_log(2), ReadFailureLog::Quiet);
        assert_eq!(read_failure_log(60), ReadFailureLog::Periodic);
        assert_eq!(read_failure_log(61), ReadFailureLog::Quiet);
    }

    #[tokio::test]
    async fn read_failures_are_counted_even_without_a_baseline() {
        let (dir, host, control) = setup("read-failures-no-state");
        // 没有基线也照样累计：否则 state 一直是 None，日志会永远停在「首次」。
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
                (1, "", "Operation not permitted"),
                (0, &nft_tables_json(), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host,
            control,
            dir.join("traffic.json"),
            params(1_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        meter.tick(1_030).await;

        assert!(meter.snapshot().is_none(), "no baseline was ever adopted");
        assert_eq!(meter.read_failures(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_failures_are_logged_but_rate_limited() {
        assert_eq!(save_failure_log(1), FailureLog::First);
        assert_eq!(save_failure_log(2), FailureLog::Quiet);
        assert_eq!(save_failure_log(60), FailureLog::Periodic);
        assert_eq!(save_failure_log(61), FailureLog::Quiet);
    }

    #[test]
    fn the_metering_error_is_short_enough_for_the_page() {
        let (dir, host, control) = setup("state-error-limit");
        let meter = TrafficMeter::new(
            host,
            control,
            dir.join("traffic.json"),
            params(1_000),
            Arc::new(Health::new()),
        );
        meter.set_state_error(Some("x".repeat(500)));
        let shown = meter.state_error().unwrap();
        assert!(
            shown.chars().count() <= MAX_STATE_ERROR_CHARS + 1,
            "the ellipsis adds one character"
        );
        assert!(shown.ends_with('…'));
        // Nothing set means nothing reported, not an empty string.
        meter.set_state_error(None);
        assert!(meter.state_error().is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_read_failure_logging_is_rate_limited() {
        let logged: Vec<u32> = (1..=61)
            .filter(|n| state_error_log(*n) != StateErrorLog::Quiet)
            .collect();
        assert_eq!(
            logged,
            vec![1, 60],
            "the first failure, then one line every 60 windows (~30 minutes)"
        );
        assert_eq!(state_error_log(1), StateErrorLog::Error);
        assert_eq!(state_error_log(60), StateErrorLog::Periodic);
        assert_eq!(state_error_log(61), StateErrorLog::Quiet);
        assert_eq!(state_error_log(120), StateErrorLog::Periodic);
    }

    #[test]
    fn a_readable_state_file_clears_the_failure_count() {
        let (dir, host, control) = setup("state-readable-again");
        let meter = TrafficMeter::new(
            host,
            control,
            dir.join("traffic.json"),
            params(1),
            Arc::new(Health::new()),
        );
        meter.note_state_read_failure(1_000, "boom");
        meter.note_state_read_failure(1_030, "boom");
        assert_eq!(meter.state_read_failures(), 2);
        meter.note_state_read_ok();
        assert_eq!(meter.state_read_failures(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_rebuild_tracker_counts_and_stamps() {
        let mut tracker = RebuildTracker::default();
        assert_eq!(tracker.note(1_000), 1);
        assert_eq!(tracker.note(1_100), 2);
        assert_eq!(tracker.note(1_200), 3);
        assert_eq!(tracker.note(4_000), 4, "no window: the count keeps going");
        assert_eq!(tracker.count, 4);
        assert_eq!(tracker.last_at, 4_000);
    }

    #[test]
    fn the_first_three_rebuilds_are_logged_and_the_rest_are_quiet() {
        assert_eq!(rebuild_log(1), RebuildLog::Warn);
        assert_eq!(rebuild_log(2), RebuildLog::Warn);
        assert_eq!(rebuild_log(3), RebuildLog::WarnAndError);
        for n in 4..100 {
            assert_eq!(rebuild_log(n), RebuildLog::Quiet, "rebuild {n}");
        }
    }

    #[tokio::test]
    async fn the_status_view_carries_the_rebuild_counters() {
        let (dir, host, control) = setup("rebuild-status");
        host.queue_command_outputs(
            "nft",
            &[
                // A normal read first, so the table is established and a later
                // repair really does reset a counter we were using.
                (0, &nft_json("ens3", 1_000), ""),
                (1, "", "No such file or directory"),
                (0, r#"{"nftables":[{"metainfo":{"version":"1.0.9"}}]}"#, ""),
                (0, "table inet filter\n", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, "", ""),
                (0, &nft_json("ens3", 500), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            dir.join("traffic.json"),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        // The table vanished after we were reading it: this is a rebuild.
        meter.tick(1_030).await;
        meter.tick(1_060).await;
        let status = meter.status().expect("the counter was read");
        assert_eq!(status.rebuilds, 1);
        assert_eq!(status.last_rebuild_at, 1_030);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The design's whole reason for freezing `(seq, bytes)`: a crash between
    /// "attempt saved" and "ack processed" must resend exactly that batch, and
    /// only subtract it, even though the counter kept growing meanwhile.
    #[tokio::test]
    async fn a_restored_meter_resends_the_frozen_batch_unchanged() {
        let (dir, host, control) = setup("crash-resend");
        let path = dir.join("traffic.json");
        let saved = TrafficState {
            counter_last: 1_000,
            pending_bytes: 500,
            last_saved_at: 1_000,
            last_ok_at: 900,
            last_read_at: 1_000,
            consecutive_read_failures: 0,
            seq: 42,
            pending_attempt: Some(PendingAttempt {
                seq: 42,
                bytes: 500,
            }),
        };
        TrafficStore::new(&path).save(&saved).unwrap();
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_100), "")]);

        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            path.clone(),
            params(1_000_000),
            Arc::new(Health::new()),
        );
        meter.tick(1_030).await;

        assert_eq!(
            *control.reports.lock().unwrap(),
            vec![(42, 500)],
            "the frozen seq and bytes are resent, not the grown pending total"
        );
        let state = meter.snapshot().unwrap();
        assert_eq!(
            state.pending_bytes, 100,
            "only the frozen batch is subtracted; bytes read during the retry wait for the next batch"
        );
        assert_eq!(state.seq, 43);
        assert_eq!(state.pending_attempt, None);

        let on_disk = TrafficStore::new(&path).load().unwrap().unwrap();
        assert_eq!(on_disk.pending_bytes, 100);
        assert_eq!(on_disk.seq, 43);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_auth_row_prefers_the_control_plane_reason() {
        let with_reason = ControlError::Status {
            status: 401,
            body: r#"{"ok":false,"reason":"unknown_token"}"#.into(),
        };
        assert_eq!(
            agent_auth_error(&with_reason).unwrap(),
            "令牌不被控制面认可（unknown_token）"
        );
        let without = ControlError::Status {
            status: 401,
            body: "not json".into(),
        };
        assert_eq!(
            agent_auth_error(&without).unwrap(),
            "令牌不被控制面认可（HTTP 401）"
        );
        // Only a refused token counts, never a transport or server error.
        assert!(agent_auth_error(&ControlError::Transport("offline".into())).is_none());
        let server = ControlError::Status {
            status: 503,
            body: String::new(),
        };
        assert!(agent_auth_error(&server).is_none());
    }

    #[tokio::test]
    async fn a_401_is_recorded_as_an_auth_failure_too() {
        let (dir, host, control) = setup("agent-auth-401");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
                (0, &nft_json("ens3", 1_200), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        *control.pending_status.lock().unwrap() =
            Some((401, r#"{"ok":false,"reason":"unknown_token"}"#.into()));
        meter.tick(1_030).await;

        assert_eq!(health_entry(&meter, HealthKey::Report).count, 1);
        let auth = health_entry(&meter, HealthKey::AgentAuth);
        assert_eq!(auth.count, 1);
        assert!(auth.last_error.contains("unknown_token"));

        // The retry succeeds: the auth row goes green with it.
        *control.pending_status.lock().unwrap() = None;
        meter.tick(1_060).await;
        let auth = health_entry(&meter, HealthKey::AgentAuth);
        assert_eq!(auth.count, 0);
        assert_eq!(auth.last_ok_at, 1_060);
        assert_eq!(health_entry(&meter, HealthKey::Report).count, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_5xx_does_not_touch_the_auth_row() {
        let (dir, host, control) = setup("agent-auth-503");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
            ],
        );
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            dir.join("traffic.json"),
            params(1),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;
        *control.pending_status.lock().unwrap() = Some((503, r#"{"ok":false}"#.into()));
        meter.tick(1_030).await;

        assert_eq!(health_entry(&meter, HealthKey::Report).count, 1);
        let auth = health_entry(&meter, HealthKey::AgentAuth);
        assert_eq!(auth.count, 0, "a server error is not an auth problem");
        assert_eq!(auth.last_ok_at, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_corrupt_state_file_counts_its_lost_bytes() {
        let (dir, host, control) = setup("quarantine-count");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let path = dir.join("traffic.json");
        // Valid JSON, missing the required `seq`: quarantined, and the pending
        // bytes it held are the loss this counts.
        std::fs::write(&path, br#"{"counter_last":900,"pending_bytes":1234}"#).unwrap();
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1_000_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        let status = meter.status().expect("the baseline was written");
        assert_eq!(status.quarantines, 1);
        assert_eq!(status.last_quarantine_at, 1_000);
        assert_eq!(status.quarantine_lost_bytes, 1_234);

        // A later window keeps the values; only a new quarantine adds.
        meter.tick(1_030).await;
        let status = meter.status().unwrap();
        assert_eq!(status.quarantines, 1);
        assert_eq!(status.last_quarantine_at, 1_000);
        assert_eq!(status.quarantine_lost_bytes, 1_234);

        // A fresh process loading a healthy file counts nothing.
        let (host2, control2) = (
            Arc::new(FakeHost::new()),
            Arc::new(RecordingControl::default()),
        );
        host2.set_command_output(
            "ip",
            0,
            "default via 10.0.0.1 dev ens3 proto dhcp src 10.0.0.5 metric 100\n",
            "",
        );
        host2.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_100), "")]);
        let meter2 = TrafficMeter::new(
            host2,
            control2,
            path.clone(),
            params(1_000_000),
            Arc::new(Health::new()),
        );
        meter2.tick(1_100).await;
        let status = meter2.status().expect("the persisted baseline loaded");
        assert_eq!(status.quarantines, 0);
        assert_eq!(status.last_quarantine_at, 0);
        assert_eq!(status.quarantine_lost_bytes, 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_quarantine_that_cannot_move_the_file_is_not_counted() {
        let (dir, host, control) = setup("quarantine-blocked");
        host.queue_command_outputs("nft", &[(0, &nft_json("ens3", 1_000), "")]);
        let path = dir.join("traffic.json");
        std::fs::write(&path, br#"{"counter_last":5,"pending_bytes":9}"#).unwrap();
        // Occupy the backup name with a non-empty directory: the rename fails.
        let backup = path.with_extension("json.corrupt-1000");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("keep"), b"x").unwrap();

        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1),
            Arc::new(Health::new()),
        );
        meter.tick(1_000).await;

        let tracker = meter.quarantines.lock().unwrap();
        assert_eq!(tracker.count, 0, "nothing was moved, nothing was lost");
        assert_eq!(tracker.last_at, 0);
        assert_eq!(tracker.lost_bytes, 0);
        drop(tracker);
        assert!(path.exists(), "the corrupt file stays where it was");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_read_failure_clears_when_the_file_becomes_readable() {
        let (dir, host, control) = setup("state-read-recovery");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
            ],
        );
        let path = dir.join("traffic.json");
        // A directory in the file's place: reading fails with an IO error.
        std::fs::create_dir_all(&path).unwrap();
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1_000),
            Arc::new(Health::new()),
        );

        meter.tick(1_000).await;
        let entry = health_entry(&meter, HealthKey::StateRead);
        assert_eq!(entry.count, 1);
        assert_eq!(entry.total, 1);

        // The path becomes a valid state file; the next read succeeds.
        std::fs::remove_dir_all(&path).unwrap();
        std::fs::write(&path, br#"{"counter_last":1000,"seq":1000}"#).unwrap();
        meter.tick(1_030).await;
        let entry = health_entry(&meter, HealthKey::StateRead);
        assert_eq!(entry.count, 0, "a successful read clears the row");
        assert_eq!(entry.last_ok_at, 1_030);
        assert_eq!(entry.total, 1, "the history survives the recovery");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn shutdown_flush_writes_the_last_window() {
        let (dir, host, control) = setup("shutdown-flush");
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
            ],
        );
        let path = dir.join("traffic.json");
        let meter = TrafficMeter::new(
            host.clone(),
            control,
            path.clone(),
            params(1_000),
            Arc::new(Health::new()),
        );

        // The first tick only seeds the baseline; the 100 bytes read by the
        // next one are still in the open window when the shutdown arrives, and
        // `save_secs` has not come due.
        meter.tick_now().await;
        meter.shutdown_flush().await;

        let saved: TrafficState =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.counter_last, 1_100);
        assert_eq!(
            saved.pending_bytes, 100,
            "the open window is counted before the forced save"
        );
        assert_eq!(
            saved.pending_bytes,
            meter.snapshot().unwrap().pending_bytes,
            "the file matches memory"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn shutdown_flush_saves_even_when_the_report_hangs() {
        let (dir, host, control) = setup("shutdown-flush-hang");
        *control.hang.lock().unwrap() = true;
        host.queue_command_outputs(
            "nft",
            &[
                (0, &nft_json("ens3", 1_000), ""),
                (0, &nft_json("ens3", 1_100), ""),
            ],
        );
        let path = dir.join("traffic.json");
        // 100 pending meets the threshold, so the final tick does try to report
        // and blocks on the control plane.
        let meter = TrafficMeter::new(
            host.clone(),
            control.clone(),
            path.clone(),
            params(100),
            Arc::new(Health::new()),
        );

        meter.tick_now().await;
        // A short timeout instead of the real five seconds: the report hangs
        // and is cancelled, the save afterwards still runs.
        meter.shutdown_flush_with(Duration::from_millis(50)).await;

        let saved: TrafficState =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.counter_last, 1_100);
        assert_eq!(
            saved.pending_bytes, 100,
            "a hung report must not cost the last window"
        );
        assert!(
            saved.pending_attempt.is_some(),
            "the frozen batch stays on disk for the next run to resend"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
