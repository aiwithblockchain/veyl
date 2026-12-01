//! Persistent agent state: identity, long-lived server token, recently used
//! ports. Written atomically with mode 0600; the token never appears in logs.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::control::DesiredState;

/// A `rotated` report frozen on disk *before* it is sent. If the response is
/// lost, the control plane may already have committed these credentials; the
/// retry has to resend this exact pair, because generating a new port/password
/// would leave both sides holding different ones.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRotationReport {
    pub port: u16,
    pub password: String,
    pub control_port: u16,
    pub singbox_version: String,
    pub at_unix: u64,
}

impl fmt::Debug for PendingRotationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRotationReport")
            .field("port", &self.port)
            .field("password", &"***")
            .field("control_port", &self.control_port)
            .field("singbox_version", &self.singbox_version)
            .field("at_unix", &self.at_unix)
            .finish()
    }
}

/// The publishable half of a frozen rotation report: the port and when it was
/// frozen. **Never the password** — this is what `get_status` may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PendingRotationView {
    pub port: u16,
    pub at_unix: u64,
}

impl PendingRotationView {
    pub fn from_report(report: &PendingRotationReport) -> Self {
        Self {
            port: report.port,
            at_unix: report.at_unix,
        }
    }
}

/// Shared with `get_status`: the rotation engine writes it whenever the frozen
/// report changes, the status handler reads it per request. Deliberately not
/// the `AgentState` mutex, so a status read never waits on a rotation.
pub type PendingRotationHandle = std::sync::Arc<std::sync::RwLock<Option<PendingRotationView>>>;

/// Last desired state the control plane handed out. Persisted (0600) because the
/// password appears only in the enroll response and the latest desired-state
/// fetch; keeping it lets a restart survive a control-plane outage. Never logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDesired {
    pub port: u16,
    pub password: String,
    pub control_port: u16,
    pub singbox_version: String,
    pub singbox_sha256: String,
    pub singbox_url: String,
    pub at_unix: u64,
}

impl StoredDesired {
    pub fn from_desired(desired: &DesiredState, at_unix: u64) -> Self {
        Self {
            port: desired.port,
            password: desired.password.clone(),
            control_port: desired.control_port,
            singbox_version: desired.singbox.version.clone(),
            singbox_sha256: desired.singbox.sha256.clone(),
            singbox_url: desired.singbox.url.clone(),
            at_unix,
        }
    }

    pub fn to_desired(&self) -> DesiredState {
        DesiredState {
            port: self.port,
            password: self.password.clone(),
            control_port: self.control_port,
            singbox: crate::control::SingBoxDesired {
                version: self.singbox_version.clone(),
                sha256: self.singbox_sha256.clone(),
                url: self.singbox_url.clone(),
            },
        }
    }
}

impl fmt::Debug for StoredDesired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredDesired")
            .field("port", &self.port)
            .field("password", &"***")
            .field("control_port", &self.control_port)
            .field("singbox_version", &self.singbox_version)
            .field("at_unix", &self.at_unix)
            .finish()
    }
}

/// Hand-written so `{:?}` can never print the server token.
impl fmt::Debug for AgentState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentState")
            .field("server_id", &self.server_id)
            .field("server_token", &self.server_token.as_ref().map(|_| "***"))
            .field("recent_ports", &self.recent_ports)
            .field("applied_port", &self.applied_port)
            .field("cert_fingerprint", &self.cert_fingerprint)
            .field("agent_token_public_key", &self.agent_token_public_key)
            .field(
                "agent_ops_token_public_key",
                &self.agent_ops_token_public_key,
            )
            .field("last_desired", &self.last_desired)
            .field("pending_rotation_report", &self.pending_rotation_report)
            .finish()
    }
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentState {
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub server_token: Option<String>,
    #[serde(default)]
    pub recent_ports: Vec<u16>,
    #[serde(default)]
    pub applied_port: Option<u16>,
    #[serde(default)]
    pub cert_fingerprint: Option<String>,
    /// Public JWK returned by enroll; used to verify desktop tokens offline
    /// after a restart.
    #[serde(default)]
    pub agent_token_public_key: Option<String>,
    /// Public JWK for read-only ops tickets, also from enroll. `None` means the
    /// control plane has not configured one; only business tickets are accepted.
    #[serde(default)]
    pub agent_ops_token_public_key: Option<String>,
    /// Last applied credentials, including the password (0600 file).
    #[serde(default)]
    pub last_desired: Option<StoredDesired>,
    /// A `rotated` report whose response never came back. It is resent as-is on
    /// the next call; holds the password, never logged.
    #[serde(default)]
    pub pending_rotation_report: Option<PendingRotationReport>,
}

impl AgentState {
    pub fn remember_port(&mut self, port: u16, keep: usize) {
        self.recent_ports.retain(|p| *p != port);
        self.recent_ports.push(port);
        if self.recent_ports.len() > keep {
            let drop = self.recent_ports.len() - keep;
            self.recent_ports.drain(0..drop);
        }
        self.applied_port = Some(port);
    }
}

/// Outcome of [`StateStore::load_or_recover`].
#[derive(Debug)]
pub struct RecoveredState {
    pub state: AgentState,
    /// Set when the file was corrupt and a fresh state was started instead.
    /// The caller reports this in the health table; the log line is written
    /// here already.
    pub corrupt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
    /// When set, every `save` is recorded in the health table. The engine and
    /// the startup path share one store, so this is the only place that sees
    /// all of the writers.
    health: Option<std::sync::Arc<crate::health::Health>>,
}

/// How to log the attempt to move a corrupt state file aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackupLog {
    Moved,
    AlreadyGone,
    KeptOriginal,
}

fn backup_log_kind(result: &std::io::Result<()>) -> BackupLog {
    match result {
        Ok(()) => BackupLog::Moved,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BackupLog::AlreadyGone,
        Err(_) => BackupLog::KeptOriginal,
    }
}

impl StateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            health: None,
        }
    }

    /// Record write outcomes in the shared health table. Tests keep the plain
    /// `new` and record nothing.
    pub fn with_health(mut self, health: std::sync::Arc<crate::health::Health>) -> Self {
        self.health = Some(health);
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<AgentState> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("parse state {}", self.path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AgentState::default()),
            Err(e) => Err(e).with_context(|| format!("read state {}", self.path.display())),
        }
    }

    /// Load, and on a corrupt file back it up and start over (which makes the
    /// agent re-enroll). A file that exists but cannot be read (permissions /
    /// IO) is *not* corrupt: return the error so the caller can wait and retry
    /// without moving the file aside or re-enrolling. Exiting would put systemd
    /// into a 10-second restart loop that never logs a new cause.
    pub fn load_or_recover(&self) -> Result<RecoveredState> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RecoveredState {
                    state: AgentState::default(),
                    corrupt: None,
                })
            }
            Err(e) => return Err(e).with_context(|| format!("read state {}", self.path.display())),
        };
        match serde_json::from_str(&text) {
            Ok(state) => Ok(RecoveredState {
                state,
                corrupt: None,
            }),
            Err(e) => {
                let backup = self
                    .path
                    .with_extension(format!("json.corrupt.{}", crate::auth::now_unix()));
                let moved = std::fs::rename(&self.path, &backup);
                match backup_log_kind(&moved) {
                    BackupLog::Moved => tracing::error!(
                        error = %e,
                        backup = %backup.display(),
                        "state file is corrupt; backing it up and starting over"
                    ),
                    BackupLog::AlreadyGone => tracing::info!(
                        error = %e,
                        "state file is corrupt and already gone; starting over"
                    ),
                    BackupLog::KeptOriginal => {
                        let backup_error = moved
                            .as_ref()
                            .err()
                            .map(ToString::to_string)
                            .unwrap_or_default();
                        tracing::error!(
                            error = %e,
                            backup_error = %backup_error,
                            backup = %backup.display(),
                            "state file is corrupt and could not be moved aside; the original is still in place, starting over"
                        );
                    }
                }
                Ok(RecoveredState {
                    state: AgentState::default(),
                    corrupt: Some(format!("{e}")),
                })
            }
        }
    }

    pub fn save(&self, state: &AgentState) -> Result<()> {
        let result = self.save_inner(state);
        if let Some(health) = &self.health {
            let now = crate::auth::now_unix();
            match &result {
                Ok(()) => health.record_success(crate::health::HealthKey::IdentityWrite, now),
                Err(e) => health.record(
                    crate::health::HealthKey::IdentityWrite,
                    now,
                    &format!("{}: {e}", self.path.display()),
                ),
            }
        }
        result
    }

    fn save_inner(&self, state: &AgentState) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create state dir {}", parent.display()))?;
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
            // 不 fsync 可能留下被截断的文件，那就正好会走上面「解析失败→重入网」。
            file.sync_all()
                .with_context(|| format!("fsync {}", tmp.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
                    .with_context(|| format!("chmod 600 {}", tmp.display()))?;
            }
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

pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-state-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_state_is_empty_and_roundtrips() {
        let dir = tmpdir("roundtrip");
        let store = StateStore::new(dir.join("state.json"));
        assert_eq!(store.load().unwrap(), AgentState::default());

        let mut state = AgentState {
            server_id: Some("srv_1".into()),
            server_token: Some("agt_secret".into()),
            cert_fingerprint: Some("aa".into()),
            agent_ops_token_public_key: Some(r#"{"kty":"OKP","crv":"Ed25519","x":"ops"}"#.into()),
            last_desired: Some(StoredDesired {
                port: 30412,
                password: "secret-password".into(), // secret-scan:allow 测试夹具
                control_port: 32100,
                singbox_version: "1.14.4".into(),
                singbox_sha256: "sha".into(),
                singbox_url: "https://example.com/sb.tar.gz".into(),
                at_unix: 1,
            }),
            ..Default::default()
        };
        state.remember_port(30412, 2);
        state.remember_port(30413, 2);
        store.save(&state).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded, state);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_state_is_backed_up_and_reset() {
        let dir = tmpdir("corrupt");
        let path = dir.join("state.json");
        std::fs::write(&path, b"{not json").unwrap();
        let store = StateStore::new(&path);
        let state = store.load_or_recover().unwrap().state;
        assert_eq!(state, AgentState::default());
        assert!(!path.exists(), "the corrupt file should be moved aside");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .collect();
        assert_eq!(backups.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unreadable_state_is_an_error_and_is_left_alone() {
        let dir = tmpdir("io-error");
        let path = dir.join("state.json");
        // 用目录当状态文件：read_to_string 必然报 IO 错误，权限/IO 路径可复现。
        std::fs::create_dir(&path).unwrap();
        let store = StateStore::new(&path);

        let error = store.load_or_recover();
        assert!(
            error.is_err(),
            "IO errors must not be treated as corruption"
        );
        assert!(path.exists(), "an unreadable file must not be moved aside");
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .count();
        assert_eq!(backups, 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backup_outcomes_are_classified() {
        assert_eq!(backup_log_kind(&Ok(())), BackupLog::Moved);
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(backup_log_kind(&Err(missing)), BackupLog::AlreadyGone);
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(backup_log_kind(&Err(denied)), BackupLog::KeptOriginal);
    }

    #[test]
    fn corrupt_state_that_cannot_be_backed_up_is_still_reset() {
        let dir = tmpdir("backup-fail");
        let path = dir.join("state.json");
        std::fs::write(&path, b"{not json").unwrap();
        // 在备份目标位置放非空目录（覆盖相邻几秒，避开秒级边界的偶发）：
        // rename 失败，日志不能再说「已备份」。
        let now = crate::auth::now_unix();
        for at in now.saturating_sub(1)..=now + 1 {
            let blocker = dir.join(format!("state.json.corrupt.{at}"));
            std::fs::create_dir(&blocker).unwrap();
            std::fs::write(blocker.join("keep"), b"x").unwrap();
        }

        let store = StateStore::new(&path);
        let state = store.load_or_recover().unwrap().state;
        assert_eq!(state, AgentState::default());
        assert!(
            path.exists(),
            "a failed backup must leave the original in place"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn debug_output_hides_the_server_token() {
        let state = AgentState {
            server_id: Some("srv_1".into()),
            server_token: Some("agt_super_secret".into()),
            ..Default::default()
        };
        let debug = format!("{state:?}");
        assert!(!debug.contains("agt_super_secret"));
        assert!(debug.contains("srv_1"));
    }

    #[test]
    fn recent_ports_are_deduped_and_bounded() {        let mut state = AgentState::default();
        for port in [30001, 30002, 30001, 30003] {
            state.remember_port(port, 2);
        }
        assert_eq!(state.recent_ports, vec![30001, 30003]);
        assert_eq!(state.applied_port, Some(30003));
    }

    #[test]
    fn stored_desired_roundtrips_without_leaking_in_debug() {
        let desired = crate::control::DesiredState {
            port: 30412,
            password: "hunter2".into(),
            control_port: 32100,
            singbox: crate::control::SingBoxDesired {
                version: "1.14.4".into(),
                sha256: "abc".into(),
                url: "https://example.com/sb.tar.gz".into(),
            },
        };
        let stored = StoredDesired::from_desired(&desired, 42);
        assert_eq!(stored.to_desired(), desired);
        let debug = format!("{stored:?}");
        assert!(!debug.contains("hunter2"));
        assert!(debug.contains("30412"));

        let json = serde_json::to_string(&stored).unwrap();
        let back: StoredDesired = serde_json::from_str(&json).unwrap();
        assert_eq!(back, stored);
    }

    #[test]
    fn pending_rotation_report_roundtrips_without_leaking_in_debug() {
        let report = PendingRotationReport {
            port: 30412,
            password: "hunter2".into(),
            control_port: 32100,
            singbox_version: "1.14.4".into(),
            at_unix: 7,
        };
        let json = serde_json::to_string(&report).unwrap();
        let back: PendingRotationReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
        let debug = format!("{report:?}");
        assert!(!debug.contains("hunter2"));
        assert!(debug.contains("30412"));

        let state = AgentState {
            pending_rotation_report: Some(report.clone()),
            ..Default::default()
        };
        assert!(!format!("{state:?}").contains("hunter2"));
        let json = serde_json::to_string(&state).unwrap();
        let back: AgentState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.pending_rotation_report, Some(report));
    }

    fn identity_rw_row(
        health: &crate::health::Health,
        key: crate::health::HealthKey,
    ) -> crate::health::HealthEntry {
        health
            .entries()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, entry)| entry)
            .expect("a wired key")
    }

    #[test]
    fn a_watched_store_records_write_outcomes() {
        let dir = tmpdir("health-write");
        let health = std::sync::Arc::new(crate::health::Health::new());
        let store = StateStore::new(dir.join("state.json")).with_health(health.clone());

        store.save(&AgentState::default()).unwrap();
        let entry = identity_rw_row(&health, crate::health::HealthKey::IdentityWrite);
        assert_eq!(entry.count, 0);
        assert!(entry.last_ok_at > 0, "a successful write is stamped");

        // The directory becomes a regular file: the next write fails.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();
        assert!(store.save(&AgentState::default()).is_err());
        let entry = identity_rw_row(&health, crate::health::HealthKey::IdentityWrite);
        assert_eq!(entry.count, 1);
        assert_eq!(entry.total, 1);
        assert!(entry.last_error.contains("state.json"));

        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn an_unwatched_store_still_returns_the_error() {
        let dir = tmpdir("plain-write");
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let store = StateStore::new(blocker.join("state.json"));
        // No health attached: the failure is still reported, nothing panics.
        assert!(store.save(&AgentState::default()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
