//! One-time bearer tokens, in the exact format the control plane signs
//! (`cloudflare/control-plane/src/lib/crypto.ts`):
//!
//! ```text
//! base64url({"alg":"EdDSA","typ":"JWT"}) . base64url({server_id,jti,exp}) . base64url(sig)
//! ```
//!
//! The signature covers `header.payload`. The agent verifies fully offline with
//! the Ed25519 public keys handed out by `/v1/agent/enroll` (JWK), then checks
//! `exp`, `server_id`, and that the jti has not already authorized a tool call.
//!
//! Two keys can be trusted: the business key (every tool, jti consumed once) and
//! the ops key (read-only tools, jti reusable). Which key verified a ticket is
//! what grants its capability — never a field inside the ticket.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand_core::RngCore;
use serde::{Deserialize, Serialize};

/// The node's clock can run a little ahead of the control plane's without
/// making a fresh ticket look expired; 30 seconds is far below the 60-second
/// TTL. The replay set uses the same window, so a ticket that `verify` still
/// accepts stays in the set for exactly as long.
const CLOCK_SKEW_SECS: u64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenPayload {
    pub server_id: String,
    pub jti: String,
    /// Unix seconds.
    pub exp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenHeader {
    alg: String,
    typ: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    Missing,
    Malformed,
    BadSignature,
    WrongServer,
    Expired,
    Replayed,
}

impl AuthError {
    pub fn code(self) -> &'static str {
        match self {
            AuthError::Missing => "missing_token",
            AuthError::Malformed => "malformed_token",
            AuthError::BadSignature => "bad_signature",
            AuthError::WrongServer => "wrong_server",
            AuthError::Expired => "expired",
            AuthError::Replayed => "replayed",
        }
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for AuthError {}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// What a verified ticket may do. Produced only by the key that verified it,
/// never read from the ticket's claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The business key (the control plane's). Every tool; the jti is consumed.
    Business,
    /// The ops key. Read-only tools only; the jti is not consumed, because a
    /// replay of a read has no effect and ops tickets live for an hour.
    Ops,
}

impl Capability {
    /// Allowlist, default deny: a tool added later is business-only until it is
    /// named here, so a new read tool with a side effect cannot silently become
    /// reachable with the ops key.
    pub fn allows(self, tool: &str) -> bool {
        match self {
            Capability::Business => true,
            Capability::Ops => matches!(tool, "get_status"),
        }
    }

    /// Ops tickets skip replay tracking; see [`Capability::Ops`].
    pub fn consumes_jti(self) -> bool {
        matches!(self, Capability::Business)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Capability::Business => "business",
            Capability::Ops => "ops",
        }
    }
}

/// A ticket that verified, plus the capability its signing key grants.
#[derive(Debug, Clone)]
pub struct Verified {
    pub payload: TokenPayload,
    pub capability: Capability,
}

pub fn mint_token(signing_key: &SigningKey, server_id: &str, jti: &str, exp: u64) -> String {
    let payload = TokenPayload {
        server_id: server_id.to_string(),
        jti: jti.to_string(),
        exp,
    };
    mint_payload(signing_key, &payload)
}

pub fn mint_payload(signing_key: &SigningKey, payload: &TokenPayload) -> String {
    let header = TokenHeader {
        alg: "EdDSA".into(),
        typ: "JWT".into(),
    };
    let header_b64 =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).expect("token header serializes"));
    let payload_b64 =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).expect("token payload serializes"));
    let signing_input = format!("{header_b64}.{payload_b64}");
    let sig = signing_key.sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(sig.to_bytes())
    )
}

/// Upper bound on persisted jti entries; expired ones are dropped first.
const MAX_REPLAY_ENTRIES: usize = 512;

/// Shared verification + replay state.
pub struct AuthState {
    verifying_key: VerifyingKey,
    /// Read-only key from enroll; `None` means ops tickets are not accepted.
    /// Optional in every deployment: the control plane may not have one yet.
    ops_verifying_key: Option<VerifyingKey>,
    server_id: String,
    /// jti -> exp for tokens that have already executed a tool.
    executed: Mutex<HashMap<String, u64>>,
    /// Optional 0600 file so a restart cannot reopen the 60-second replay
    /// window. None in the demo/serve helpers.
    replay_path: Option<PathBuf>,
    /// Outcome of `with_store`'s load, held until `with_health` attaches the
    /// table: the load happens first, but the read failure must still reach
    /// `get_status`. `None` when nothing was loaded (`new`, or no store).
    replay_load: Option<Result<(), String>>,
    /// Set by the daemon so a replay-set write failure is visible in
    /// `get_status` (a silent failure means old tickets can be replayed after
    /// a restart).
    health: Option<Arc<crate::health::Health>>,
}

impl AuthState {
    pub fn new(verifying_key: VerifyingKey, server_id: impl Into<String>) -> Self {
        Self {
            verifying_key,
            ops_verifying_key: None,
            server_id: server_id.into(),
            executed: Mutex::new(HashMap::new()),
            replay_path: None,
            replay_load: None,
            health: None,
        }
    }

    /// Like `new`, but persists used jtis so replay protection survives a
    /// restart (systemd restarts, console reboots).
    pub fn with_store(
        verifying_key: VerifyingKey,
        server_id: impl Into<String>,
        replay_path: PathBuf,
    ) -> Self {
        let (executed, load_outcome) = load_replay(&replay_path);
        Self {
            verifying_key,
            ops_verifying_key: None,
            server_id: server_id.into(),
            executed: Mutex::new(executed),
            replay_path: Some(replay_path),
            replay_load: Some(load_outcome),
            health: None,
        }
    }

    /// Record replay-set read/persist outcomes in the shared health table.
    /// The load ran in `with_store`, before this table existed, so its outcome
    /// is replayed here.
    pub fn with_health(mut self, health: Arc<crate::health::Health>) -> Self {
        if let Some(outcome) = self.replay_load.take() {
            let now = now_unix();
            if let Err(e) = outcome {
                // The load finished — the set was reset, which is the designed
                // behaviour, not a hang — so the row goes green afterwards and
                // keeps the failure in `total`/`last_failure_at`.
                health.record(
                    crate::health::HealthKey::JtiRead,
                    now,
                    &format!("load jti: {e}"),
                );
            }
            health.record_success(crate::health::HealthKey::JtiRead, now);
        }
        self.health = Some(health);
        self
    }

    /// Trust a second key for read-only ops tickets. If the control plane hands
    /// out the same key twice it has misconfigured the deployment: accepting it
    /// would give the business signer nothing new, but every business ticket
    /// would still verify first, so drop it and say so once at startup.
    pub fn with_ops_key(mut self, key: Option<VerifyingKey>) -> Self {
        self.ops_verifying_key = match key {
            Some(k) if k == self.verifying_key => {
                tracing::error!(
                    "ops_token_public_key equals token_public_key; ignoring it — ops tickets will not be accepted"
                );
                None
            }
            other => other,
        };
        self
    }

    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    pub fn has_ops_key(&self) -> bool {
        self.ops_verifying_key.is_some()
    }

    /// Signature, then server binding, then expiry. Replay is checked only when
    /// a tool is about to execute (see [`Self::consume_jti`]) so that the
    /// multi-request MCP handshake can share one token.
    ///
    /// Business key first: every existing deployment has it, and it is the one
    /// an ops ticket must never be mistaken for.
    pub fn verify(&self, token: &str) -> Result<Verified, AuthError> {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() != 3 {
            return Err(AuthError::Malformed);
        }
        let (header_b64, payload_b64, sig_b64) = (parts[0], parts[1], parts[2]);

        let header_bytes = URL_SAFE_NO_PAD
            .decode(header_b64)
            .map_err(|_| AuthError::Malformed)?;
        let header: TokenHeader =
            serde_json::from_slice(&header_bytes).map_err(|_| AuthError::Malformed)?;
        if header.alg != "EdDSA" {
            return Err(AuthError::Malformed);
        }

        let sig_bytes = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .map_err(|_| AuthError::Malformed)?;
        let sig = Signature::from_slice(&sig_bytes).map_err(|_| AuthError::Malformed)?;
        let signing_input = format!("{header_b64}.{payload_b64}");
        let capability = if self
            .verifying_key
            .verify_strict(signing_input.as_bytes(), &sig)
            .is_ok()
        {
            Capability::Business
        } else if self
            .ops_verifying_key
            .as_ref()
            .is_some_and(|key| key.verify_strict(signing_input.as_bytes(), &sig).is_ok())
        {
            Capability::Ops
        } else {
            return Err(AuthError::BadSignature);
        };

        let payload_bytes = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| AuthError::Malformed)?;
        let payload: TokenPayload =
            serde_json::from_slice(&payload_bytes).map_err(|_| AuthError::Malformed)?;
        if payload.server_id != self.server_id {
            return Err(AuthError::WrongServer);
        }
        if payload.exp.saturating_add(CLOCK_SKEW_SECS) <= now_unix() {
            return Err(AuthError::Expired);
        }
        Ok(Verified {
            payload,
            capability,
        })
    }

    /// Atomically mark this jti as used by a tool execution. The first caller
    /// wins; any later caller gets `Replayed`. The set is persisted (0600,
    /// atomic rename) when a store path was configured.
    pub fn consume_jti(&self, payload: &TokenPayload) -> Result<(), AuthError> {
        let now = now_unix();
        let mut executed = self
            .executed
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        executed.retain(|_, exp| exp.saturating_add(CLOCK_SKEW_SECS) > now);
        if executed.contains_key(&payload.jti) {
            return Err(AuthError::Replayed);
        }
        executed.insert(payload.jti.clone(), payload.exp);
        cap_replay(&mut executed);
        if let Some(path) = &self.replay_path {
            match persist_replay(path, &executed) {
                Ok(()) => {
                    if let Some(health) = &self.health {
                        health.record_success(crate::health::HealthKey::JtiWrite, now);
                    }
                }
                Err(e) => {
                    if let Some(health) = &self.health {
                        health.record(
                            crate::health::HealthKey::JtiWrite,
                            now,
                            &format!("persist jti: {e}"),
                        );
                    }
                    tracing::error!(error = %e, "failed to persist the jti replay set");
                }
            }
        }
        Ok(())
    }

    pub fn executed_count(&self) -> usize {
        self.executed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}

/// Load the replay set, reporting the outcome alongside the map so the caller
/// can put a load failure into the health table once it has one. A missing
/// file is the normal first run, not a failure.
fn load_replay(path: &Path) -> (HashMap<String, u64>, Result<(), String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        // No file yet: the normal first-run path.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (HashMap::new(), Ok(())),
        // Anything else means the replay set could not be loaded. Say so — an
        // empty set that nobody noticed lets recent jtis be replayed after a
        // restart.
        Err(e) => {
            tracing::warn!(
                error = %e,
                path = %path.display(),
                "could not load the jti replay set; starting empty"
            );
            return (HashMap::new(), Err(e.to_string()));
        }
    };
    match serde_json::from_str::<HashMap<String, u64>>(&text) {
        Ok(mut map) => {
            let now = now_unix();
            map.retain(|_, exp| exp.saturating_add(CLOCK_SKEW_SECS) > now);
            (map, Ok(()))
        }
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "ignoring unreadable jti replay file");
            (HashMap::new(), Err(e.to_string()))
        }
    }
}

/// Keep the map bounded: when over the cap, drop the entries that expire
/// soonest (they are the least useful for replay protection).
fn cap_replay(map: &mut HashMap<String, u64>) {
    if map.len() <= MAX_REPLAY_ENTRIES {
        return;
    }
    let mut entries: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    entries.sort_by_key(|(_, exp)| *exp);
    let excess = entries.len() - MAX_REPLAY_ENTRIES;
    for (jti, _) in entries.into_iter().take(excess) {
        map.remove(&jti);
    }
}

fn persist_replay(path: &Path, map: &HashMap<String, u64>) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string(map)?;
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        // Same reason as `StateStore::save`: a rename can land while the tmp
        // file is still truncated on disk after a power cut.
        file.sync_all()
            .with_context(|| format!("fsync {}", tmp.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)?;
    // Best effort: without it the rename itself can be lost.
    if let Some(parent) = path.parent() {
        crate::state::sync_dir(parent);
    }
    Ok(())
}

pub fn parse_verifying_key_hex(s: &str) -> anyhow::Result<VerifyingKey> {
    let clean: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    anyhow::ensure!(
        clean.len() == 64,
        "public key must be 64 hex chars, got {}",
        clean.len()
    );
    let mut bytes = [0u8; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)?;
    }
    VerifyingKey::from_bytes(&bytes).map_err(|e| anyhow::anyhow!("invalid Ed25519 public key: {e}"))
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    crv: String,
    x: String,
}

/// Parse the public JWK the control plane returns as `token_public_key`.
pub fn parse_verifying_key_jwk(json: &str) -> anyhow::Result<VerifyingKey> {
    let jwk: Jwk = serde_json::from_str(json).context("parse Ed25519 JWK")?;
    anyhow::ensure!(
        jwk.kty == "OKP" && jwk.crv == "Ed25519",
        "JWK is not an Ed25519 OKP key"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(jwk.x.trim())
        .context("decode JWK x")?;
    anyhow::ensure!(
        bytes.len() == 32,
        "JWK x must be 32 bytes, got {}",
        bytes.len()
    );
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    VerifyingKey::from_bytes(&arr).map_err(|e| anyhow::anyhow!("invalid Ed25519 public key: {e}"))
}

pub fn parse_signing_key_hex(s: &str) -> anyhow::Result<SigningKey> {
    let clean: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    anyhow::ensure!(
        clean.len() == 64,
        "signing key seed must be 64 hex chars, got {}",
        clean.len()
    );
    let mut bytes = [0u8; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)?;
    }
    Ok(SigningKey::from_bytes(&bytes))
}

pub fn random_jti() -> String {
    let mut bytes = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut bytes);
    crate::cert::hex(&bytes)
}

pub fn ttl_now(ttl: Duration) -> u64 {
    now_unix() + ttl.as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use rand_core::OsRng;

    fn key() -> SigningKey {
        SigningKey::generate(&mut OsRng)
    }

    #[test]
    fn jwk_parses_and_jwt_verifies() {
        let sk = key();
        let jwk = format!(
            r#"{{"kty":"OKP","crv":"Ed25519","x":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(sk.verifying_key().as_bytes())
        );
        let vk = parse_verifying_key_jwk(&jwk).unwrap();
        assert_eq!(vk, sk.verifying_key());
        let auth = AuthState::new(vk, "srv_1");
        let token = mint_token(&sk, "srv_1", "j1", now_unix() + 60);
        assert_eq!(token.split('.').count(), 3);
        let header = URL_SAFE_NO_PAD
            .decode(token.split('.').next().unwrap())
            .unwrap();
        let header: serde_json::Value = serde_json::from_slice(&header).unwrap();
        assert_eq!(header["alg"], "EdDSA");
        assert_eq!(auth.verify(&token).unwrap().payload.jti, "j1");
    }

    #[test]
    fn tampering_with_the_payload_breaks_the_signature() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        let token = mint_token(&sk, "srv_1", "j1", now_unix() + 60);
        let mut parts: Vec<&str> = token.split('.').collect();
        parts[1] = "eyJzZXJ2ZXJfaWQiOiJzcnZfMiJ9"; // {"server_id":"srv_2"}
        assert_eq!(
            auth.verify(&parts.join(".")).unwrap_err(),
            AuthError::BadSignature
        );
    }

    #[test]
    fn rejects_alg_none() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        let token = mint_token(&sk, "srv_1", "j1", now_unix() + 60);
        let mut parts: Vec<&str> = token.split('.').collect();
        parts[0] = "eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0"; // alg=none
        assert_eq!(
            auth.verify(&parts.join(".")).unwrap_err(),
            AuthError::Malformed
        );
    }

    #[test]
    fn roundtrip_and_expiry() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        let t = mint_token(&sk, "srv_1", "j1", now_unix() + 60);
        assert_eq!(auth.verify(&t).unwrap().payload.jti, "j1");

        let expired = mint_token(&sk, "srv_1", "j2", now_unix().saturating_sub(31));
        assert_eq!(auth.verify(&expired).unwrap_err(), AuthError::Expired);
        // Within the skew tolerance a just-expired ticket is still accepted.
        let barely = mint_token(&sk, "srv_1", "j3", now_unix().saturating_sub(1));
        assert_eq!(auth.verify(&barely).unwrap().payload.jti, "j3");
    }

    #[test]
    fn wrong_server_and_signature() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        let other = mint_token(&key(), "srv_1", "j1", now_unix() + 60);
        assert_eq!(auth.verify(&other).unwrap_err(), AuthError::BadSignature);
        let wrong = mint_token(&sk, "srv_2", "j1", now_unix() + 60);
        assert_eq!(auth.verify(&wrong).unwrap_err(), AuthError::WrongServer);
    }

    #[test]
    fn jti_is_consumed_once() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        let p = auth
            .verify(&mint_token(&sk, "srv_1", "j1", now_unix() + 60))
            .unwrap()
            .payload;
        assert!(auth.consume_jti(&p).is_ok());
        assert_eq!(auth.consume_jti(&p), Err(AuthError::Replayed));
    }

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-auth-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_missing_or_unreadable_replay_file_starts_empty() {
        let dir = tmpdir("replay-load");

        // Missing: the normal first-run path, no file at all.
        let (map, outcome) = load_replay(&dir.join("absent.json"));
        assert!(map.is_empty() && outcome.is_ok());

        // Unreadable for another reason: a path under a regular file. It still
        // yields an empty set — there is nothing else to do — but the failure
        // is logged instead of passing as "no replay entries yet".
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let (map, outcome) = load_replay(&blocker.join("jti.json"));
        assert!(map.is_empty());
        assert!(outcome.is_err(), "an unreadable set must be reported");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn jti_replay_survives_a_restart() {
        let dir = tmpdir("restart");
        let path = dir.join("jtis.json");
        let sk = key();
        let token = mint_token(&sk, "srv_1", "j1", now_unix() + 60);

        {
            let auth = AuthState::with_store(sk.verifying_key(), "srv_1", path.clone());
            let p = auth.verify(&token).unwrap().payload;
            auth.consume_jti(&p).unwrap();
        }
        // A new process would load the same file.
        let auth = AuthState::with_store(sk.verifying_key(), "srv_1", path.clone());
        let p = auth.verify(&token).unwrap().payload;
        assert_eq!(auth.consume_jti(&p), Err(AuthError::Replayed));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn expired_jtis_are_not_loaded_back() {
        let dir = tmpdir("expired");
        let path = dir.join("jtis.json");
        // Past the skew window, so no `verify` could still accept it.
        std::fs::write(
            &path,
            format!(
                r#"{{"old":{},"skewed":{},"live":{}}}"#,
                now_unix() - 31,
                now_unix() - 1,
                now_unix() + 60
            ),
        )
        .unwrap();
        let auth = AuthState::with_store(key().verifying_key(), "srv_1", path);
        // The just-expired entry is still inside the tolerance, so it stays.
        assert_eq!(auth.executed_count(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_ticket_inside_the_skew_window_still_replays_once() {
        let sk = key();
        let auth = AuthState::new(sk.verifying_key(), "srv_1");
        // `verify` accepts this (exp is 5s ago but within 30s), so the replay
        // set must keep it too — pruning at `exp` alone would forget it and
        // let the same ticket through a second time.
        let p = auth
            .verify(&mint_token(&sk, "srv_1", "j1", now_unix() - 5))
            .unwrap()
            .payload;
        assert!(auth.consume_jti(&p).is_ok());
        assert_eq!(auth.consume_jti(&p), Err(AuthError::Replayed));
    }

    #[test]
    fn replay_set_is_capped() {
        let mut map = HashMap::new();
        for i in 0..MAX_REPLAY_ENTRIES + 50 {
            map.insert(format!("j{i}"), now_unix() + i as u64);
        }
        cap_replay(&mut map);
        assert_eq!(map.len(), MAX_REPLAY_ENTRIES);
        // The soonest-to-expire entries were dropped first.
        assert!(!map.contains_key("j0"));
        assert!(map.contains_key(&format!("j{}", MAX_REPLAY_ENTRIES + 49)));
    }

    fn dual_key_state(business: &SigningKey, ops: &SigningKey) -> AuthState {
        AuthState::new(business.verifying_key(), "srv_1").with_ops_key(Some(ops.verifying_key()))
    }

    #[test]
    fn the_business_ticket_gets_every_tool_and_consumes_its_jti() {
        let business = key();
        let ops = key();
        let auth = dual_key_state(&business, &ops);
        let verified = auth
            .verify(&mint_token(&business, "srv_1", "b1", now_unix() + 60))
            .unwrap();
        assert_eq!(verified.capability, Capability::Business);
        for tool in ["rotate_credentials", "upgrade_singbox", "get_status"] {
            assert!(verified.capability.allows(tool), "{tool} must be allowed");
        }
        assert!(verified.capability.consumes_jti());
        assert!(auth.consume_jti(&verified.payload).is_ok());
        assert_eq!(
            auth.consume_jti(&verified.payload),
            Err(AuthError::Replayed)
        );
    }

    #[test]
    fn the_ops_ticket_is_read_only_and_its_jti_replays() {
        let business = key();
        let ops = key();
        let auth = dual_key_state(&business, &ops);
        let token = mint_token(&ops, "srv_1", "o1", now_unix() + 60);

        let first = auth.verify(&token).unwrap();
        assert_eq!(first.capability, Capability::Ops);
        assert!(first.capability.allows("get_status"));
        assert!(!first.capability.allows("rotate_credentials"));
        assert!(!first.capability.allows("upgrade_singbox"));
        // Closed by default: a tool added later is not reachable with this key.
        assert!(!first.capability.allows("list_something_new"));
        assert!(!first.capability.consumes_jti());

        // The same ticket keeps verifying: nothing consumed its jti.
        let again = auth.verify(&token).unwrap();
        assert_eq!(again.capability, Capability::Ops);
        assert_eq!(auth.executed_count(), 0);
    }

    #[test]
    fn both_keys_are_still_bound_to_this_server() {
        let business = key();
        let ops = key();
        let auth = dual_key_state(&business, &ops);
        assert_eq!(
            auth.verify(&mint_token(&business, "srv_2", "b1", now_unix() + 60))
                .unwrap_err(),
            AuthError::WrongServer
        );
        assert_eq!(
            auth.verify(&mint_token(&ops, "srv_2", "o1", now_unix() + 60))
                .unwrap_err(),
            AuthError::WrongServer
        );
    }

    #[test]
    fn an_ops_key_equal_to_the_business_key_is_ignored() {
        let business = key();
        let auth = AuthState::new(business.verifying_key(), "srv_1")
            .with_ops_key(Some(business.verifying_key()));
        assert!(!auth.has_ops_key());
        // A ticket signed by that shared key verifies as business — it is the
        // business key, and the ops label never existed.
        let verified = auth
            .verify(&mint_token(&business, "srv_1", "j1", now_unix() + 60))
            .unwrap();
        assert_eq!(verified.capability, Capability::Business);
    }

    #[test]
    fn without_an_ops_key_only_the_business_ticket_verifies() {
        let business = key();
        let ops = key();
        let auth = AuthState::new(business.verifying_key(), "srv_1");
        assert!(auth
            .verify(&mint_token(&business, "srv_1", "b1", now_unix() + 60))
            .is_ok());
        assert_eq!(
            auth.verify(&mint_token(&ops, "srv_1", "o1", now_unix() + 60))
                .unwrap_err(),
            AuthError::BadSignature
        );
    }

    #[test]
    fn jti_write_outcomes_are_recorded() {
        let sk = key();
        let dir = tmpdir("jti-health");
        let path = dir.join("jtis.json");
        let health = Arc::new(crate::health::Health::new());
        let auth = AuthState::with_store(sk.verifying_key(), "srv_1", path.clone())
            .with_health(health.clone());
        let row = || {
            health
                .entries()
                .into_iter()
                .find(|(k, _)| *k == crate::health::HealthKey::JtiWrite)
                .map(|(_, entry)| entry)
                .expect("jti_write is wired")
        };

        let p = auth
            .verify(&mint_token(&sk, "srv_1", "j1", now_unix() + 60))
            .unwrap()
            .payload;
        auth.consume_jti(&p).unwrap();
        assert_eq!(row().count, 0);
        assert!(row().last_ok_at > 0, "a written replay set is a success");

        // The replay path becomes a directory: the write fails, the tool call
        // still goes through, and the failure is visible.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        let p2 = auth
            .verify(&mint_token(&sk, "srv_1", "j2", now_unix() + 60))
            .unwrap()
            .payload;
        auth.consume_jti(&p2).unwrap();
        assert_eq!(row().count, 1);
        assert_eq!(row().total, 1);
        assert!(row().last_error.contains("persist jti"));

        std::fs::remove_dir_all(&dir).ok();
    }

    fn entry(
        health: &crate::health::Health,
        key: crate::health::HealthKey,
    ) -> crate::health::HealthEntry {
        health
            .entries()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, entry)| entry)
            .expect("key is wired")
    }

    #[test]
    fn a_loaded_replay_set_stamps_a_read_success() {
        let dir = tmpdir("jti-read-ok");
        let path = dir.join("jtis.json");
        std::fs::write(&path, format!(r#"{{"live":{}}}"#, now_unix() + 60)).unwrap();
        let health = Arc::new(crate::health::Health::new());

        let auth =
            AuthState::with_store(key().verifying_key(), "srv_1", path).with_health(health.clone());

        assert_eq!(auth.executed_count(), 1);
        let row = entry(&health, crate::health::HealthKey::JtiRead);
        assert_eq!(row.count, 0);
        assert_eq!(row.total, 0);
        assert!(row.last_ok_at > 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_corrupt_replay_file_keeps_the_failure_after_the_load_finishes() {
        let dir = tmpdir("jti-read-bad");
        let path = dir.join("jtis.json");
        std::fs::write(&path, b"{not json").unwrap();
        let health = Arc::new(crate::health::Health::new());

        let auth =
            AuthState::with_store(key().verifying_key(), "srv_1", path).with_health(health.clone());

        // The reset is the designed behaviour: the process carries on with an
        // empty set, so the row is green — but the failure stays in the totals.
        assert_eq!(auth.executed_count(), 0);
        let row = entry(&health, crate::health::HealthKey::JtiRead);
        assert_eq!(row.count, 0, "the load finished; the row is not stuck red");
        assert_eq!(row.total, 1);
        assert!(row.last_failure_at > 0);
        assert!(row.last_ok_at > 0);

        std::fs::remove_dir_all(&dir).ok();
    }
}
