//! Production run loop: enroll → install/apply → serve MCP. The desired state
//! is fetched once at startup; after that, version upgrades happen only when the
//! desktop calls `upgrade_singbox` on the MCP endpoint.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use ed25519_dalek::VerifyingKey;
use tokio::time::MissedTickBehavior;

use crate::auth;
use crate::cert;
use crate::config::AgentConfig;
use crate::control::{
    CertError, ControlApi, ControlError, ControlPlane, ControlSession, DesiredState, Enrollment,
    IssuedCert, ReportRequest, Stage,
};
use crate::health::{Health, HealthKey};
use crate::host::{Host, RealHost};
use crate::identity::Identity;
use crate::logging::{self, redact_sensitive, FileLogConfig};
use crate::rotation::{RotateError, RotationEngine, Rotator};
use crate::server::{DesiredOrigin, DesiredView};
use crate::singbox::SingBox;
use crate::state::{AgentState, StateStore, StoredDesired};
use crate::traffic::{self, TrafficMeter};
use crate::{start_agent_with_certs, AgentHandle};

/// Production builds compile the control plane's Ed25519 public key in.
const BUILTIN_SIGNER_PUBKEY: Option<&str> = option_env!("VEYL_AGENT_SIGNER_PUBKEY");

/// How long to wait before touching the control plane again after an answer a
/// quick retry cannot change: 409 (token spent / server destroyed), 403 (IP
/// binding or token rejected) and 404 (the control plane does not know this
/// enrollment token: the server was destroyed or cleaned up, or the token is
/// wrong). Retrying every few seconds only burns requests and buries the cause
/// in log noise.
const LONG_BACKOFF: Duration = Duration::from_secs(600);

/// A leaf that still needs replacing (or is inside the 30-day renewal window)
/// is re-requested this often; a failed round never stops the node serving
/// (contract §3).
const CERT_RETRY_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Cold start with nothing servable: back off until the control plane signs a
/// leaf. Exiting would only lean on systemd, and the contract wants the process
/// to stay up and listen once the certificate arrives. Capped below the
/// provisioning timeout (20 minutes from machine creation), so the agent is
/// never asleep in a long backoff when the sweep looks at the machine.
const CERT_BOOTSTRAP_BACKOFF_START: Duration = Duration::from_secs(30);
const CERT_BOOTSTRAP_BACKOFF_MAX: Duration = Duration::from_secs(4 * 60);
/// A cold node gets its server token from enrollment, so a transient enrollment
/// failure backs off instead of exiting for the same reason.
const ENROLL_BACKOFF_START: Duration = Duration::from_secs(60);
const ENROLL_BACKOFF_MAX: Duration = Duration::from_secs(4 * 60);
/// How soon the certificate for a late-detected public IP is retried after a
/// failed issuance. Short on purpose: the Host allow-list already accepts the
/// IP, but clients cannot complete a handshake until the leaf carries it.
///
/// 180s, not less: the control plane allows 3 issuances per fixed 5-minute
/// window. A 120s cadence would spend all three slots on retries alone, so one
/// renewal or a restart's first attempt in the same window would get a 429.
/// At 180s this uses two slots and leaves one for everything else.
const IP_CERT_RETRY_INTERVAL: Duration = Duration::from_secs(180);

/// A state file that exists but cannot be read (permissions / IO) may become
/// readable again. Retry in-process instead of exiting: systemd would restart
/// us into the same error every 10 seconds, and the file may be perfectly fine.
const STATE_READ_RETRY: Duration = Duration::from_secs(30);

/// How long startup waits for an unreadable `state.json` before giving up. A
/// deterministic failure (wrong owner, a directory in place of the file) never
/// heals on its own; waiting forever leaves the unit "active" with no node
/// behind it. Ten minutes is long enough for a transient mount or a fix applied
/// on the console. Exiting hands the decision to systemd, and the unit's
/// `StartLimit*` bounds a fast crash loop.
const STATE_READ_LIMIT: Duration = Duration::from_secs(600);

/// How the n-th consecutive state-file read failure is logged. Same shape as
/// traffic's state-error limiter: the first says what broke, then one line per
/// ~30 minutes (60 retries); everything in between stays silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateReadLog {
    Error,
    Periodic,
    Quiet,
}

fn state_read_log(failures: u32) -> StateReadLog {
    match failures {
        1 => StateReadLog::Error,
        n if n.is_multiple_of(60) => StateReadLog::Periodic,
        _ => StateReadLog::Quiet,
    }
}

/// Readiness signal for cloud-init. With `Type=exec` the unit is "active" at
/// `execve`, before the metering probe has run, so cloud-init waits for this
/// file instead (see `cloud_init.ts`).
const READY_FILE: &str = "/run/veyl-agent/ready";

/// How often to retry the metadata-service IP probe when it failed at startup.
/// Converges on the first success and never talks to the control plane before.
const IP_RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// The probe is not retried forever: after these attempts the operator has to
/// set `public_host` (or `allowed_hosts`) in the config.
const IP_RETRY_ATTEMPTS: usize = 3;

/// Bound for resending a frozen `rotated` report on the metering tick. It runs
/// only when a report is frozen, so an idle machine never talks to the control
/// plane on this path.
const ROTATION_FLUSH_BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug)]
enum DesiredFetch {
    Found(DesiredState),
    Unavailable,
    /// 409: the token is dead or the server was destroyed.
    Terminal(String),
}

struct Enrolled {
    server_id: String,
    server_token: String,
    /// Set only when this call enrolled; a restored node keeps its persisted one.
    desired: Option<DesiredState>,
    token_public_key: Option<String>,
    /// Read-only signer from enroll; `None` while the control plane has not
    /// configured one.
    ops_token_public_key: Option<String>,
    /// Leaf + root from the enroll response, when the control plane signed one.
    cert: Option<(String, String)>,
}

fn is_terminal_control_error(err: &ControlError) -> bool {
    matches!(err, ControlError::Status { status: 409, .. })
}

/// The control plane puts the machine-readable cause in the body
/// (`destroyed`, `expired`, …); keep it verbatim in the log.
fn terminal_reason(err: &ControlError) -> String {
    match err {
        ControlError::Status { status, body } => format!(
            "HTTP {status}: {}",
            crate::logging::truncate(&redact_sensitive(body.trim()), 120)
        ),
        other => other.to_string(),
    }
}

/// Load persisted state, keeping the process alive until the file is readable.
/// Only corruption (a parse error) resets the state and triggers a fresh
/// enrollment; a permissions/IO error never backs the file up or re-enrolls.
///
/// Waiting is bounded by `limit`: a failure that never heals must end in an
/// error the caller can exit with, not in a process that looks alive while the
/// node is unreachable.
async fn load_state_or_wait(
    store: &StateStore,
    retry: Duration,
    limit: Duration,
    health: &Health,
) -> Result<AgentState> {
    let deadline = tokio::time::Instant::now() + limit;
    let mut failures: u32 = 0;
    loop {
        match store.load_or_recover() {
            Ok(recovered) => {
                if failures > 0 {
                    tracing::info!(
                        attempts = failures,
                        "state file is readable again; continuing startup"
                    );
                }
                // The read succeeded even when the content was corrupt: the
                // corruption gets its own record first, then the success
                // clears only the consecutive count.
                if let Some(reason) = recovered.corrupt {
                    health.record(
                        HealthKey::IdentityRead,
                        auth::now_unix(),
                        &format!("state file was corrupt; backed up and starting over: {reason}"),
                    );
                }
                health.record_success(HealthKey::IdentityRead, auth::now_unix());
                return Ok(recovered.state);
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                // 最近一次的错误原文，用来让周期性那条 warn 自带线索。
                let message = format!("{error:#}");
                health.record(HealthKey::IdentityRead, auth::now_unix(), &message);
                if tokio::time::Instant::now() >= deadline {
                    tracing::error!(
                        attempts = failures,
                        limit_secs = limit.as_secs(),
                        error = %message,
                        "state file stayed unreadable for the whole wait limit; exiting so systemd can restart the agent"
                    );
                    return Err(anyhow::anyhow!(
                        "state file {} stayed unreadable for {}s: {message}",
                        store.path().display(),
                        limit.as_secs()
                    ));
                }
                match state_read_log(failures) {
                    StateReadLog::Error => tracing::error!(
                        error = %message,
                        "state file cannot be read; waiting for it to become readable (not re-enrolling, not writing)"
                    ),
                    StateReadLog::Periodic => tracing::warn!(
                        attempts = failures,
                        error = %message,
                        "state file is still unreadable; still waiting (not re-enrolling, not writing)"
                    ),
                    StateReadLog::Quiet => {}
                }
                tokio::time::sleep(retry).await;
            }
        }
    }
}

pub async fn run(config_path: &Path, log_level_override: Option<String>) -> Result<()> {
    let mut cfg = AgentConfig::load(config_path)?;
    // Created before the logger: a log file that cannot be opened or written is
    // exactly what this table has to show.
    let health = Arc::new(Health::new());
    let log_file = logging::init(
        log_level_override
            .as_deref()
            .unwrap_or(cfg.log_level.as_str()),
        cfg.log.file.as_ref().map(|path| FileLogConfig {
            path: path.clone(),
            max_bytes: cfg.log.max_bytes,
            keep_files: cfg.log.keep_files,
        }),
        Some(health.clone()),
    );

    // Load the persisted state first: the startup banner must say whether this
    // process is enrolling for the first time or resuming an existing node
    // (after a console password reset / reboot, that is the first thing to
    // check).
    // The same store goes to the rotation engine, which is why the write health
    // is recorded inside `StateStore::save` rather than at each call site.
    let store = StateStore::new(cfg.state_path()).with_health(health.clone());
    let mut state =
        load_state_or_wait(&store, STATE_READ_RETRY, STATE_READ_LIMIT, health.as_ref()).await?;
    let restored = state.server_id.is_some() && state.server_token.is_some();
    // Only builds an HTTP client; the metering probe needs it before enrollment.
    let host: Arc<dyn Host> = Arc::new(RealHost::new()?);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %config_path.display(),
        state_file = %cfg.state_path().display(),
        log_file = %log_file
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "disabled".to_string()),
        control_plane = %control_host(&cfg.control_plane_url),
        control_port = cfg.control_port,
        mode = if restored { "restored" } else { "cold" },
        persisted_desired = state.last_desired.is_some(),
        "veyl-agent starting"
    );

    // The desktop connects to `https://<public-ip>:32100`; the leaf SAN and the
    // MCP Host allow-list both need that address. cloud-init does not pass it,
    // so ask the droplet metadata service unless the config says otherwise.
    if cfg.public_host.is_none() && cfg.detect_public_ip {
        match detect_public_ip(&cfg.metadata_url).await {
            Some(ip) => cfg.public_host = Some(ip),
            None => tracing::warn!(
                "could not detect the public IP; set public_host in the config"
            ),
        }
    }

    // Identity owns the leaf, the root PEM and the dynamic Host allow-list.
    // Loading never creates a certificate: a node whose leaf is missing, stale
    // or expiring asks the control plane to sign one (contract §4).
    let identity = Arc::new(Identity::load(
        &cfg.cert_dir,
        &cfg.allowed_hosts,
        cfg.public_host.clone(),
    )?);
    if identity.servable() {
        tracing::info!(
            leaf_fingerprint = %identity.leaf_fingerprint(),
            ca_fingerprint = %cert::ca_fingerprint(&identity.certs().ca_cert)
                .unwrap_or_else(|_| "<none>".into()),
            needs_new_cert = identity.needs_new_cert(),
            "TLS identity loaded"
        );
    } else {
        tracing::warn!(
            "no usable TLS certificate on disk; waiting for the control plane to issue one"
        );
    }

    let plane = ControlPlane::new(&cfg.control_plane_url)?
        .with_enroll_url(cfg.enroll_url.clone())
        .with_fail_url(cfg.fail_url.clone());

    // A unit with `Type=exec` is active as soon as `execve` succeeds — long
    // before the probe answers — so cloud-init cannot use `is-active` to learn
    // whether this node can meter. `/run/veyl-agent/ready` is that signal.
    clear_ready(host.as_ref()).await;

    // Prove that metering works before enrolling: `/v1/agent/fail` only accepts
    // an unconsumed enrollment token, so a cold node that cannot read the
    // counter has to report before `ensure_identity` spends that token.
    //
    // A restored node is never failed this way: exiting would crash-loop it and
    // the desktop could no longer repair it, while under-counting is the safe
    // direction.
    match traffic::probe(host.as_ref()).await {
        Ok(_) => mark_ready(host.as_ref()).await,
        Err(e) if restored => tracing::error!(
            error = %e,
            "metering probe failed; continuing, this node will under-count traffic"
        ),
        Err(e) => {
            tracing::error!(error = %e, "metering probe failed; the build cannot meter");
            plane
                .report_install_failure(cfg.enrollment_token.as_deref(), e)
                .await;
            std::process::exit(1);
        }
    }

    // A cold node has no token yet, so enrollment is the only request that can
    // carry a CSR; a restored node asks afterwards on `/v1/agent/cert`.
    let enroll_request = if state.server_token.is_none() {
        Some(cert::request_leaf(&identity.cert_hosts())?)
    } else {
        None
    };
    let enrolled = ensure_identity(
        &cfg,
        &plane,
        &mut state,
        &store,
        enroll_request.as_ref().map(|req| req.csr_b64()),
        health.as_ref(),
    )
    .await?;
    let Enrolled {
        server_id,
        server_token,
        desired: enrolled_desired,
        token_public_key,
        ops_token_public_key,
        cert: enroll_cert,
    } = enrolled;
    let signer = resolve_signer_pubkey(&cfg, token_public_key.as_deref())?;
    let ops_signer = resolve_ops_signer_pubkey(ops_token_public_key.as_deref());
    tracing::info!(
        server_id = %server_id,
        ops_tickets = ops_signer.is_some(),
        "identity ready"
    );

    let mut leaf_installed = false;
    if let (Some(req), Some((cert_pem, ca_pem))) = (&enroll_request, enroll_cert.as_ref()) {
        match identity.install_issued(req, cert_pem, ca_pem, None) {
            Ok(()) => {
                leaf_installed = true;
                tracing::info!(
                    fingerprint = %identity.leaf_fingerprint(),
                    "installed the leaf issued at enrollment"
                );
            }
            Err(e) => tracing::warn!(
                error = %e,
                "could not install the enrollment certificate; requesting a new one"
            ),
        }
    }

    // Blocks only when nothing servable is on disk; a stale-but-usable leaf
    // keeps serving while the replacement is retried every 6 hours.
    leaf_installed |= ensure_leaf(&identity, &plane, &server_token).await;
    let leaf_fp = identity.leaf_fingerprint();
    remember_leaf_fingerprint(&mut state, &store, &leaf_fp);

    // The sing-box apply between here and `reannounce_active` can take minutes,
    // and until this report lands clients are handed the old root/fingerprint.
    if leaf_installed {
        report_new_leaf(
            &plane,
            &server_token,
            &identity,
            enrolled_desired.as_ref(),
            state.last_desired.as_ref(),
        )
        .await;
    }

    let cert_plane = plane.clone();
    let cert_token = server_token.clone();
    let control: Arc<dyn ControlApi> = Arc::new(ControlSession::new(plane, server_token));
    // A 409 means the token is no longer valid for this server (consumed,
    // expired, or the server was destroyed). Nothing else can be done locally:
    // say what the operator has to do and serve whatever was persisted.
    let (desired, desired_origin) = match enrolled_desired {
        Some(desired) => {
            // The enrollment response carried the desired state: that is a
            // successful delivery, not "never fetched".
            health.record_success(HealthKey::Desired, auth::now_unix());
            (Some(desired), DesiredOrigin::Live)
        }
        None => {
            let fetched = fetch_desired_with_retries(control.as_ref(), health.as_ref()).await;
            let origin = desired_origin(&fetched, state.last_desired.is_some());
            let desired = match fetched {
                DesiredFetch::Found(desired) => Some(desired),
                DesiredFetch::Unavailable => {
                    let fallback = state.last_desired.as_ref().map(StoredDesired::to_desired);
                    if fallback.is_some() {
                        tracing::warn!(
                            "control plane unreachable; using the persisted desired state"
                        );
                    }
                    fallback
                }
                DesiredFetch::Terminal(message) => {
                    tracing::error!(
                        status = 409,
                        reason = %message,
                        error = %message,
                        "control plane rejected the server token (expired or the server was destroyed); this node must be rebuilt"
                    );
                    let fallback = state.last_desired.as_ref().map(StoredDesired::to_desired);
                    if fallback.is_some() {
                        tracing::warn!(
                            "serving the persisted desired state until the node is rebuilt"
                        );
                    }
                    fallback
                }
            };
            (desired, origin)
        }
    };
    let desired_view = DesiredView {
        origin: desired_origin,
        // Only a snapshot's own write time means anything; a live state has no
        // snapshot timestamp to report.
        snapshot_at: if desired_origin == DesiredOrigin::Snapshot {
            state.last_desired.as_ref().map(|d| d.at_unix)
        } else {
            None
        },
    };

    // The desired state is authoritative for the control port. Reject a control
    // port inside the SS band (the shared firewall only opens 32100).
    let configured_control_port = cfg.control_port;
    let control_port = desired
        .as_ref()
        .map(|d| d.control_port)
        .unwrap_or(configured_control_port);
    if (cfg.port_band[0]..=cfg.port_band[1]).contains(&control_port) {
        tracing::error!(
            control_port,
            "desired control_port is inside the SS band; using configured port"
        );
    } else if control_port != configured_control_port {
        cfg.control_port = control_port;
    }
    if let Some(d) = &desired {
        tracing::info!(
            port = d.port,
            control_port = d.control_port,
            singbox_version = %d.singbox.version.trim_start_matches('v'),
            singbox_sha256 = %short_sha(&d.singbox.sha256),
            "desired state resolved"
        );
    }
    tracing::info!(
        control_port = cfg.control_port,
        configured = configured_control_port,
        source = if desired.is_some() { "desired" } else { "config" },
        "control port"
    );

    let singbox =
        Arc::new(SingBox::new(cfg.singbox.clone(), host.clone()).with_health(health.clone()));
    // Outbound metering is independent of everything below: it logs its own
    // errors and never delays sing-box, credentials or the MCP endpoint.
    let meter = Arc::new(TrafficMeter::new(
        host.clone(),
        control.clone(),
        cfg.state_dir.join("traffic.json"),
        cfg.traffic.clone(),
        health.clone(),
    ));
    let rotation_view = crate::state::PendingRotationHandle::default();
    let engine = Arc::new(
        RotationEngine::new(
            Arc::new(cfg.clone()),
            singbox,
            control,
            Arc::new(Mutex::new(state)),
            store,
            identity.clone(),
        )
        .with_health(health.clone())
        .with_rotation_view(rotation_view.clone()),
    );

    let bind_ip: IpAddr = cfg.control_bind.parse().context("control_bind")?;
    let addr = SocketAddr::new(bind_ip, cfg.control_port);
    if cfg.public_host.is_none() && cfg.allowed_hosts.is_empty() {
        tracing::warn!(
            "no public_host/allowed_hosts configured; the MCP endpoint will reject non-localhost Host headers"
        );
    }
    let rotator: Arc<dyn Rotator> = engine.clone();
    // Bind the MCP endpoint *before* the first apply: install/download can take
    // minutes and the desktop must be able to reach the agent meanwhile.
    let replay_path = cfg.state_dir.join("jtis.json");
    let mut handle: AgentHandle = start_agent_with_certs(
        addr,
        identity.clone(),
        &server_id,
        signer,
        ops_signer,
        rotator,
        false,
        Some(replay_path),
        Some(meter.clone()),
        desired_view,
        rotation_view,
        cfg.admin_origin.clone(),
    )
    .await?;

    tracing::info!(
        bind = %addr,
        public_host = %cfg.public_host.as_deref().unwrap_or("<unknown>"),
        "agent ready"
    );

    // On a cold node the startup probe has already created the counter table,
    // before enrollment. This first tick either seeds the baseline from the
    // current counter (no state file) or accumulates the delta since the last
    // save. Neither path can fail here — every error is a log line.
    meter.tick_now().await;

    if let Some(desired) = &desired {
        tracing::info!(
            port = desired.port,
            singbox_version = %desired.singbox.version.trim_start_matches('v'),
            singbox_sha256 = %short_sha(&desired.singbox.sha256),
            "checking desired state on startup"
        );
        if let Err(e) = apply_startup_desired(&engine, desired, health.as_ref()).await {
            // Keep running: the control endpoint must stay reachable, and an
            // upgrade / rebuild can still fix the node from the desktop.
            tracing::error!(kind = ?e.kind, error = %e.public_message(), "startup apply failed");
        }
    } else {
        tracing::warn!(
            "no desired state at startup; the node serves nothing until an upgrade or a rebuild"
        );
    }

    // An `active` report can be lost even though the apply worked (the control
    // plane would then keep the machine in installing/verifying and sweep it).
    // Say it again; the endpoint is idempotent for an already-active machine.
    engine.reannounce_active().await;

    // The desired state is never polled again. The remaining timers repair a
    // public IP the metadata service did not answer for at startup and meter
    // outbound traffic.
    let mut ip_retries_left = IP_RETRY_ATTEMPTS;
    let mut ip_retry = tokio::time::interval(IP_RETRY_INTERVAL);
    ip_retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ip_retry.tick().await;

    let mut traffic_tick = tokio::time::interval(Duration::from_secs(cfg.traffic.read_secs));
    traffic_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    traffic_tick.tick().await;

    let mut cert_tick = tokio::time::interval(CERT_RETRY_INTERVAL);
    cert_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    cert_tick.tick().await;

    // A late-detected public IP gets its own short retry window; `None` means
    // nothing is scheduled. It is deliberately not keyed off `public_host()`,
    // which is already set by the time the first attempt happens.
    let mut ip_cert_retry_at: Option<tokio::time::Instant> = None;

    // Create the signal streams once, before the loop: tokio never restores the
    // default action once a handler is installed, and a signal that arrives
    // with no live stream is dropped. A stream owned here survives every
    // `select!`, so a SIGTERM landing inside a slow branch (a report, a leaf
    // request) is buffered and handled on the next iteration instead of lost.
    use tokio::signal::unix::{signal, SignalKind};
    let mut sigterm = signal(SignalKind::terminate()).ok();
    let mut sigint = signal(SignalKind::interrupt()).ok();
    if sigterm.is_none() {
        tracing::warn!("cannot listen for SIGTERM; only Ctrl-C will flush and exit");
    }

    loop {
        tokio::select! {
            _ = shutdown_signal(&mut sigterm, &mut sigint) => {
                tracing::info!("shutting down");
                // systemd sends SIGTERM and then kills the process, so the
                // last window gets one bounded attempt at the disk. The
                // timeout bounds only the outer wait: the final save is a
                // synchronous write, so a hung device still holds the exit.
                if tokio::time::timeout(Duration::from_secs(10), meter.shutdown_flush())
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        "traffic: final flush timed out; exiting without the last window"
                    );
                }
                break;
            }
            // If the MCP task dies the process must die too, or the unit stays
            // "active" with nothing listening on 32100.
            stopped = crate::supervise_mcp(&mut handle.task) => {
                match stopped {
                    Ok(()) => tracing::error!(
                        "MCP server task exited; exiting so systemd restarts the agent"
                    ),
                    Err(e) => tracing::error!(
                        error = %e,
                        "MCP server task stopped; exiting so systemd restarts the agent"
                    ),
                }
                std::process::exit(1);
            }
            // The public IP may have been unavailable at startup. Retry the
            // metadata probe a few times; on success re-sign the leaf and
            // refresh the registration so the control plane hands out the new
            // fingerprint. Three misses and the config has to say the host.
            _ = ip_retry.tick(),
                if ip_retries_left > 0
                    && identity.public_host().is_none()
                    && cfg.detect_public_ip =>
            {
                ip_retries_left -= 1;
                match detect_public_ip(&cfg.metadata_url).await {
                    Some(ip) => {
                        let changed = identity.note_public_host(&ip);
                        if changed || identity.needs_new_cert() {
                            match issue_leaf(&identity, &cert_plane, &cert_token).await {
                                Ok(fingerprint) => {
                                    ip_cert_retry_at = None;
                                    tracing::info!(
                                        public_ip = %ip,
                                        fingerprint = %fingerprint,
                                        "issued a leaf for the detected public IP"
                                    );
                                    engine.record_cert_fingerprint(&fingerprint);
                                    engine.report_registration().await;
                                }
                                Err((permanent, error)) => {
                                    // The allow-list already has the IP; without a
                                    // leaf that carries it every handshake fails, so
                                    // retry far sooner than the 6-hour renewal tick.
                                    match ip_cert_retry_delay(false, true, permanent) {
                                        Some(delay) => {
                                            ip_cert_retry_at =
                                                Some(tokio::time::Instant::now() + delay);
                                            tracing::warn!(
                                                public_ip = %ip,
                                                error = %error,
                                                retry_in_secs = delay.as_secs(),
                                                "could not issue a leaf for the detected public IP; keeping the existing certificate"
                                            );
                                        }
                                        None => {
                                            ip_cert_retry_at = None;
                                            tracing::warn!(
                                                public_ip = %ip,
                                                error = %error,
                                                "the control plane rejected the certificate for the detected public IP"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None if ip_retries_left == 0 => tracing::error!(
                        attempts = IP_RETRY_ATTEMPTS,
                        "the public IP is still unknown; set public_host or allowed_hosts in the config"
                    ),
                    None => {}
                }
            }
            // The late-IP issuance, retried on a short timer until it lands.
            // Fixed to this task only, so a failure does not wait for the
            // 6-hour renewal tick (the Host allow-list already accepts the IP).
            _ = tokio::time::sleep_until(
                ip_cert_retry_at.unwrap_or_else(tokio::time::Instant::now)
            ),
                if ip_cert_retry_at.is_some() =>
            {
                ip_cert_retry_at = None;
                if identity.needs_new_cert() {
                    match issue_leaf(&identity, &cert_plane, &cert_token).await {
                        Ok(fingerprint) => {
                            tracing::info!(
                                fingerprint = %fingerprint,
                                "issued the certificate for the detected public IP"
                            );
                            engine.record_cert_fingerprint(&fingerprint);
                            engine.report_registration().await;
                        }
                        Err((permanent, error)) => {
                            match ip_cert_retry_delay(false, true, permanent) {
                                Some(delay) => {
                                    ip_cert_retry_at =
                                        Some(tokio::time::Instant::now() + delay);
                                    tracing::warn!(
                                        error = %error,
                                        retry_in_secs = delay.as_secs(),
                                        "the certificate for the detected public IP was not issued; retrying"
                                    );
                                }
                                None => {
                                    ip_cert_retry_at = None;
                                    tracing::warn!(
                                        error = %error,
                                        "the control plane rejected the certificate for the detected public IP; not retrying"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            // Renewal, migration and repair: a leaf inside the 30-day window or
            // one the current root did not sign. The TLS acceptor cache picks up
            // the new fingerprint without a restart.
            _ = cert_tick.tick() => {
                // An install can succeed while its reload fails: the marker on
                // disk then says "current" and `needs_new_cert` never fires,
                // while the acceptor cache keeps serving the old leaf. Checked
                // before the issuance branch on every tick.
                match identity.sync_from_disk() {
                    Ok(true) => tracing::info!(
                        fingerprint = %identity.leaf_fingerprint(),
                        "picked up the leaf on disk"
                    ),
                    Ok(false) => {}
                    Err(error) => {
                        let message = format!("read the leaf on disk: {error:#}");
                        identity.record_renewal_failure(&message);
                        tracing::warn!(
                            error = %message,
                            "could not pick up the leaf on disk; keeping the current certificate"
                        );
                    }
                }
                if identity.needs_new_cert() {
                    match issue_leaf(&identity, &cert_plane, &cert_token).await {
                        Ok(fingerprint) => {
                            tracing::info!(fingerprint = %fingerprint, "replaced the TLS leaf");
                            engine.record_cert_fingerprint(&fingerprint);
                            engine.report_registration().await;
                        }
                        Err((permanent, error)) => tracing::warn!(
                            permanent,
                            error = %error,
                            "leaf renewal failed; retrying in 6 hours"
                        ),
                    }
                }
            }
            // Metering: read the counter, accumulate, report when due. Every
            // error inside `tick` is a log line, never a process event.
            _ = traffic_tick.tick() => {
                meter.tick_now().await;
                // A `rotated` report whose response was lost converges here
                // without waiting for the next tool call; nothing is sent when
                // no report is frozen. Bounded so a hung control plane cannot
                // starve the meter, and run after it so metering never waits.
                if tokio::time::timeout(
                    ROTATION_FLUSH_BUDGET,
                    engine.flush_pending_rotation(),
                )
                .await
                .is_err()
                {
                    tracing::warn!(
                        "the frozen rotation report timed out; retrying on the next tick"
                    );
                }
            }
        }
    }

    handle.shutdown().await;
    Ok(())
}

/// Resolve when SIGTERM (what `systemctl stop`/`restart`/`reboot` sends) or
/// SIGINT (Ctrl-C in a console) is delivered. The streams are borrowed, never
/// created here: recreating them per iteration dropped any signal that arrived
/// during a slow branch body, and tokio would not fall back to the default
/// action either, so the systemd stop got swallowed instead of flushing.
async fn shutdown_signal(
    terminate: &mut Option<tokio::signal::unix::Signal>,
    interrupt: &mut Option<tokio::signal::unix::Signal>,
) {
    // Both streams could not be installed (practically never): the Ctrl-C
    // handler is the only remaining way to notice a stop at all.
    if terminate.is_none() && interrupt.is_none() {
        let _ = tokio::signal::ctrl_c().await;
        return;
    }
    tokio::select! {
        _ = recv(terminate) => {}
        _ = recv(interrupt) => {}
    }
}

/// Await one delivery on a stream that may not exist; a missing stream never
/// resolves, which leaves the other branch in charge.
async fn recv(stream: &mut Option<tokio::signal::unix::Signal>) {
    match stream {
        Some(stream) => {
            stream.recv().await;
        }
        None => std::future::pending().await,
    }
}

/// Drop any readiness file left by a previous boot: `/run` is a tmpfs that
/// survives `systemctl restart`, and cloud-init must not read last boot's
/// signal for this one.
async fn clear_ready(host: &dyn Host) {
    if let Err(e) = host.remove(Path::new(READY_FILE)).await {
        tracing::warn!(error = %e, "could not remove a stale readiness file");
    }
}

/// Tell cloud-init the metering probe passed. Written on a restored node too —
/// harmless, and it keeps one code path. A failure is only logged: the node can
/// still serve, and cloud-init's own timeout is the backstop.
async fn mark_ready(host: &dyn Host) {
    if let Err(e) = host.write(Path::new(READY_FILE), b"ok\n", 0o644).await {
        tracing::error!(error = %e, "could not write the readiness file");
    }
}

/// Scheme host and port only: never log the path or query of a control-plane
/// URL (they can carry one-time tokens).
fn control_host(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or("<no-host>");
            match parsed.port_or_known_default() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        Err(_) => "<invalid>".to_string(),
    }
}

fn short_sha(sha: &str) -> String {
    let sha = sha.trim();
    if sha.is_empty() {
        "<none>".to_string()
    } else {
        sha.chars().take(8).collect()
    }
}

fn resolve_signer_pubkey(cfg: &AgentConfig, jwk: Option<&str>) -> Result<VerifyingKey> {
    if let Some(jwk) = jwk {
        match auth::parse_verifying_key_jwk(jwk) {
            Ok(key) => return Ok(key),
            Err(e) => tracing::warn!(error = %e, "invalid token_public_key from enroll"),
        }
    }
    let hex = BUILTIN_SIGNER_PUBKEY
        .or(cfg.signer_pubkey.as_deref())
        .context(
            "no token public key: enroll did not return one, and neither signer_pubkey nor VEYL_AGENT_SIGNER_PUBKEY is set",
        )?;
    auth::parse_verifying_key_hex(hex)
}

/// The ops key comes only from enroll — never a built-in or a config fallback,
/// so an unconfigured control plane simply means no ops tickets. A key that
/// fails to parse is treated the same way, loudly.
fn resolve_ops_signer_pubkey(jwk: Option<&str>) -> Option<VerifyingKey> {
    let jwk = jwk?;
    match auth::parse_verifying_key_jwk(jwk) {
        Ok(key) => Some(key),
        Err(e) => {
            tracing::warn!(
                error = %e,
                "invalid ops_token_public_key from enroll; ops tickets will not be accepted"
            );
            None
        }
    }
}

async fn detect_public_ip(metadata_url: &str) -> Option<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .ok()?;
    let resp = client.get(metadata_url).send().await.ok()?;
    if !resp.status().is_success() {
        tracing::debug!(status = %resp.status(), "metadata public IP request failed");
        return None;
    }
    let text = resp.text().await.ok()?;
    let ip = text.trim();
    if ip.parse::<IpAddr>().is_err() {
        tracing::warn!(value = %ip, "metadata public IP is not an IP address");
        return None;
    }
    tracing::info!(public_ip = %ip, "detected public IP from metadata");
    Some(ip.to_string())
}

/// Apply the desired state at startup and record the outcome.
/// `apply_if_needed` returns without calling `SingBox::apply` when the config
/// already matches, so this is also where a healthy node gets its
/// `singbox_apply` success stamp (a second stamp after a real apply only
/// refreshes `last_ok_at`).
pub(crate) async fn apply_startup_desired(
    engine: &RotationEngine,
    desired: &DesiredState,
    health: &Health,
) -> std::result::Result<(), RotateError> {
    let outcome = engine.apply_if_needed(desired).await;
    if outcome.is_ok() {
        health.record_success(HealthKey::SingboxApply, auth::now_unix());
    }
    outcome
}

/// Best-effort persistence of the identity state. A failed write must not end
/// the process: the systemd unit restarts it 10 seconds later into the same
/// failure, so the node would never come up while journald fills up. The
/// in-memory values stay authoritative for this run.
fn persist_identity_state(store: &StateStore, state: &AgentState, what: &'static str) -> bool {
    // The health table is recorded inside `StateStore::save`, so the rotation
    // engine's writes show up in the same row as this one.
    match store.save(state) {
        Ok(()) => true,
        Err(e) => {
            tracing::error!(
                what,
                path = %store.path().display(),
                error = %e,
                "identity state could not be written; continuing with the in-memory values"
            );
            false
        }
    }
}

/// Remember the fingerprint of the leaf in use. A failed write only costs one
/// duplicate leaf report after the next restart; it is not worth exiting over.
fn remember_leaf_fingerprint(state: &mut AgentState, store: &StateStore, fingerprint: &str) {
    if fingerprint.is_empty() || state.cert_fingerprint.as_deref() == Some(fingerprint) {
        return;
    }
    state.cert_fingerprint = Some(fingerprint.to_string());
    persist_identity_state(store, state, "certificate fingerprint");
}

/// Apply a successful enrollment to the in-memory state and persist it. The
/// write is best effort: enrollment has already succeeded, and exiting here
/// would kill a node that could otherwise serve until its next restart.
fn apply_enrollment(state: &mut AgentState, store: &StateStore, enrollment: &Enrollment) -> bool {
    state.server_id = Some(enrollment.server_id.clone());
    state.server_token = Some(enrollment.server_token.clone());
    if let Some(jwk) = &enrollment.token_public_key {
        state.agent_token_public_key = Some(jwk.clone());
    }
    // Mirror the response exactly: a re-enroll without an ops key must not keep
    // trusting an older one.
    state.agent_ops_token_public_key = enrollment.ops_token_public_key.clone();
    // The password is only guaranteed to be in this response; keep it so a
    // restart survives a control-plane outage.
    state.last_desired = Some(StoredDesired::from_desired(
        &enrollment.desired,
        auth::now_unix(),
    ));
    persist_identity_state(store, state, "enrollment")
}

/// Turn a successful enrollment into [`Enrolled`]. Deliberately infallible:
/// the state write already happened (or failed with a log line), and the
/// caller must keep running either way.
fn finish_enrollment(enrollment: Enrollment) -> Enrolled {
    let cert = match (enrollment.cert_pem, enrollment.ca_pem) {
        (Some(cert_pem), Some(ca_pem)) => Some((cert_pem, ca_pem)),
        _ => None,
    };
    Enrolled {
        server_id: enrollment.server_id,
        server_token: enrollment.server_token,
        desired: Some(enrollment.desired),
        token_public_key: enrollment.token_public_key,
        ops_token_public_key: enrollment.ops_token_public_key,
        cert,
    }
}

fn status_of(err: &ControlError) -> Option<u16> {
    match err {
        ControlError::Status { status, .. } => Some(*status),
        ControlError::Transport(_) | ControlError::Decode(_) => None,
    }
}

/// The operator-facing line for an answer that a quick retry cannot change.
/// The control-plane log carries the client IP and address family on a 403, so
/// point at it instead of duplicating those fields here.
fn log_enroll_long_backoff(e: &ControlError) {
    let reason = terminal_reason(e);
    match status_of(e) {
        Some(403) => tracing::error!(
            status = 403,
            reason = %reason,
            retry_in_secs = LONG_BACKOFF.as_secs(),
            "the control plane rejected enrollment (IP binding or token); see its log for origin/family; retrying in 10 minutes"
        ),
        Some(404) => tracing::error!(
            status = 404,
            reason = %reason,
            retry_in_secs = LONG_BACKOFF.as_secs(),
            "the control plane does not know this enrollment token (the server was destroyed or cleaned up); this node cannot heal itself and should be rebuilt; retrying in 10 minutes"
        ),
        Some(409) => tracing::error!(
            status = 409,
            reason = %reason,
            retry_in_secs = LONG_BACKOFF.as_secs(),
            "enrollment returned 409: the token expired or the server was destroyed; rebuild this node; retrying in 10 minutes"
        ),
        _ => tracing::error!(
            reason = %reason,
            retry_in_secs = LONG_BACKOFF.as_secs(),
            "enrollment returned a terminal answer; retrying in 10 minutes"
        ),
    }
}

async fn ensure_identity(
    cfg: &AgentConfig,
    plane: &dyn EnrollApi,
    state: &mut AgentState,
    store: &StateStore,
    csr_b64: Option<&str>,
    health: &Health,
) -> Result<Enrolled> {
    if let (Some(id), Some(token)) = (&state.server_id, &state.server_token) {
        // Nothing was requested this process, so nothing is stamped: a success
        // here would be green for a request that never happened.
        return Ok(Enrolled {
            server_id: id.clone(),
            server_token: token.clone(),
            desired: None,
            token_public_key: state.agent_token_public_key.clone(),
            ops_token_public_key: state.agent_ops_token_public_key.clone(),
            cert: None,
        });
    }
    let Some(enrollment_token) = cfg.enrollment_token.as_deref() else {
        bail!("not enrolled and no enrollment_token in the config");
    };

    // Two shapes of long backoff, deliberately different:
    // - 409 is terminal for this token (spent, expired, destroyed): the first
    //   answer already decides it, so wait 10 minutes immediately.
    // - 403 (IP binding rejected) and 404 (the control plane does not know the
    //   token: the server was destroyed or cleaned up) take one round of three
    //   quick retries first, then the same 10-minute wait. Do not merge the
    //   two paths: moving 409 into the round would burn three doomed requests,
    //   and moving 403/404 out of it would drop the retry that a transient
    //   race can still resolve.
    // 429/5xx/transport keep the short exponential retry.
    let mut backoff = ENROLL_BACKOFF_START;
    'enroll: loop {
        let mut last: Option<ControlError> = None;
        for attempt in 1..=3 {
            match plane.enroll(enrollment_token, csr_b64).await {
                Ok(enrollment) => {
                    health.record_success(HealthKey::Enroll, auth::now_unix());
                    tracing::info!(
                        server_id = %enrollment.server_id,
                        port = enrollment.desired.port,
                        control_port = enrollment.desired.control_port,
                        singbox_version = %enrollment.desired.singbox.version.trim_start_matches('v'),
                        singbox_sha256 = %short_sha(&enrollment.desired.singbox.sha256),
                        token_public_key = enrollment.token_public_key.is_some(),
                        ops_token_public_key = enrollment.ops_token_public_key.is_some(),
                        certificate = enrollment.cert_pem.is_some(),
                        "enrolled with the control plane"
                    );
                    apply_enrollment(state, store, &enrollment);
                    return Ok(finish_enrollment(enrollment));
                }
                Err(e) => {
                    // One record per failed request: the row counts failed
                    // enroll requests since the last success.
                    health.record(HealthKey::Enroll, auth::now_unix(), &format!("enroll: {e}"));
                    if is_terminal_control_error(&e) {
                        log_enroll_long_backoff(&e);
                        tokio::time::sleep(LONG_BACKOFF).await;
                        continue 'enroll;
                    }
                    let message = redact_sensitive(&e.to_string());
                    tracing::warn!(attempt, error = %message, "enrollment failed");
                    if attempt < 3 {
                        tokio::time::sleep(Duration::from_secs(2u64.pow(attempt))).await;
                    }
                    last = Some(e);
                }
            }
        }
        // The round of quick retries is spent. 403/404 will not change on a
        // short timescale, so pay the long wait and say why.
        if let Some(e) = last
            .as_ref()
            .filter(|e| matches!(status_of(e), Some(403 | 404)))
        {
            log_enroll_long_backoff(e);
            tokio::time::sleep(LONG_BACKOFF).await;
            continue 'enroll;
        }
        // A cold node has no certificate and no token; exiting would leave
        // systemd to crash-loop it. Back off and keep trying while the control
        // plane is unreachable.
        let message = last
            .as_ref()
            .map(|e| redact_sensitive(&e.to_string()))
            .unwrap_or_default();
        tracing::error!(
            error = %message,
            retry_in_secs = backoff.as_secs(),
            "enrollment failed; the node keeps retrying"
        );
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(ENROLL_BACKOFF_MAX);
    }
}

/// The one control-plane call the enrollment loop makes. A narrow seam so tests
/// can drive the documented outcomes (fresh, re-enroll, expired, destroyed,
/// 403, 404, 429) without a network or a running control plane.
#[async_trait::async_trait]
pub(crate) trait EnrollApi: Send + Sync {
    async fn enroll(
        &self,
        token: &str,
        csr_b64: Option<&str>,
    ) -> std::result::Result<Enrollment, ControlError>;
}

#[async_trait::async_trait]
impl EnrollApi for ControlPlane {
    async fn enroll(
        &self,
        token: &str,
        csr_b64: Option<&str>,
    ) -> std::result::Result<Enrollment, ControlError> {
        ControlPlane::enroll(self, token, csr_b64).await
    }
}

/// The one control-plane call a renewal round makes. A narrow seam so tests
/// can stand in a signer without a network or a running control plane.
#[async_trait::async_trait]
pub(crate) trait CertIssuer: Send + Sync {
    async fn request_cert(
        &self,
        server_token: &str,
        csr_b64: &str,
    ) -> std::result::Result<IssuedCert, CertError>;
}

#[async_trait::async_trait]
impl CertIssuer for ControlPlane {
    async fn request_cert(
        &self,
        server_token: &str,
        csr_b64: &str,
    ) -> std::result::Result<IssuedCert, CertError> {
        ControlPlane::request_cert(self, server_token, csr_b64).await
    }
}

/// One request/install round: fresh key, CSR, `POST /v1/agent/cert`, install.
/// Returns the new leaf fingerprint, or `(permanent, message)` where a permanent
/// failure means asking again with the same host list cannot succeed.
pub(crate) async fn issue_leaf(
    identity: &Identity,
    plane: &dyn CertIssuer,
    server_token: &str,
) -> std::result::Result<String, (bool, String)> {
    let req = match cert::request_leaf(&identity.cert_hosts()) {
        Ok(req) => req,
        Err(e) => {
            let message = format!("generate a CSR: {e:#}");
            identity.record_renewal_failure(&message);
            return Err((false, message));
        }
    };
    match plane.request_cert(server_token, req.csr_b64()).await {
        Ok(issued) => {
            if let Err(e) =
                identity.install_issued(&req, &issued.cert_pem, &issued.ca_pem, issued.not_after)
            {
                let message = format!("install the issued certificate: {e:#}");
                identity.record_renewal_failure(&message);
                return Err((false, message));
            }
            identity.record_renewal_success();
            Ok(identity.leaf_fingerprint())
        }
        Err(e) => {
            let message = e.to_string();
            identity.record_renewal_failure(&message);
            Err((!e.retryable(), message))
        }
    }
}

/// What to do after one failed replacement round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeafRetry {
    /// The leaf on disk still works: keep serving, retry on the next tick.
    KeepServing,
    /// Nothing servable and the failure may pass: wait, then try again.
    Backoff(Duration),
    /// Nothing servable and the same request cannot succeed (bad token,
    /// rejected SANs): wait a long time before asking again.
    LongSleep(Duration),
}

fn leaf_retry_decision(servable: bool, permanent: bool, backoff: Duration) -> LeafRetry {
    if servable {
        LeafRetry::KeepServing
    } else if permanent {
        LeafRetry::LongSleep(CERT_RETRY_INTERVAL)
    } else {
        LeafRetry::Backoff(backoff.min(CERT_BOOTSTRAP_BACKOFF_MAX))
    }
}

/// Delay before retrying the certificate for a late-detected public IP.
/// `None` means stop: the attempt already succeeded, nothing was attempted, or
/// a permanent rejection means asking again cannot help.
fn ip_cert_retry_delay(issued: bool, failed: bool, permanent: bool) -> Option<Duration> {
    if issued || !failed || permanent {
        None
    } else {
        Some(IP_CERT_RETRY_INTERVAL)
    }
}

/// Make sure this process has a leaf worth serving. A stale but parseable leaf
/// keeps serving while one replacement round is attempted; with nothing
/// servable this blocks (backing off) until the control plane signs one, and
/// the caller only starts listening afterwards (contract §4).
///
/// Returns true when a new leaf was installed, so the caller can report it
/// before the next scheduled report.
pub(crate) async fn ensure_leaf(
    identity: &Identity,
    plane: &dyn CertIssuer,
    server_token: &str,
) -> bool {
    let mut backoff = CERT_BOOTSTRAP_BACKOFF_START;
    loop {
        if !identity.needs_new_cert() {
            return false;
        }
        match issue_leaf(identity, plane, server_token).await {
            Ok(fingerprint) => {
                tracing::info!(
                    fingerprint = %fingerprint,
                    "installed a control-plane signed leaf"
                );
                return true;
            }
            Err((permanent, error)) => {
                // install_leaf may have restored the pair that was in use, so
                // the decision has to come from what is on disk *now*, not
                // from a snapshot taken before the attempt.
                let servable = identity.servable();
                match leaf_retry_decision(servable, permanent, backoff) {
                    LeafRetry::KeepServing => {
                        tracing::warn!(
                            error = %error,
                            "could not replace the TLS leaf; keeping the existing certificate until the next retry"
                        );
                        return false;
                    }
                    LeafRetry::LongSleep(wait) => {
                        tracing::error!(
                            error = %error,
                            retry_in_secs = wait.as_secs(),
                            "the control plane rejected the certificate request"
                        );
                        tokio::time::sleep(wait).await;
                        backoff = CERT_BOOTSTRAP_BACKOFF_START;
                    }
                    LeafRetry::Backoff(wait) => {
                        tracing::warn!(
                            error = %error,
                            retry_in_secs = wait.as_secs(),
                            "no usable TLS certificate yet; retrying"
                        );
                        tokio::time::sleep(wait).await;
                        backoff = (backoff * 2).min(CERT_BOOTSTRAP_BACKOFF_MAX);
                    }
                }
            }
        }
    }
}

/// Send a minimal `verifying` report carrying the new fingerprint and root. The
/// control plane hands both to clients, so a leaf that is only on disk still
/// leaves them pinning the old one.
async fn report_new_leaf(
    plane: &ControlPlane,
    server_token: &str,
    identity: &Identity,
    enrolled: Option<&DesiredState>,
    persisted: Option<&StoredDesired>,
) {
    let desired = match enrolled {
        Some(desired) => Some(desired.clone()),
        None => persisted.map(StoredDesired::to_desired),
    };
    let Some(desired) = desired else {
        tracing::warn!(
            "a new certificate was installed but no desired state is known; the next report carries it"
        );
        return;
    };
    let body = ReportRequest::new(
        Stage::Verifying,
        desired.port,
        desired.control_port,
        &identity.leaf_fingerprint(),
        &identity.ca_pem(),
    )
    .with_singbox_version(desired.singbox.version.clone());
    match plane.report(server_token, &body).await {
        Ok(()) => tracing::info!(
            fingerprint = %identity.leaf_fingerprint(),
            "reported the new certificate to the control plane"
        ),
        Err(e) => tracing::warn!(error = %e, "could not report the new certificate"),
    }
}

/// Where the startup desired state came from, for `get_status`. Pure so the
/// whole matrix is testable without a network or a clock. Enrollment never
/// reaches this function: its answer is `Live` by definition.
fn desired_origin(fetched: &DesiredFetch, has_snapshot: bool) -> DesiredOrigin {
    match fetched {
        DesiredFetch::Found(_) => DesiredOrigin::Live,
        DesiredFetch::Unavailable | DesiredFetch::Terminal(_) if has_snapshot => {
            DesiredOrigin::Snapshot
        }
        _ => DesiredOrigin::None,
    }
}

async fn fetch_desired_with_retries(control: &dyn ControlApi, health: &Health) -> DesiredFetch {
    for attempt in 1..=3 {
        match control.desired_state().await {
            Ok(desired) => {
                health.record_success(HealthKey::Desired, auth::now_unix());
                return DesiredFetch::Found(desired);
            }
            Err(e) if is_terminal_control_error(&e) => {
                let message = terminal_reason(&e);
                health.record(HealthKey::Desired, auth::now_unix(), &message);
                return DesiredFetch::Terminal(message);
            }
            Err(e) => {
                tracing::warn!(attempt, error = %e, "desired-state fetch failed");
                health.record(HealthKey::Desired, auth::now_unix(), &e.to_string());
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(2u64.pow(attempt))).await;
                }
            }
        }
    }
    DesiredFetch::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unreadable_state_file_is_awaited_not_reset() {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-wait-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        // 目录当文件读必然报 IO 错误：权限/IO 这条路径可以稳定复现。
        std::fs::create_dir(&path).unwrap();
        let store = StateStore::new(&path);
        let retry = Duration::from_millis(5);

        let still_waiting = tokio::time::timeout(
            Duration::from_millis(60),
            load_state_or_wait(&store, retry, Duration::from_secs(60), &Health::new()),
        )
        .await;
        assert!(
            still_waiting.is_err(),
            "an IO error must keep waiting, not return a default state"
        );
        assert!(path.exists(), "an unreadable file must not be moved aside");

        // 文件恢复可读后继续启动，用的是盘上的状态。
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(
            &path,
            br#"{"server_id":"srv_1","server_token":"agt_x"}"#, // secret-scan:allow 测试夹具
        )
        .unwrap();
        let state = tokio::time::timeout(
            Duration::from_secs(2),
            load_state_or_wait(&store, retry, Duration::from_secs(60), &Health::new()),
        )
        .await
        .expect("continues once the file is readable")
        .expect("the readable file is not an error");
        assert_eq!(state.server_id.as_deref(), Some("srv_1"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_state_file_that_never_heals_ends_startup_with_an_error() {
        let dir = test_dir("state-limit");
        let path = dir.join("state.json");
        // A directory in the file's place: unreadable for good, no permissions
        // needed (root ignores those).
        std::fs::create_dir(&path).unwrap();
        let store = StateStore::new(&path);
        let health = Health::new();

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            // Injected limits keep the test fast; the production pair is
            // STATE_READ_RETRY / STATE_READ_LIMIT.
            load_state_or_wait(
                &store,
                Duration::from_millis(5),
                Duration::from_millis(25),
                &health,
            ),
        )
        .await
        .expect("the wait limit is enforced in-process, not by exiting");

        assert!(
            result.is_err(),
            "a deterministic failure must not wait forever"
        );
        assert!(path.exists(), "the unreadable file is left where it is");
        let read = health_row(&health, HealthKey::IdentityRead);
        assert!(read.total > 0, "the failures that led here are on record");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A config that only carries what `ensure_identity` reads.
    fn enroll_config(dir: &Path) -> AgentConfig {
        let path = dir.join("agent.json");
        std::fs::write(
            &path,
            // secret-scan:allow 测试夹具
            br#"{"control_plane_url":"https://cp.example.com","enrollment_token":"enr_test"}"#,
        )
        .unwrap();
        AgentConfig::load(&path).unwrap()
    }

    /// Scripted `EnrollApi`: one outcome per request, and the paused-clock time
    /// each request was made at, so backoff lengths are measurable.
    struct ScriptedEnroll {
        outcomes: Mutex<std::collections::VecDeque<std::result::Result<Enrollment, ControlError>>>,
        calls: Mutex<Vec<tokio::time::Instant>>,
    }

    impl ScriptedEnroll {
        fn new(outcomes: Vec<std::result::Result<Enrollment, ControlError>>) -> Self {
            Self {
                outcomes: Mutex::new(outcomes.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }

        fn calls_at(&self) -> Vec<tokio::time::Instant> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl EnrollApi for ScriptedEnroll {
        async fn enroll(
            &self,
            _token: &str,
            _csr_b64: Option<&str>,
        ) -> std::result::Result<Enrollment, ControlError> {
            self.calls.lock().unwrap().push(tokio::time::Instant::now());
            match self.outcomes.lock().unwrap().pop_front() {
                Some(outcome) => outcome,
                None => Err(ControlError::Transport(
                    "no more scripted enroll outcomes".into(),
                )),
            }
        }
    }

    fn enroll_status(status: u16, reason: &str) -> ControlError {
        ControlError::Status {
            status,
            body: format!(r#"{{"ok":false,"reason":"{reason}"}}"#),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_cold_node_enrolls_once() {
        let dir = test_dir("enroll-fresh");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![Ok(enrollment())]);
        let mut state = AgentState::default();

        let enrolled = ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("a 200 enroll completes startup");
        assert_eq!(enrolled.server_id, "srv_1");
        assert_eq!(plane.call_count(), 1);
        assert_eq!(state.server_token.as_deref(), Some("agt_secret"));
        let row = health_row(&health, HealthKey::Enroll);
        assert_eq!(row.count, 0);
        assert_eq!(row.total, 0);
        assert!(row.last_ok_at > 0, "a request succeeded in this process");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_restored_identity_makes_no_request_and_stays_unmeasured() {
        let dir = test_dir("enroll-restored");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![]);
        let mut state = AgentState {
            server_id: Some("srv_1".into()),
            server_token: Some("agt_secret".into()), // secret-scan:allow 测试夹具
            ..AgentState::default()
        };

        let enrolled = ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("a restored identity starts without the control plane");
        assert_eq!(enrolled.server_id, "srv_1");
        assert_eq!(plane.call_count(), 0, "no request is worth making");
        let row = health_row(&health, HealthKey::Enroll);
        assert_eq!(row.total, 0);
        assert_eq!(row.count, 0);
        assert_eq!(
            row.last_ok_at, 0,
            "no request this process, so no success stamp"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_that_lost_its_token_re_enrolls() {
        let dir = test_dir("enroll-reenroll");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![Ok(enrollment())]);
        // The id survived, the token did not: this is the re-enroll path.
        let mut state = AgentState {
            server_id: Some("srv_1".into()),
            ..AgentState::default()
        };

        let enrolled = ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("re-enrollment issues a new token");
        assert_eq!(plane.call_count(), 1);
        assert_eq!(enrolled.server_token, "agt_secret");
        let row = health_row(&health, HealthKey::Enroll);
        assert_eq!(row.count, 0);
        assert!(row.last_ok_at > 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_409_waits_ten_minutes_before_asking_again() {
        let dir = test_dir("enroll-expired");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![Err(enroll_status(409, "expired")), Ok(enrollment())]);
        let mut state = AgentState::default();

        let enrolled = ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("the loop keeps retrying instead of giving up");
        assert_eq!(enrolled.server_id, "srv_1");
        let times = plane.calls_at();
        assert_eq!(times.len(), 2);
        assert!(
            times[1] - times[0] >= Duration::from_secs(600),
            "a 409 is terminal for the token: only a long wait makes sense"
        );
        let row = health_row(&health, HealthKey::Enroll);
        assert_eq!(row.total, 1, "the failed request is on record");
        assert_eq!(
            row.count, 0,
            "the later success clears the consecutive count"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_destroyed_server_keeps_retrying_at_the_long_interval() {
        let dir = test_dir("enroll-destroyed");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![
            Err(enroll_status(409, "destroyed")),
            Err(enroll_status(409, "destroyed")),
            Ok(enrollment()),
        ]);
        let mut state = AgentState::default();

        ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("a destroyed server still retries; the operator decides");
        let times = plane.calls_at();
        assert_eq!(times.len(), 3);
        assert!(times[1] - times[0] >= Duration::from_secs(600));
        assert!(times[2] - times[1] >= Duration::from_secs(600));
        assert_eq!(health_row(&health, HealthKey::Enroll).total, 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_429_keeps_the_short_retry() {
        let dir = test_dir("enroll-429");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![
            Err(enroll_status(429, "rate_limited")),
            Ok(enrollment()),
        ]);
        let mut state = AgentState::default();

        ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("the second attempt succeeds");
        let times = plane.calls_at();
        assert_eq!(times.len(), 2);
        let waited = times[1] - times[0];
        assert!(waited >= Duration::from_secs(2));
        assert!(
            waited < Duration::from_secs(60),
            "429 is a quick retry, far below the long backoff"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_of_transport_errors_ends_with_the_round_backoff() {
        let dir = test_dir("enroll-5xx");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![
            Err(ControlError::Transport("connection refused".into())),
            Err(enroll_status(503, "unavailable")),
            Err(ControlError::Transport("connection reset".into())),
            Ok(enrollment()),
        ]);
        let mut state = AgentState::default();

        ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("the next round succeeds");
        let times = plane.calls_at();
        assert_eq!(times.len(), 4, "three retries in the round, then a new one");
        assert!(
            times[2] - times[0] < Duration::from_secs(60),
            "retries inside a round use the short steps"
        );
        assert!(
            times[3] - times[2] >= Duration::from_secs(60),
            "the round backoff starts at ENROLL_BACKOFF_START"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn an_enroll_error_body_never_keeps_a_token_in_the_health_row() {
        let dir = test_dir("enroll-redact");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![Err(ControlError::Status {
            status: 409,
            // secret-scan:allow 测试夹具
            body: r#"{"reason":"agt_SUPERSECRET"}"#.into(),
        })]);
        let mut state = AgentState::default();

        // The 409 sleeps for the long backoff; the paused clock jumps to this
        // timeout first, so the row can be read without waiting.
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            ensure_identity(&cfg, &plane, &mut state, &store, None, &health),
        )
        .await;

        let row = health_row(&health, HealthKey::Enroll);
        assert_eq!(row.count, 1);
        assert!(row.last_error.contains("409"));
        assert!(
            !row.last_error.contains("agt_SUPERSECRET"),
            "a token echoed in the error body must be redacted: {}",
            row.last_error
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_403_waits_ten_minutes_before_the_next_round() {
        let dir = test_dir("enroll-403");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![
            Err(enroll_status(403, "origin_ip_mismatch")),
            Err(enroll_status(403, "origin_ip_mismatch")),
            Err(enroll_status(403, "origin_ip_mismatch")),
            Ok(enrollment()),
        ]);
        let mut state = AgentState::default();

        ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("the node keeps trying");
        let times = plane.calls_at();
        assert_eq!(times.len(), 4, "three quick retries, then a new round");
        assert!(
            times[2] - times[0] < Duration::from_secs(60),
            "the retries inside a round stay quick"
        );
        assert!(
            times[3] - times[2] >= Duration::from_secs(600),
            "a rejected origin cannot fix itself in seconds"
        );
        assert_eq!(health_row(&health, HealthKey::Enroll).total, 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(start_paused = true)]
    async fn a_404_waits_ten_minutes_before_the_next_round() {
        let dir = test_dir("enroll-404");
        let cfg = enroll_config(&dir);
        let store = StateStore::new(dir.join("state.json"));
        let health = Health::new();
        let plane = ScriptedEnroll::new(vec![
            Err(enroll_status(404, "unknown_token")),
            Err(enroll_status(404, "unknown_token")),
            Err(enroll_status(404, "unknown_token")),
            Ok(enrollment()),
        ]);
        let mut state = AgentState::default();

        ensure_identity(&cfg, &plane, &mut state, &store, None, &health)
            .await
            .expect("an old control plane does not stop the node");
        let times = plane.calls_at();
        assert_eq!(times.len(), 4);
        assert!(times[2] - times[0] < Duration::from_secs(60));
        assert!(
            times[3] - times[2] >= Duration::from_secs(600),
            "404 means the control plane does not know this enrollment token, not that it is slow"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unreadable_state_logging_is_visible_but_not_noisy() {
        let levels: Vec<_> = (1..=61).map(state_read_log).collect();
        assert_eq!(
            levels[0],
            StateReadLog::Error,
            "the first failure explains itself"
        );
        // 第 1 次 error，第 60 次 warn，其余静默：61 次里只有这两条。
        assert_eq!(levels[59], StateReadLog::Periodic);
        assert_eq!(levels[60], StateReadLog::Quiet);
        assert!(levels[1..59].iter().all(|l| *l == StateReadLog::Quiet));
        assert_eq!(
            levels
                .iter()
                .filter(|l| **l == StateReadLog::Periodic)
                .count(),
            1
        );
    }
    #[test]
    fn terminal_reason_keeps_the_control_plane_body() {
        let destroyed = ControlError::Status {
            status: 409,
            body: "destroyed".into(),
        };
        assert!(is_terminal_control_error(&destroyed));
        assert_eq!(terminal_reason(&destroyed), "HTTP 409: destroyed");

        let expired = ControlError::Status {
            status: 409,
            body: "expired".into(),
        };
        assert!(is_terminal_control_error(&expired));
        assert_eq!(terminal_reason(&expired), "HTTP 409: expired");

        let other = ControlError::Status {
            status: 410,
            body: "gone".into(),
        };
        assert!(!is_terminal_control_error(&other));
    }

    #[test]
    fn leaf_retry_keeps_serving_a_working_certificate() {
        let backoff = CERT_BOOTSTRAP_BACKOFF_START;
        assert_eq!(
            leaf_retry_decision(true, false, backoff),
            LeafRetry::KeepServing
        );
        assert_eq!(
            leaf_retry_decision(true, true, backoff),
            LeafRetry::KeepServing,
            "a permanent rejection must not stop a node that can still serve"
        );
    }

    #[test]
    fn leaf_retry_backs_off_then_caps_when_nothing_is_servable() {
        assert_eq!(
            leaf_retry_decision(false, false, CERT_BOOTSTRAP_BACKOFF_START),
            LeafRetry::Backoff(CERT_BOOTSTRAP_BACKOFF_START)
        );
        assert_eq!(
            leaf_retry_decision(false, false, Duration::from_secs(60 * 60)),
            LeafRetry::Backoff(CERT_BOOTSTRAP_BACKOFF_MAX),
            "the backoff never grows past the cap"
        );
        assert_eq!(
            leaf_retry_decision(false, true, CERT_BOOTSTRAP_BACKOFF_START),
            LeafRetry::LongSleep(CERT_RETRY_INTERVAL)
        );
    }

    #[test]
    fn a_failed_late_ip_issuance_retries_within_five_minutes() {
        let delay = ip_cert_retry_delay(false, true, false).expect("a retryable failure retries");
        // Too slow leaves the node unreachable for minutes; too fast spends the
        // control plane's 3-per-5-minute issuance budget on retries alone.
        assert!(
            delay <= Duration::from_secs(5 * 60),
            "the late-IP retry must be short, got {delay:?}"
        );
        assert!(
            delay >= Duration::from_secs(100),
            "the late-IP retry must leave room in the rate-limit window, got {delay:?}"
        );
    }

    #[test]
    fn a_settled_late_ip_issuance_stops_retrying() {
        assert_eq!(
            ip_cert_retry_delay(true, true, false),
            None,
            "a success stops the retry"
        );
        assert_eq!(
            ip_cert_retry_delay(false, true, true),
            None,
            "a permanent rejection stops the retry"
        );
        assert_eq!(
            ip_cert_retry_delay(false, false, false),
            None,
            "nothing was attempted"
        );
    }

    #[test]
    fn bootstrap_backoff_is_shorter_than_the_provisioning_timeout() {
        assert!(
            CERT_BOOTSTRAP_BACKOFF_MAX <= Duration::from_secs(5 * 60),
            "the sweep destroys the machine after 20 minutes; the backoff must not outlast it"
        );
        assert_eq!(
            CERT_RETRY_INTERVAL,
            Duration::from_secs(6 * 60 * 60),
            "the long sleep stays reserved for permanent errors"
        );
    }

    #[tokio::test]
    async fn the_readiness_file_is_cleared_then_written() {
        use crate::test_support::FakeHost;

        let host = FakeHost::new();
        let path = Path::new(READY_FILE);
        host.put_file(path, b"stale\n".to_vec());

        clear_ready(&host).await;
        assert!(host.file(path).is_none(), "a stale file must not survive");

        mark_ready(&host).await;
        assert_eq!(
            host.file(path).as_deref(),
            Some(b"ok\n".as_slice()),
            "cloud-init waits for exactly this file"
        );
    }

    fn test_desired() -> DesiredState {
        DesiredState {
            port: 30412,
            password: "secret-password".into(), // secret-scan:allow 测试夹具
            control_port: 32100,
            singbox: crate::control::SingBoxDesired {
                version: "1.14.4".into(),
                sha256: "abc".into(),
                url: "https://example.com/sing-box.tar.gz".into(),
            },
        }
    }

    /// Answers `desired_state` from a fixed script; every call consumes one
    /// outcome, so retry behaviour is observable.
    struct ScriptedControl {
        outcomes:
            Mutex<std::collections::VecDeque<std::result::Result<DesiredState, ControlError>>>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl ScriptedControl {
        fn new(outcomes: Vec<std::result::Result<DesiredState, ControlError>>) -> Self {
            Self {
                outcomes: Mutex::new(outcomes.into()),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[async_trait::async_trait]
    impl ControlApi for ScriptedControl {
        async fn report(
            &self,
            _body: &ReportRequest,
        ) -> std::result::Result<(), ControlError> {
            Ok(())
        }

        async fn desired_state(&self) -> std::result::Result<DesiredState, ControlError> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(ControlError::Transport("script exhausted".into())))
        }

        async fn traffic(
            &self,
            _seq: u64,
            _delta_bytes: u64,
        ) -> std::result::Result<crate::control::TrafficAck, ControlError> {
            Ok(crate::control::TrafficAck::default())
        }
    }

    fn desired_entry(health: &Health) -> crate::health::HealthEntry {
        health
            .entries()
            .into_iter()
            .find(|(key, _)| *key == HealthKey::Desired)
            .expect("desired is wired")
            .1
    }

    #[tokio::test]
    async fn fetch_desired_records_success_on_the_first_try() {
        let control = ScriptedControl::new(vec![Ok(test_desired())]);
        let health = Health::new();
        match fetch_desired_with_retries(&control, &health).await {
            DesiredFetch::Found(desired) => assert_eq!(desired, test_desired()),
            other => panic!("expected Found, got {other:?}"),
        }
        assert_eq!(control.calls(), 1);
        let entry = desired_entry(&health);
        assert_eq!(entry.count, 0);
        assert_eq!(entry.total, 0);
        assert!(entry.last_ok_at > 0);
    }

    #[tokio::test]
    async fn fetch_desired_records_a_failure_before_a_later_success() {
        let control = ScriptedControl::new(vec![
            Err(ControlError::Transport("connection refused".into())),
            Ok(test_desired()),
        ]);
        let health = Health::new();
        match fetch_desired_with_retries(&control, &health).await {
            DesiredFetch::Found(desired) => assert_eq!(desired, test_desired()),
            other => panic!("expected Found, got {other:?}"),
        }
        assert_eq!(control.calls(), 2, "one retry was needed");
        let entry = desired_entry(&health);
        // The success clears the consecutive count but not the history.
        assert_eq!(entry.count, 0);
        assert_eq!(entry.total, 1);
        assert!(entry.last_ok_at > 0);
        assert!(entry.last_error.is_empty(), "the success clears the message");
    }

    #[tokio::test]
    async fn fetch_desired_stops_on_a_409_and_records_it() {
        let control = ScriptedControl::new(vec![Err(ControlError::Status {
            status: 409,
            body: r#"{"reason":"destroyed"}"#.into(),
        })]);
        let health = Health::new();
        match fetch_desired_with_retries(&control, &health).await {
            DesiredFetch::Terminal(message) => assert!(message.contains("409"), "{message}"),
            other => panic!("expected Terminal, got {other:?}"),
        }
        assert_eq!(control.calls(), 1, "a 409 is not retried");
        let entry = desired_entry(&health);
        assert_eq!(entry.count, 1);
        assert!(entry.last_error.contains("409"));
        assert!(entry.last_ok_at == 0, "never succeeded this process");
    }

    #[tokio::test]
    async fn fetch_desired_gives_up_after_three_failures() {
        let control = ScriptedControl::new(vec![
            Err(ControlError::Transport("timeout".into())),
            Err(ControlError::Transport("timeout".into())),
            Err(ControlError::Transport("timeout".into())),
        ]);
        let health = Health::new();
        assert!(matches!(
            fetch_desired_with_retries(&control, &health).await,
            DesiredFetch::Unavailable
        ));
        assert_eq!(control.calls(), 3);
        let entry = desired_entry(&health);
        assert_eq!(entry.count, 3);
        assert_eq!(entry.total, 3);
        assert!(!entry.last_error.is_empty());
    }

    #[test]
    fn desired_origin_covers_every_fetch_outcome() {
        let found = DesiredFetch::Found(test_desired());
        let unavailable = DesiredFetch::Unavailable;
        let terminal = DesiredFetch::Terminal("HTTP 409".into());

        // A live fetch beats a persisted snapshot.
        assert_eq!(desired_origin(&found, false), DesiredOrigin::Live);
        assert_eq!(desired_origin(&found, true), DesiredOrigin::Live);
        // A failed fetch falls back to the snapshot when there is one.
        assert_eq!(desired_origin(&unavailable, true), DesiredOrigin::Snapshot);
        assert_eq!(desired_origin(&terminal, true), DesiredOrigin::Snapshot);
        // Nothing fetched and nothing persisted: the node has no desired state.
        assert_eq!(desired_origin(&unavailable, false), DesiredOrigin::None);
        assert_eq!(desired_origin(&terminal, false), DesiredOrigin::None);
    }

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A regular file where the state directory should be: every write fails
    /// with ENOTDIR. Deterministic even when the tests run as root, unlike a
    /// chmod-ed directory (root ignores permissions).
    fn unwritable_state(dir: &Path) -> StateStore {
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        StateStore::new(blocker.join("state.json"))
    }

    fn enrollment() -> Enrollment {
        Enrollment {
            server_id: "srv_1".into(),
            server_token: "agt_secret".into(),
            desired: DesiredState {
                port: 30412,
                password: "secret-password".into(), // secret-scan:allow 测试夹具
                control_port: 32100,
                singbox: crate::control::SingBoxDesired {
                    version: "1.14.4".into(),
                    sha256: "abc".into(),
                    url: "https://example.com/sb.tar.gz".into(),
                },
            },
            token_public_key: Some(r#"{"kty":"OKP","crv":"Ed25519","x":"abc"}"#.into()),
            ops_token_public_key: Some(r#"{"kty":"OKP","crv":"Ed25519","x":"def"}"#.into()),
            cert_pem: None,
            ca_pem: None,
        }
    }

    #[test]
    fn a_failed_fingerprint_save_does_not_abort_startup() {
        let dir = test_dir("fingerprint-save");
        let store = unwritable_state(&dir);
        let mut state = AgentState::default();
        remember_leaf_fingerprint(&mut state, &store, "ab12");
        assert_eq!(
            state.cert_fingerprint.as_deref(),
            Some("ab12"),
            "the run continues with the in-memory value"
        );
        assert!(
            !store.path().exists(),
            "the failed write left nothing behind"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failed_enrollment_save_still_yields_a_complete_identity() {
        let dir = test_dir("enroll-save");
        let store = unwritable_state(&dir);
        let mut state = AgentState::default();
        let enrollment = enrollment();
        assert!(
            !apply_enrollment(&mut state, &store, &enrollment),
            "the save did fail"
        );
        assert_eq!(state.server_id.as_deref(), Some("srv_1"));
        assert_eq!(state.server_token.as_deref(), Some("agt_secret"));
        assert_eq!(
            state.agent_ops_token_public_key.as_deref(),
            Some(r#"{"kty":"OKP","crv":"Ed25519","x":"def"}"#)
        );
        assert_eq!(
            state.last_desired.as_ref().map(|d| d.port),
            Some(30412),
            "the password-bearing desired state is in memory"
        );

        // Enrollment still produces the handle the caller runs with.
        let enrolled = finish_enrollment(enrollment);
        assert_eq!(enrolled.server_id, "srv_1");
        assert_eq!(enrolled.server_token, "agt_secret");
        assert!(enrolled.desired.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn health_row(health: &Health, key: HealthKey) -> crate::health::HealthEntry {
        health
            .entries()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, entry)| entry)
            .unwrap_or_else(|| panic!("{key:?} is a wired key"))
    }

    #[test]
    fn an_identity_write_failure_is_visible_without_touching_the_read_row() {
        let dir = test_dir("identity-write-fail");
        let health = Arc::new(Health::new());
        let store = unwritable_state(&dir).with_health(health.clone());
        let mut state = AgentState::default();
        let enrollment = enrollment();
        assert!(!apply_enrollment(&mut state, &store, &enrollment));

        let write = health_row(&health, HealthKey::IdentityWrite);
        assert_eq!(write.count, 1);
        assert_eq!(write.total, 1);
        assert!(write.last_error.contains("state.json"));
        let read = health_row(&health, HealthKey::IdentityRead);
        assert_eq!(read.count, 0, "a write failure is not a read failure");
        assert_eq!(read.total, 0);
        assert_eq!(read.last_ok_at, 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_corrupt_identity_file_is_recorded_as_a_recovered_read() {
        let dir = test_dir("identity-corrupt");
        let path = dir.join("state.json");
        std::fs::write(&path, b"{not json").unwrap();
        let store = StateStore::new(&path);
        let health = Health::new();

        let state = load_state_or_wait(
            &store,
            Duration::from_millis(10),
            Duration::from_secs(60),
            &health,
        )
        .await
        .expect("a corrupt file is still a successful read");
        assert_eq!(state, AgentState::default(), "a corrupt file starts over");

        let read = health_row(&health, HealthKey::IdentityRead);
        assert_eq!(read.total, 1, "the corruption is remembered");
        assert_eq!(read.count, 0, "and the read recovered in the same pass");
        assert!(read.last_failure_at > 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_healthy_identity_file_records_no_failure() {
        let dir = test_dir("identity-healthy");
        let path = dir.join("state.json");
        std::fs::write(&path, b"{}").unwrap();
        let store = StateStore::new(&path);
        let health = Health::new();

        let _ = load_state_or_wait(
            &store,
            Duration::from_millis(10),
            Duration::from_secs(60),
            &health,
        )
        .await;
        let read = health_row(&health, HealthKey::IdentityRead);
        assert_eq!(read.count, 0);
        assert_eq!(read.total, 0);
        assert!(read.last_ok_at > 0, "the successful read is stamped");
        std::fs::remove_dir_all(&dir).ok();
    }
}
