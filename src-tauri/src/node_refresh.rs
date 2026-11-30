//! 四类节点来源的统一刷新编排：托管 / 试用种子 / 公开免费 / 订阅。
//!
//! 手动「立即同步」（`node_refresh_all`）与后台定时循环共用 [`run_all`]：
//! 类间串行、类内独立，单类失败不影响其它类；订阅逐条刷新，失败互不影响。
//! 逐类进度通过 `node-refresh-progress` 事件上报，最终结果由命令返回。
//!
//! 设计与契约：`docs/design/node-refresh-unified.md`（commands.md §7.40、events.md §4.33）。
//! 全局间隔复用 `server_sync_interval_minutes`（0 = 只手动，四类一致）。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};

use crate::store::settings;
use crate::store::Store;

/// 每类启用开关；缺失或读库失败按启用处理，只有显式 "0" 是关。
pub const SERVERS_ENABLED_KEY: &str = "node_refresh_servers_enabled";
pub const SEED_ENABLED_KEY: &str = "node_refresh_seed_enabled";
pub const SUBSCRIPTIONS_ENABLED_KEY: &str = "node_refresh_subscriptions_enabled";
/// 托管类上次尝试时间（Unix 毫秒）与当时的登录代次：重启或换号后仍能判断到期。
pub const SERVERS_CHECKED_AT_KEY: &str = "node_refresh_servers_checked_at";
pub const SERVERS_EPOCH_KEY: &str = "node_refresh_servers_epoch";

/// 托管一轮的总时间预算：逐台取凭据是串行的，不能把后三类拖住。
const SERVERS_BUDGET: Duration = Duration::from_secs(60);

const PROGRESS_EVENT: &str = "node-refresh-progress";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Manual,
    Scheduled,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Scheduled => "scheduled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Servers,
    Seed,
    Community,
    Subscriptions,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Servers => "servers",
            Self::Seed => "seed",
            Self::Community => "community",
            Self::Subscriptions => "subscriptions",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassResult {
    /// updated / unchanged / offline / invalid / skipped / error
    pub state: &'static str,
    pub reason: Option<String>,
    pub node_count: i64,
    pub added: i64,
    pub removed: i64,
    /// 同类是否真的执行过（定时路径用来决定要不要写日志 / 发事件）。
    #[serde(skip)]
    pub participated: bool,
}

impl ClassResult {
    fn ran(state: &'static str) -> Self {
        Self {
            state,
            reason: None,
            node_count: 0,
            added: 0,
            removed: 0,
            participated: true,
        }
    }

    fn skipped(reason: &str) -> Self {
        Self {
            state: "skipped",
            reason: Some(reason.to_string()),
            node_count: 0,
            added: 0,
            removed: 0,
            participated: false,
        }
    }

    fn offline(reason: &str) -> Self {
        let mut class = Self::ran("offline");
        class.reason = Some(reason.to_string());
        class
    }

    fn invalid(reason: &str) -> Self {
        let mut class = Self::ran("invalid");
        class.reason = Some(reason.to_string());
        class
    }

    fn error(reason: &str) -> Self {
        let mut class = Self::ran("error");
        class.reason = Some(reason.to_string());
        class
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ServersResult {
    #[serde(flatten)]
    pub class: ClassResult,
    /// 与 `my_server_sync` 同形；skipped / offline 时为 null。
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionResult {
    #[serde(flatten)]
    pub class: ClassResult,
    pub subscription_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionsResult {
    #[serde(flatten)]
    pub class: ClassResult,
    pub items: Vec<SubscriptionResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub run_id: String,
    pub trigger: &'static str,
    pub started_at: String,
    pub finished_at: String,
    pub servers: ServersResult,
    pub seed: ClassResult,
    pub community: ClassResult,
    pub subscriptions: SubscriptionsResult,
}

impl Report {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Clone, Copy)]
struct Settings {
    minutes: u16,
    servers: bool,
    seed: bool,
    subscriptions: bool,
    servers_checked_at: i64,
    servers_epoch: u64,
}

/// 先读间隔（它自己取一次连接），再取一次连接读其余键：同一线程不能嵌套拿同一把锁。
fn read_settings(store: &Store) -> Settings {
    let minutes = crate::agent::commands::sync_interval_minutes(store);
    let (servers, seed, subscriptions, servers_checked_at, servers_epoch) = {
        let conn = store.conn();
        (
            enabled(&conn, SERVERS_ENABLED_KEY),
            enabled(&conn, SEED_ENABLED_KEY),
            enabled(&conn, SUBSCRIPTIONS_ENABLED_KEY),
            settings::get(&conn, SERVERS_CHECKED_AT_KEY)
                .ok()
                .flatten()
                .and_then(|value| value.trim().parse::<i64>().ok())
                .unwrap_or(0),
            settings::get(&conn, SERVERS_EPOCH_KEY)
                .ok()
                .flatten()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(0),
        )
    };
    Settings {
        minutes,
        servers,
        seed,
        subscriptions,
        servers_checked_at,
        servers_epoch,
    }
}

/// 三个类开关（公共免费只认同意状态，不在这里）。
pub(crate) fn switches(store: &Store) -> (bool, bool, bool) {
    let conn = store.conn();
    (
        enabled(&conn, SERVERS_ENABLED_KEY),
        enabled(&conn, SEED_ENABLED_KEY),
        enabled(&conn, SUBSCRIPTIONS_ENABLED_KEY),
    )
}

/// 写一个类开关；取值只写 "1" / "0"。
pub(crate) fn set_switch(store: &Store, key: &str, on: bool) -> crate::store::StoreResult<()> {
    let conn = store.conn();
    settings::set(&conn, key, if on { "1" } else { "0" })
}

/// 托管类上次尝试时间（Unix 毫秒）；从未尝试 = None。
pub(crate) fn servers_checked_at(store: &Store) -> Option<i64> {
    let conn = store.conn();
    settings::get(&conn, SERVERS_CHECKED_AT_KEY)
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|millis| *millis > 0)
}

fn enabled(conn: &Connection, key: &str) -> bool {
    match settings::get(conn, key) {
        Ok(Some(value)) => value.trim() != "0",
        Ok(None) => true,
        Err(error) => {
            log::warn!("读取刷新开关失败，按启用处理 key={key}：{error}");
            true
        }
    }
}

/// 运行级互斥：同一时刻只允许一轮（手动或定时）。撞上时手动立即返回四类 skipped，
/// 并带上正在跑的 run_id（`CURRENT_RUN`），界面能对上进度事件。
static RUN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static CURRENT_RUN: OnceLock<Mutex<Option<String>>> = OnceLock::new();

struct RunGuard;

impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Some(current) = CURRENT_RUN.get() {
            let mut guard = current.lock().unwrap_or_else(|error| error.into_inner());
            *guard = None;
        }
        RUN_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

fn set_current_run(run_id: &str) {
    let current = CURRENT_RUN.get_or_init(|| Mutex::new(None));
    let mut guard = current.lock().unwrap_or_else(|error| error.into_inner());
    *guard = Some(run_id.to_string());
}

fn current_run_id() -> Option<String> {
    let current = CURRENT_RUN.get()?;
    let guard = current.lock().unwrap_or_else(|error| error.into_inner());
    guard.clone()
}

static LAST_ATTEMPT: OnceLock<Mutex<HashMap<&'static str, Instant>>> = OnceLock::new();

/// 成功才推进的持久时间戳（种子缓存、公开节点缓存）不足以挡住失败后的每分钟重试，
/// 用进程内「上次尝试」补齐；重启后最多多试一次。
fn attempt_due(source: Source, minutes: u16) -> bool {
    if minutes == 0 {
        return false;
    }
    let map = LAST_ATTEMPT.get_or_init(|| Mutex::new(HashMap::new()));
    let guard = map.lock().unwrap_or_else(|error| error.into_inner());
    guard
        .get(source.as_str())
        .map(|at| at.elapsed() >= Duration::from_secs(u64::from(minutes) * 60))
        .unwrap_or(true)
}

fn mark_attempt(source: Source) {
    let map = LAST_ATTEMPT.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|error| error.into_inner());
    guard.insert(source.as_str(), Instant::now());
}

static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_run_id() -> String {
    let seed = (crate::store::now_ms() as u64).rotate_left(17)
        ^ RUN_SEQ.fetch_add(1, Ordering::Relaxed)
        ^ u64::from(std::process::id());
    format!("nrf_{seed:016x}")
}

fn iso_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn progress_payload(
    run_id: &str,
    trigger: Trigger,
    source: Source,
    phase: &'static str,
    class: Option<&ClassResult>,
) -> Value {
    let (state, reason, node_count, added, removed) = match class {
        Some(class) => (
            json!(class.state),
            json!(class.reason),
            json!(class.node_count),
            json!(class.added),
            json!(class.removed),
        ),
        None => (Value::Null, Value::Null, json!(0), json!(0), json!(0)),
    };
    json!({
        "contract_version": crate::runtime::EVENT_CONTRACT_VERSION,
        "run_id": run_id,
        "trigger": trigger.as_str(),
        "source": source.as_str(),
        "phase": phase,
        "state": state,
        "reason": reason,
        "node_count": node_count,
        "added": added,
        "removed": removed,
        "emitted_at": chrono::Utc::now()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    })
}

fn emit_progress(
    run_id: &str,
    trigger: Trigger,
    source: Source,
    phase: &'static str,
    class: Option<&ClassResult>,
) {
    crate::agent::app_handle::emit(
        PROGRESS_EVENT,
        progress_payload(run_id, trigger, source, phase, class),
    );
}

/// 托管类的 `finished` 额外带逐台变化与失败（`data` 为 `ServerSyncData`）。
fn emit_servers_finished(
    run_id: &str,
    trigger: Trigger,
    class: &ClassResult,
    data: Option<&Value>,
) {
    let mut payload = progress_payload(run_id, trigger, Source::Servers, "finished", Some(class));
    payload["changed"] = data
        .and_then(|data| data.get("changed"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    payload["failed"] = data
        .and_then(|data| data.get("failed"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    crate::agent::app_handle::emit(PROGRESS_EVENT, payload);
}

/// 统一入口：按 托管 → 种子 → 公开免费 → 订阅 的顺序逐类执行。
///
/// `running` 只给种子用：已连接时只标记「有新版本」，不碰在线连接。
/// 定时路径的 0 档完全不跑；手动路径不受 0 档影响（各类强制检查）。
pub async fn run_all(store: &Store, trigger: Trigger, running: bool) -> Report {
    let started = Instant::now();
    let started_at = iso_now();

    // 撞上一轮正在跑的运行：手动立即返回四类 skipped，并带上正在跑的 run_id；
    // 定时这轮静默放弃（返回的报告没人看）。
    if RUN_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        let run_id = current_run_id().unwrap_or_else(next_run_id);
        if trigger == Trigger::Scheduled {
            log::debug!("节点刷新本轮跳过：reason=in_flight run_id={run_id}");
        }
        return in_flight_report(run_id, trigger, started_at);
    }
    let run_id = next_run_id();
    set_current_run(&run_id);
    let _guard = RunGuard;

    let settings = read_settings(store);
    let now = crate::store::now_ms();
    // 定时轮每分钟醒一次：没有到期的类就不刷 info，避免一条/分钟。
    if trigger == Trigger::Manual || any_class_due(store, &settings, now) {
        log::info!("节点刷新开始 run_id={run_id} trigger={}", trigger.as_str());
    } else {
        log::debug!(
            "节点刷新开始 run_id={run_id} trigger={} reason=not_due",
            trigger.as_str()
        );
    }
    let mut report = Report {
        run_id,
        trigger: trigger.as_str(),
        started_at,
        finished_at: String::new(),
        servers: ServersResult {
            class: ClassResult::skipped("in_flight"),
            data: None,
        },
        seed: ClassResult::skipped("in_flight"),
        community: ClassResult::skipped("in_flight"),
        subscriptions: SubscriptionsResult {
            class: ClassResult::skipped("in_flight"),
            items: Vec::new(),
        },
    };

    // 0 档：定时完全不自动跑；手动照常。
    if trigger == Trigger::Scheduled && settings.minutes == 0 {
        log::debug!(
            "节点刷新本轮跳过：reason=interval_zero run_id={}",
            report.run_id
        );
        report.finished_at = iso_now();
        return report;
    }

    let run_id = report.run_id.clone();
    report.servers = servers_class(store, trigger, &settings, now, &run_id).await;
    report.seed = seed_class(store, trigger, &settings, now, running, &run_id).await;
    report.community = community_class(store, trigger, &settings, now, &run_id).await;
    report.subscriptions = subscriptions_class(store, trigger, &settings, now, &run_id).await;
    report.finished_at = iso_now();

    log_classes(trigger, &report, started.elapsed().as_millis());
    report
}

fn in_flight_report(run_id: String, trigger: Trigger, at: String) -> Report {    Report {
        run_id,
        trigger: trigger.as_str(),
        started_at: at.clone(),
        finished_at: at,
        servers: ServersResult {
            class: ClassResult::skipped("in_flight"),
            data: None,
        },
        seed: ClassResult::skipped("in_flight"),
        community: ClassResult::skipped("in_flight"),
        subscriptions: SubscriptionsResult {
            class: ClassResult::skipped("in_flight"),
            items: Vec::new(),
        },
    }
}

/// 定时轮本轮是否至少有一类到期（只用于决定开始日志的级别）。
fn any_class_due(store: &Store, settings: &Settings, now: i64) -> bool {
    if settings.minutes == 0 {
        return false;
    }
    let logged_in = crate::control_plane::auth::account_state().logged_in;
    let servers = settings.servers
        && logged_in
        && (settings.servers_epoch != crate::control_plane::auth::session_epoch()
            || crate::subscriptions::is_due(settings.servers_checked_at, now, settings.minutes))
        && attempt_due(Source::Servers, settings.minutes);
    let seed = settings.seed
        && !seed_trial_expired(store)
        && crate::subscriptions::is_due(seed_checked_at(store), now, settings.minutes)
        && attempt_due(Source::Seed, settings.minutes);
    let consented = {
        let conn = store.conn();
        crate::community_nodes::consent(&conn)
    };
    let community = consented
        && crate::subscriptions::is_due(community_checked_at(store), now, settings.minutes)
        && attempt_due(Source::Community, settings.minutes);
    let subscriptions = settings.subscriptions
        && !crate::subscriptions::due_subscription_ids(store, now, settings.minutes).is_empty();
    servers || seed || community || subscriptions
}

/// §3.4：每类一行，字段固定；定时路径只记录真正参与的类，避免每分钟噪声。
fn log_classes(trigger: Trigger, report: &Report, duration_ms: u128) {
    let classes: [(&str, &ClassResult); 4] = [
        (Source::Servers.as_str(), &report.servers.class),
        (Source::Seed.as_str(), &report.seed),
        (Source::Community.as_str(), &report.community),
        (Source::Subscriptions.as_str(), &report.subscriptions.class),
    ];
    let mut any = false;
    for (source, class) in classes {
        if !class.participated && trigger == Trigger::Scheduled {
            continue;
        }
        any = true;
        let line = format!(
            "节点刷新类 run_id={} trigger={} source={source} state={} reason={} node_count={} added={} removed={}",
            report.run_id,
            trigger.as_str(),
            class.state,
            class.reason.as_deref().unwrap_or("-"),
            class.node_count,
            class.added,
            class.removed
        );
        match class.state {
            "updated" => log::info!("{line}"),
            "unchanged" => log::debug!("{line}"),
            "skipped" if trigger == Trigger::Manual => log::info!("{line}"),
            "skipped" => log::debug!("{line}"),
            _ => log::warn!("{line}"),
        }
    }
    // 订阅逐条日志：只带 id 与状态，不带名称 / URL。
    for item in &report.subscriptions.items {
        let line = format!(
            "节点刷新订阅 run_id={} trigger={} subscription_id={} state={} reason={} added={} removed={}",
            report.run_id,
            trigger.as_str(),
            item.subscription_id,
            item.class.state,
            item.class.reason.as_deref().unwrap_or("-"),
            item.class.added,
            item.class.removed
        );
        match item.class.state {
            "updated" => log::info!("{line}"),
            "unchanged" => log::debug!("{line}"),
            "skipped" if trigger == Trigger::Manual => log::info!("{line}"),
            "skipped" => log::debug!("{line}"),
            _ => log::warn!("{line}"),
        }
    }
    if any {
        log::info!(
            "节点刷新结束 run_id={} trigger={} duration_ms={duration_ms} servers={} seed={} community={} subscriptions={}",
            report.run_id,
            trigger.as_str(),
            report.servers.class.state,
            report.seed.state,
            report.community.state,
            report.subscriptions.class.state
        );
    }
}

async fn servers_class(
    store: &Store,
    trigger: Trigger,
    settings: &Settings,
    now: i64,
    run_id: &str,
) -> ServersResult {
    let source = Source::Servers;
    let placeholder = ServersResult {
        class: ClassResult::skipped("disabled"),
        data: None,
    };
    if !settings.servers {
        return if trigger == Trigger::Manual {
            skipped_servers(store, trigger, run_id, "disabled")
        } else {
            placeholder
        };
    }
    // 未登录不发：控制面没有账号可同步，且 `ensure_access` 会顺手注册匿名设备。
    if !crate::control_plane::auth::account_state().logged_in {
        log::debug!("托管同步跳过：reason=signed_out");
        return if trigger == Trigger::Manual {
            skipped_servers(store, trigger, run_id, "signed_out")
        } else {
            placeholder
        };
    }
    // 到期 = 登录代次变了（登出/换号）或超过间隔；两者都不满足就跳过。
    let epoch_changed = settings.servers_epoch != crate::control_plane::auth::session_epoch();
    let due = epoch_changed
        || crate::subscriptions::is_due(settings.servers_checked_at, now, settings.minutes);
    if trigger == Trigger::Scheduled && (!due || !attempt_due(source, settings.minutes)) {
        return placeholder;
    }

    mark_attempt(source);
    emit_progress(run_id, trigger, source, "started", None);
    log::info!("托管同步开始 run_id={run_id} trigger={}", trigger.as_str());
    let captured_epoch = crate::control_plane::auth::session_epoch();
    let before = owned_node_ids(store);
    // 逐台取凭据是串行的：给整轮一个时间预算，超时就按失败收尾，别拖住后三类。
    // 事件先由调用方压住，代次校验通过后再补发（`sync_all_deferred_events`）。
    let outcome = match tokio::time::timeout(
        SERVERS_BUDGET,
        crate::control_plane::servers::sync_all_deferred_events(),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => {
            log::warn!(
                "托管同步超时 run_id={run_id} budget_ms={}",
                SERVERS_BUDGET.as_millis()
            );
            Err(crate::control_plane::error::CpError::network(true))
        }
    };
    let after = owned_node_ids(store);

    // 同步期间登出或换号：结果不属于当前账号，直接丢弃（不记时间戳、不发变化事件、
    // 不把服务器列表交给界面）。仍在登录但代次变了记 `account_changed`。
    if let Some(reason) = commit_servers_result_if_current(store, captured_epoch, &outcome) {
        log::debug!("托管同步结果丢弃：reason={reason} run_id={run_id}");
        let class = ClassResult::skipped(reason);
        emit_servers_finished(run_id, trigger, &class, None);
        return ServersResult { class, data: None };
    }

    let before_ids: HashSet<&String> = before.iter().collect();
    let after_ids: HashSet<&String> = after.iter().collect();
    let added = after_ids.difference(&before_ids).count() as i64;
    let removed = before_ids.difference(&after_ids).count() as i64;

    let (mut class, data) = match outcome {
        Ok(data) => {
            let (state, reason) = if !data.changed.is_empty() {
                ("updated", None)
            } else if data.failed.is_empty() {
                ("unchanged", None)
            } else {
                ("error", data.failed.first().map(|failure| failure.code.clone()))
            };
            let mut class = ClassResult::ran(state);
            class.reason = reason;
            (class, serde_json::to_value(&data).ok())
        }
        Err(error) if error.code == "BUSY" => (ClassResult::skipped("in_flight"), None),
        Err(error) => {
            // 契约要的是 `CpError` 的稳定细分码（provider_unavailable / timeout …），
            // 不是分类名，也不是大写 code。
            let reason = error.reason().unwrap_or("internal").to_string();
            log::warn!("托管同步失败：code={} reason={reason}", error.code);
            let class = if matches!(error.code.as_str(), "TIMEOUT" | "UPSTREAM_ERROR") {
                ClassResult::offline(&reason)
            } else {
                ClassResult::error(&reason)
            };
            (class, None)
        }
    };
    class.node_count = after.len() as i64;
    class.added = added;
    class.removed = removed;
    emit_servers_change_event(store, data.as_ref());
    let changed_count = data
        .as_ref()
        .and_then(|data| data.get("changed"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let failed_count = data
        .as_ref()
        .and_then(|data| data.get("failed"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    log::info!(
        "托管同步结果 run_id={run_id} trigger={} state={} servers={} changed={changed_count} failed={failed_count}",
        trigger.as_str(),
        class.state,
        class.node_count
    );
    emit_servers_finished(run_id, trigger, &class, data.as_ref());
    ServersResult { class, data }
}

/// 代次校验通过才把「这次尝试」落到时间戳与代次上；返回 `None` 表示采纳，
/// `Some(reason)` 表示结果已丢弃（`signed_out` 或 `account_changed`）。
///
/// 时间戳写的是**捕获时的代次**，不是当前代次：迟到的结果不能给新账号续期。
/// 注意 `sync_all` 内部的镜像/凭据写入无法事后回滚；本次只保证不推进时间戳、
/// 不发变化事件、不把 data 交给界面，镜像写入的干净拆分留待后续。
fn commit_servers_result_if_current(
    store: &Store,
    captured_epoch: u64,
    outcome: &Result<crate::control_plane::servers::ServerSyncData, crate::control_plane::error::CpError>,
) -> Option<&'static str> {
    let logged_in = crate::control_plane::auth::account_state().logged_in;
    if let Some(reason) = servers_skip_reason(
        captured_epoch,
        logged_in,
        crate::control_plane::auth::session_epoch(),
    ) {
        return Some(reason);
    }
    // 撞上另一条同步（BUSY）不算一次尝试，否则会把定时往后再推一个间隔。
    if matches!(outcome, Err(error) if error.code == "BUSY") {
        return None;
    }
    record_servers_attempt(store, captured_epoch);
    None
}

/// 结果是否还属于发起它的那个账号；返回跳过原因（`signed_out` / `account_changed`），
/// `None` 表示采纳。
fn servers_skip_reason(
    captured_epoch: u64,
    logged_in: bool,
    current_epoch: u64,
) -> Option<&'static str> {
    if !logged_in {
        return Some("signed_out");
    }
    if current_epoch != captured_epoch {
        return Some("account_changed");
    }
    None
}

/// 代次校验通过后才补发 `node-list-changed`（与 `sync_all` 的 HostSyncEvents 同形）。
fn emit_servers_change_event(store: &Store, data: Option<&Value>) {
    let ids: Vec<String> = data
        .and_then(|data| data.get("changed"))
        .and_then(Value::as_array)
        .map(|changed| {
            changed
                .iter()
                .filter_map(|item| item.get("node_id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !ids.is_empty() {
        crate::seed::emit_node_list_changed(store, "node_synced", None, &ids);
    }
}

fn skipped_servers(store: &Store, trigger: Trigger, run_id: &str, reason: &str) -> ServersResult {
    let mut class = ClassResult::skipped(reason);
    class.node_count = owned_node_ids(store).len() as i64;
    if trigger == Trigger::Manual {
        emit_servers_finished(run_id, trigger, &class, None);
    }
    ServersResult { class, data: None }
}

fn owned_node_ids(store: &Store) -> Vec<String> {
    let conn = store.conn();
    crate::store::configs::list_nodes_by_source(&conn, crate::store::configs::SOURCE_OWNED)
        .map(|nodes| nodes.into_iter().map(|node| node.id).collect())
        .unwrap_or_default()
}

fn record_servers_attempt(store: &Store, epoch: u64) {
    let conn = store.conn();
    if let Err(error) = settings::set(&conn, SERVERS_CHECKED_AT_KEY, &crate::store::now_ms().to_string())
    {
        log::warn!("记录托管同步时间失败：{error}");
    }
    if let Err(error) = settings::set(&conn, SERVERS_EPOCH_KEY, &epoch.to_string()) {
        log::warn!("记录托管同步代次失败：{error}");
    }
}

async fn seed_class(
    store: &Store,
    trigger: Trigger,
    settings: &Settings,
    now: i64,
    running: bool,
    run_id: &str,
) -> ClassResult {
    let source = Source::Seed;
    if !settings.seed {
        return if trigger == Trigger::Manual {
            skipped_class(
                trigger,
                run_id,
                source,
                "disabled",
                seed_node_count(store),
            )
        } else {
            ClassResult::skipped("disabled")
        };
    }
    // 定时轮：试用已结束就不跑、也不发事件（手动轮仍跑一次并回报 trial_expired）。
    if trigger == Trigger::Scheduled && seed_trial_expired(store) {
        return ClassResult::skipped("trial_expired");
    }
    if trigger == Trigger::Scheduled
        && (!crate::subscriptions::is_due(seed_checked_at(store), now, settings.minutes)
            || !attempt_due(source, settings.minutes))
    {
        return ClassResult::skipped("disabled");
    }

    emit_progress(run_id, trigger, source, "started", None);
    let outcome = match trigger {
        // 手动与 `default_profile_refresh` 一样强制检查一次；聚合层撞锁回 Busy 不排队。
        Trigger::Manual => crate::seed::refresh_try(store, running, true).await,
        Trigger::Scheduled => {
            let cadence = Duration::from_secs(u64::from(settings.minutes.max(1)) * 60);
            crate::seed::refresh_with_interval(store, running, false, cadence).await
        }
    };
    // 撞上另一条刷新（Busy）不算一次尝试，否则失败/撞车后要白等一个间隔。
    if !matches!(outcome, crate::seed::RefreshOutcome::Busy) {
        mark_attempt(source);
    }
    let class = match outcome {
        crate::seed::RefreshOutcome::Updated {
            node_count,
            added,
            removed,
            ..
        } => {
            let mut class = ClassResult::ran("updated");
            class.node_count = node_count;
            class.added = added.unwrap_or(0);
            class.removed = removed.unwrap_or(0);
            class
        }
        crate::seed::RefreshOutcome::Unchanged { node_count } => {
            let mut class = ClassResult::ran("unchanged");
            class.node_count = node_count;
            class
        }
        crate::seed::RefreshOutcome::Offline { error, reason, .. } => {
            log::warn!(
                "默认节点刷新失败：reason={} error={}",
                reason.as_str(),
                crate::logging::truncate_for_log(&error)
            );
            match reason {
                crate::seed::OfflineReason::Offline => ClassResult::offline(reason.as_str()),
                crate::seed::OfflineReason::InvalidContent => ClassResult::invalid(reason.as_str()),
                // 内容没问题、本地没写下去：不是「无法解析」。
                crate::seed::OfflineReason::LocalWrite => ClassResult::error(reason.as_str()),
            }
        }
        crate::seed::RefreshOutcome::Busy => ClassResult::skipped("in_flight"),
        crate::seed::RefreshOutcome::TrialExpired => {
            let mut class = ClassResult::skipped("trial_expired");
            class.node_count = seed_node_count(store);
            class
        }
    };
    // 手动路径与 `default_profile_refresh` 一致：刷新成功后再把种子节点并入全局配置；
    // 并入时发现试用到期，原样按「试用已结束」上报，不退化成成功。
    let mut class = class;
    if trigger == Trigger::Manual
        && matches!(class.state, "updated" | "unchanged")
        && crate::seed::merge_after_refresh(store).is_err()
    {
        class = ClassResult::skipped("trial_expired");
        class.node_count = seed_node_count(store);
    }
    emit_progress(run_id, trigger, source, "finished", Some(&class));
    class
}

async fn community_class(
    store: &Store,
    trigger: Trigger,
    settings: &Settings,
    now: i64,
    run_id: &str,
) -> ClassResult {
    let source = Source::Community;
    // 公开免费节点的开关就是用户同意（§7.38），不额外加键。
    let consented = {
        let conn = store.conn();
        crate::community_nodes::consent(&conn)
    };
    if !consented {
        return if trigger == Trigger::Manual {
            skipped_class(
                trigger,
                run_id,
                source,
                "not_consented",
                community_node_count(store),
            )
        } else {
            ClassResult::skipped("not_consented")
        };
    }
    if trigger == Trigger::Scheduled
        && (!crate::subscriptions::is_due(community_checked_at(store), now, settings.minutes)
            || !attempt_due(source, settings.minutes))
    {
        return ClassResult::skipped("disabled");
    }

    emit_progress(run_id, trigger, source, "started", None);
    // 聚合层撞锁回 Busy、不排队；单类命令走排队的 community_nodes::refresh。
    let outcome = crate::community_nodes::refresh_try(store).await;
    if !matches!(outcome, crate::community_nodes::Outcome::Busy) {
        mark_attempt(source);
    }
    let class = match outcome {
        crate::community_nodes::Outcome::Updated {
            node_count,
            added,
            removed,
            ..
        } => {
            let mut class = ClassResult::ran("updated");
            class.node_count = node_count;
            class.added = added;
            class.removed = removed;
            class
        }
        crate::community_nodes::Outcome::Unchanged { node_count } => {
            let mut class = ClassResult::ran("unchanged");
            class.node_count = node_count;
            class
        }
        crate::community_nodes::Outcome::Offline {
            cached,
            error,
            reason,
        } => {
            log::warn!(
                "公开节点刷新失败（cached={cached}）：reason={} error={}",
                reason.as_str(),
                crate::logging::truncate_for_log(&error)
            );
            match reason {
                crate::seed::OfflineReason::Offline => ClassResult::offline(reason.as_str()),
                crate::seed::OfflineReason::InvalidContent => ClassResult::invalid(reason.as_str()),
                // 内容没问题、本地没写下去：不是「无法解析」。
                crate::seed::OfflineReason::LocalWrite => ClassResult::error(reason.as_str()),
            }
        }
        crate::community_nodes::Outcome::Busy => ClassResult::skipped("in_flight"),
        crate::community_nodes::Outcome::NotConsented => {
            let mut class = ClassResult::skipped("not_consented");
            class.node_count = community_node_count(store);
            class
        }
    };
    emit_progress(run_id, trigger, source, "finished", Some(&class));
    class
}

async fn subscriptions_class(
    store: &Store,
    trigger: Trigger,
    settings: &Settings,
    now: i64,
    run_id: &str,
) -> SubscriptionsResult {
    let source = Source::Subscriptions;
    if !settings.subscriptions {
        let class = if trigger == Trigger::Manual {
            skipped_class(
                trigger,
                run_id,
                source,
                "disabled",
                subscription_distinct_node_count(store),
            )
        } else {
            ClassResult::skipped("disabled")
        };
        return SubscriptionsResult {
            class,
            items: Vec::new(),
        };
    }

    // 手动：列表里的每条都出现（停用的记 skipped/disabled）；定时：只跑到期且启用的。
    let manual_rows = if trigger == Trigger::Manual {
        let conn = store.conn();
        crate::store::subscriptions::list(&conn).unwrap_or_default()
    } else {
        Vec::new()
    };
    let scheduled_ids = if trigger == Trigger::Scheduled {
        crate::subscriptions::due_subscription_ids(store, now, settings.minutes)
    } else {
        Vec::new()
    };
    let enabled_ids: Vec<String> = manual_rows
        .iter()
        .filter(|sub| sub.enabled)
        .map(|sub| sub.id.clone())
        .collect();

    // 手动：一条启用的订阅都没有 → skipped / no_subscriptions（items 为空）。
    if trigger == Trigger::Manual && enabled_ids.is_empty() {
        let class = skipped_class(
            trigger,
            run_id,
            source,
            "no_subscriptions",
            subscription_distinct_node_count(store),
        );
        return SubscriptionsResult {
            class,
            items: Vec::new(),
        };
    }
    if trigger == Trigger::Scheduled && scheduled_ids.is_empty() {
        return SubscriptionsResult {
            class: ClassResult::skipped("disabled"),
            items: Vec::new(),
        };
    }

    mark_attempt(source);
    emit_progress(run_id, trigger, source, "started", None);
    let mut items: Vec<SubscriptionResult> = Vec::new();

    if trigger == Trigger::Manual {
        for sub in manual_rows.iter().filter(|sub| !sub.enabled) {
            let mut class = ClassResult::skipped("disabled");
            class.node_count = subscription_node_count(store, &sub.id);
            items.push(SubscriptionResult {
                class,
                subscription_id: sub.id.clone(),
            });
        }
        let results = futures::future::join_all(enabled_ids.iter().map(|id| async move {
            (id.clone(), Some(crate::subscriptions::refresh(store, id).await))
        }))
        .await;
        for (id, result) in results {
            items.push(subscription_item(store, id, result));
        }
    } else {
        // 起跑前复查一次：列出到期与开跑之间可能刚被停用；读库失败不是「停用」，单独 warn。
        let results = futures::future::join_all(scheduled_ids.iter().map(|id| async move {
            match crate::subscriptions::is_enabled(store, id) {
                Ok(true) => (id.clone(), Some(crate::subscriptions::refresh_scheduled(store, id).await)),
                Ok(false) => {
                    log::debug!("订阅定时刷新跳过：id={id} reason=disabled");
                    (id.clone(), None)
                }
                Err(error) => {
                    log::warn!(
                        "订阅定时刷新跳过：id={id} reason=read_failed code={}",
                        error.code
                    );
                    (id.clone(), None)
                }
            }
        }))
        .await;
        for (id, result) in results {
            items.push(subscription_item(store, id, result));
        }
    }

    let class = aggregate_subscriptions(store, &items);
    emit_progress(run_id, trigger, source, "finished", Some(&class));
    SubscriptionsResult { class, items }
}

fn subscription_item(
    store: &Store,
    id: String,
    result: Option<Result<Value, crate::subscriptions::SubError>>,
) -> SubscriptionResult {
    let (mut class, added, removed) = match result {
        // 起跑前复查发现已停用 / 读库失败：本条约等于没跑。
        None => (ClassResult::skipped("disabled"), 0, 0),
        Some(Ok(value)) => {
            let state = match value["state"].as_str() {
                Some("updated") => "updated",
                Some("unchanged") => "unchanged",
                Some("offline") => "offline",
                Some("invalid") => "invalid",
                _ => "error",
            };
            let mut class = ClassResult::ran(state);
            class.reason = value["reason"].as_str().map(str::to_string);
            (
                class,
                value["added"].as_i64().unwrap_or(0),
                value["removed"].as_i64().unwrap_or(0),
            )
        }
        Some(Err(error)) => {
            let in_flight =
                error.details.get("reason").and_then(Value::as_str) == Some("refresh_in_progress");
            if in_flight {
                (ClassResult::skipped("in_flight"), 0, 0)
            } else {
                // 契约要 `details.reason`（provider_unavailable / timeout …），没有再回退 code。
                let reason = error
                    .details
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or(error.code);
                log::warn!("订阅刷新失败：id={id} code={} reason={reason}", error.code);
                (ClassResult::error(reason), 0, 0)
            }
        }
    };
    class.added = added;
    class.removed = removed;
    class.node_count = subscription_node_count(store, &id);
    SubscriptionResult {
        class,
        subscription_id: id,
    }
}

fn subscription_node_count(store: &Store, id: &str) -> i64 {
    let conn = store.conn();
    crate::store::subscriptions::node_count(&conn, id).unwrap_or(0)
}

/// §4.4 的类级聚合优先级：updated 优先，其次 error → offline → invalid → unchanged，
/// 全为 skipped 时取第一条 reason。
fn aggregate_subscriptions(store: &Store, items: &[SubscriptionResult]) -> ClassResult {
    let any = |target: &str| items.iter().any(|item| item.class.state == target);
    let state = if any("updated") {
        "updated"
    } else if any("error") {
        "error"
    } else if any("offline") {
        "offline"
    } else if any("invalid") {
        "invalid"
    } else if any("unchanged") {
        "unchanged"
    } else if any("skipped") {
        "skipped"
    } else {
        "unchanged"
    };
    // reason 必须来自决定 state 的那一条，否则会出现 state=error 配 reason="disabled"。
    let reason = if matches!(state, "updated" | "unchanged") {
        None
    } else {
        items
            .iter()
            .find(|item| item.class.state == state)
            .and_then(|item| item.class.reason.clone())
    };
    let mut class = ClassResult::ran(state);
    class.reason = reason;
    class.node_count = subscription_distinct_node_count(store);
    class.added = items.iter().map(|item| item.class.added).sum();
    class.removed = items.iter().map(|item| item.class.removed).sum();
    class
}

fn subscription_distinct_node_count(store: &Store) -> i64 {
    let conn = store.conn();
    crate::store::subscriptions::distinct_node_count(&conn).unwrap_or(0)
}

fn skipped_class(
    trigger: Trigger,
    run_id: &str,
    source: Source,
    reason: &str,
    node_count: i64,
) -> ClassResult {
    let mut class = ClassResult::skipped(reason);
    class.node_count = node_count;
    if trigger == Trigger::Manual {
        emit_progress(run_id, trigger, source, "finished", Some(&class));
    }
    class
}

fn seed_node_count(store: &Store) -> i64 {
    let conn = store.conn();
    crate::store::seed_cache::load(&conn)
        .ok()
        .flatten()
        .map(|row| row.node_count)
        .unwrap_or(0)
}

fn community_node_count(store: &Store) -> i64 {
    let conn = store.conn();
    crate::store::configs::list_nodes_by_source(&conn, crate::store::configs::SOURCE_COMMUNITY)
        .map(|nodes| nodes.len() as i64)
        .unwrap_or(0)
}

fn seed_checked_at(store: &Store) -> i64 {
    let conn = store.conn();
    crate::store::seed_cache::load(&conn)
        .ok()
        .flatten()
        .map(|row| row.checked_at)
        .unwrap_or(0)
}

fn community_checked_at(store: &Store) -> i64 {
    let conn = store.conn();
    crate::community_nodes::last_checked_at(&conn)
}

fn seed_trial_expired(store: &Store) -> bool {
    let conn = store.conn();
    crate::trial::ensure_seed_trial_active(&conn).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn switches_default_to_enabled_and_only_zero_disables() {
        let store = store();
        let settings = read_settings(&store);
        assert!(settings.servers && settings.seed && settings.subscriptions);

        {
            let conn = store.conn();
            settings::set(&conn, SERVERS_ENABLED_KEY, "0").unwrap();
            settings::set(&conn, SEED_ENABLED_KEY, "yes").unwrap();
        }
        let settings = read_settings(&store);
        assert!(!settings.servers);
        assert!(settings.seed, "非 0 的脏值按启用处理");
    }

    #[test]
    fn a_missing_servers_timestamp_is_due_and_a_recorded_one_respects_the_interval() {
        let store = store();
        let settings = read_settings(&store);
        assert_eq!(settings.servers_checked_at, 0);
        assert!(crate::subscriptions::is_due(settings.servers_checked_at, 1_000, 360));

        record_servers_attempt(&store, 7);
        let checked_at = read_settings(&store).servers_checked_at;
        assert!(checked_at > 0, "每次尝试后都要落时间戳");
        assert!(!crate::subscriptions::is_due(checked_at, checked_at + 60_000, 360));
        assert!(crate::subscriptions::is_due(checked_at, checked_at + 360 * 60_000, 360));
        assert_eq!(read_settings(&store).servers_epoch, 7, "写的是捕获时的代次");
    }

    #[test]
    fn a_stale_servers_result_is_dropped_and_does_not_advance_the_timestamp() {
        let store = store();
        assert_eq!(read_settings(&store).servers_checked_at, 0);

        // 同步期间换号：捕获代次 1、返回时代次 2 → 结果丢弃。
        assert_eq!(servers_skip_reason(1, true, 2), Some("account_changed"));
        // 同步期间登出：同样丢弃。
        assert_eq!(servers_skip_reason(2, false, 2), Some("signed_out"));
        assert_eq!(
            read_settings(&store).servers_checked_at,
            0,
            "被丢弃的结果不推进时间戳"
        );

        // 同代次才采纳。
        assert_eq!(servers_skip_reason(2, true, 2), None);
        record_servers_attempt(&store, 2);
        let settings = read_settings(&store);
        assert!(settings.servers_checked_at > 0);
        assert_eq!(settings.servers_epoch, 2);
    }

    #[tokio::test]
    async fn a_signed_out_servers_class_skips_without_recording_an_attempt() {
        let _guard = crate::test_support::AUTH_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        crate::test_support::install_test_secrets();
        crate::control_plane::auth::clear_tokens_for_test();
        let store = store();
        let settings = read_settings(&store);
        let result = servers_class(
            &store,
            Trigger::Manual,
            &settings,
            crate::store::now_ms(),
            "nrf_test",
        )
        .await;
        assert_eq!(result.class.state, "skipped");
        assert_eq!(result.class.reason.as_deref(), Some("signed_out"));
        assert!(result.data.is_none());
        assert_eq!(
            read_settings(&store).servers_checked_at,
            0,
            "未登录不写时间戳"
        );
    }

    #[tokio::test]
    async fn a_scheduled_community_class_without_consent_does_not_participate() {
        let store = store();
        let settings = read_settings(&store);
        let class = community_class(
            &store,
            Trigger::Scheduled,
            &settings,
            crate::store::now_ms(),
            "nrf_test",
        )
        .await;
        assert_eq!(class.state, "skipped");
        assert!(!class.participated, "前置不满足的定时类不发事件");
    }

    #[tokio::test]
    async fn a_manual_run_without_subscriptions_returns_no_items() {
        let store = store();
        let settings = read_settings(&store);
        let result = subscriptions_class(
            &store,
            Trigger::Manual,
            &settings,
            crate::store::now_ms(),
            "nrf_test",
        )
        .await;
        assert_eq!(result.class.state, "skipped");
        assert_eq!(result.class.reason.as_deref(), Some("no_subscriptions"));
        assert!(result.items.is_empty());
    }

    #[test]
    fn the_report_always_carries_four_classes_and_serializes_flat() {
        let report = in_flight_report("nrf_0000000000000001".into(), Trigger::Manual, iso_now());
        let value = report.to_json();
        assert_eq!(value["trigger"], "manual");
        assert_eq!(value["servers"]["state"], "skipped");
        assert_eq!(value["servers"]["reason"], "in_flight");
        assert_eq!(value["servers"]["data"], Value::Null);
        assert_eq!(value["seed"]["state"], "skipped");
        assert_eq!(value["community"]["state"], "skipped");
        assert_eq!(value["subscriptions"]["state"], "skipped");
        assert_eq!(value["subscriptions"]["items"], json!([]));
        assert_eq!(value["started_at"], value["finished_at"]);
    }

    #[test]
    fn a_failed_subscription_dominates_the_class_state() {
        let store = store();
        let items = vec![
            SubscriptionResult {
                class: ClassResult::skipped("disabled"),
                subscription_id: "sub_a".into(),
            },
            SubscriptionResult {
                class: ClassResult::error("provider_unavailable"),
                subscription_id: "sub_b".into(),
            },
        ];
        let class = aggregate_subscriptions(&store, &items);
        assert_eq!(class.state, "error");
        assert_eq!(class.reason.as_deref(), Some("provider_unavailable"));
        assert_ne!(class.reason.as_deref(), Some("disabled"));
    }

    #[test]
    fn an_updated_subscription_outranks_a_failed_one() {
        let store = store();
        let items = vec![
            SubscriptionResult {
                class: ClassResult::error("provider_unavailable"),
                subscription_id: "sub_a".into(),
            },
            SubscriptionResult {
                class: ClassResult::ran("updated"),
                subscription_id: "sub_b".into(),
            },
        ];
        let class = aggregate_subscriptions(&store, &items);
        assert_eq!(class.state, "updated");
    }

    #[test]
    fn no_subscription_means_unchanged_with_no_items() {
        let store = store();
        let class = aggregate_subscriptions(&store, &[]);
        assert_eq!(class.state, "unchanged");
        assert_eq!(class.node_count, 0);
    }
}
