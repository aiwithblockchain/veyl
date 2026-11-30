//! 订阅（阶段 1a）：拉取、整组替换、状态记录与事件。
//!
//! 不变量（`docs/design/subscriptions-1a-contract.md` §1）：
//!
//! 1. 一个节点可属于多个订阅，但 `nodes` 里仍只有一行（`(source, source_key)` 唯一）；
//! 2. 订阅内身份是 `(server, port, method)`，远端改名不换 id、不丢用户改名；
//! 3. 订阅 URL 只进 `secrets.enc`，任何返回、日志、事件都只给 host；
//! 4. 刷新失败不动节点；成功是整组替换，只删不再被任何订阅引用的节点；
//! 5. 刷新只写库，不重建运行配置。

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Mutex, OnceLock};

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::store::{configs, iso_from_ms, now_ms, subscriptions as subs, Store, StoreResult};

/// 与 `nodes::fetch_subscription` 一致：订阅内容最多 1 MiB。
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SubError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
    pub details: Value,
}

impl SubError {
    fn new(code: &'static str, reason: &'static str, retryable: bool) -> Self {
        Self {
            code,
            message: String::new(),
            retryable,
            details: json!({ "reason": reason }),
        }
    }

    fn internal() -> Self {
        Self::new("INTERNAL", "internal", true)
    }

    fn not_found() -> Self {
        Self::new("NOT_FOUND", "subscription_not_found", false)
    }

    fn insecure_url() -> Self {
        Self::new("INVALID_ARGUMENT", "insecure_url", false)
    }

    fn conflict() -> Self {
        Self::new("CONFLICT", "refresh_in_progress", true)
    }

    /// 界面命令的信封形状与 `agent::commands::command_error` 一致。
    pub fn to_value(&self) -> Value {
        json!({
            "contract_version": crate::runtime::EVENT_CONTRACT_VERSION,
            "code": self.code,
            "message": "",
            "retryable": self.retryable,
            "details": self.details,
            "request_id": "",
        })
    }
}

fn db_error(error: crate::store::StoreError) -> SubError {
    log::warn!("[subscriptions] 写库失败：{error}");
    SubError::internal()
}

/// 落库主体可能碰到库错误或凭据写入失败，两者都要整体回滚。
enum ApplyError {
    Db(crate::store::StoreError),
    Secret(crate::secrets::SecretError),
}

impl From<crate::store::StoreError> for ApplyError {
    fn from(error: crate::store::StoreError) -> Self {
        ApplyError::Db(error)
    }
}

impl From<rusqlite::Error> for ApplyError {
    fn from(error: rusqlite::Error) -> Self {
        ApplyError::Db(error.into())
    }
}

impl From<crate::secrets::SecretError> for ApplyError {
    fn from(error: crate::secrets::SecretError) -> Self {
        ApplyError::Secret(error)
    }
}

impl ApplyError {
    fn log(&self, id: &str) {
        match self {
            ApplyError::Db(error) => log::warn!("[subscriptions] 写库失败 id={id} error={error}"),
            ApplyError::Secret(error) => {
                log::warn!("[subscriptions] 写凭据失败 id={id} error={error}")
            }
        }
    }
}

fn secret_error() -> SubError {
    SubError::new("INTERNAL", "secret_store_failed", true)
}

// ---------- in-flight ----------

static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn in_flight() -> &'static Mutex<HashSet<String>> {
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 同一订阅同时只允许一个刷新（手动与将来的定时共用）。
struct RefreshGuard(String);

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        if let Ok(mut ids) = in_flight().lock() {
            ids.remove(&self.0);
        }
    }
}

fn begin_refresh(id: &str) -> Option<RefreshGuard> {
    let mut ids = in_flight().lock().unwrap_or_else(|error| error.into_inner());
    if !ids.insert(id.to_string()) {
        return None;
    }
    Some(RefreshGuard(id.to_string()))
}

// ---------- JSON 形状 ----------

fn iso_or_null(ms: i64) -> Value {
    if ms <= 0 {
        Value::Null
    } else {
        json!(iso_from_ms(ms))
    }
}

fn url_host_of(sub: &subs::Subscription) -> String {
    crate::secrets::get_secret(&sub.url_ref)
        .ok()
        .flatten()
        .and_then(|url| reqwest::Url::parse(url.trim()).ok())
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default()
}

fn summary_json(conn: &Connection, sub: &subs::Subscription) -> StoreResult<Value> {
    let node_count = subs::node_count(conn, &sub.id)?;
    Ok(json!({
        "id": sub.id,
        "name": sub.name,
        "enabled": sub.enabled,
        "node_count": node_count,
        "url_host": url_host_of(sub),
        "last_checked_at": iso_or_null(sub.last_checked_at),
        "last_success_at": iso_or_null(sub.last_success_at),
        "last_result": sub.last_result,
        "last_reason": sub.last_reason,
        "created_at": iso_from_ms(sub.created_at),
        "updated_at": iso_from_ms(sub.updated_at),
    }))
}

fn detail_json(conn: &Connection, sub: &subs::Subscription) -> StoreResult<Value> {
    let mut value = summary_json(conn, sub)?;
    let current = configs::global(conn)?.and_then(|config| config.current_node_id);
    let nodes: Vec<Value> = subs::nodes(conn, &sub.id)?
        .into_iter()
        .map(|node| {
            json!({
                "node_id": node.node_id,
                "name": node.name,
                "server": node.server,
                "port": node.port,
                "method": node.method,
                "current": current.as_deref() == Some(node.node_id.as_str()),
            })
        })
        .collect();
    value["nodes"] = Value::Array(nodes);
    Ok(value)
}

fn outcome_json(
    state: &str,
    node_count: i64,
    added: i64,
    removed: i64,
    renamed: i64,
    current_changed: bool,
    replacement: Option<&str>,
    reason: Option<&str>,
) -> Value {
    json!({
        "state": state,
        "node_count": node_count,
        "added": added,
        "removed": removed,
        "renamed": renamed,
        "current_node_changed": current_changed,
        "replacement_node_name": replacement,
        "reason": reason,
    })
}

// ---------- 事件 ----------

fn emit_changed(id: &str, change: &str, node_count: i64) {
    log::debug!("订阅事件 subscription-changed id={id} change={change} node_count={node_count}");
    crate::agent::app_handle::emit(
        "subscription-changed",
        json!({
            "contract_version": crate::runtime::EVENT_CONTRACT_VERSION,
            "id": id,
            "change": change,
            "node_count": node_count,
            "emitted_at": chrono::Utc::now()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }),
    );
}

fn emit_nodes_changed(store: &Store, reason: &str, changed: &[String]) {
    if !changed.is_empty() {
        log::debug!(
            "订阅事件 node-list-changed reason={reason} count={}",
            changed.len()
        );
        crate::seed::emit_node_list_changed(store, reason, None, changed);
    }
}

// ---------- 查询 ----------

pub fn list_json(store: &Store) -> StoreResult<Value> {
    let conn = store.conn();
    let rows = subs::list(&conn)?;
    let mut out = Vec::with_capacity(rows.len());
    for sub in &rows {
        out.push(summary_json(&conn, sub)?);
    }
    Ok(json!({ "subscriptions": out }))
}

pub fn get_json(store: &Store, id: &str) -> Result<Value, SubError> {
    let conn = store.conn();
    let Some(sub) = subs::get(&conn, id).map_err(db_error)? else {
        return Err(SubError::not_found());
    };
    detail_json(&conn, &sub).map_err(db_error)
}

/// 只改名字。改地址 = 删除后重建（1a 不提供改 URL）。
pub fn rename(store: &Store, id: &str, name: &str) -> Result<Value, SubError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(SubError::new("INVALID_ARGUMENT", "invalid_name", false));
    }
    let conn = store.conn();
    if subs::get(&conn, id).map_err(db_error)?.is_none() {
        return Err(SubError::not_found());
    }
    if !subs::rename(&conn, id, name).map_err(db_error)? {
        return Err(SubError::not_found());
    }
    let sub = subs::get(&conn, id).map_err(db_error)?.ok_or_else(SubError::not_found)?;
    let value = summary_json(&conn, &sub).map_err(db_error)?;
    let count = subs::node_count(&conn, id).map_err(db_error)?;
    drop(conn);
    emit_changed(id, "updated", count);
    log::info!("订阅已改名 id={id} name={name}");
    Ok(value)
}

pub fn set_enabled(store: &Store, id: &str, enabled: bool) -> Result<Value, SubError> {
    let conn = store.conn();
    if !subs::set_enabled(&conn, id, enabled).map_err(db_error)? {
        return Err(SubError::not_found());
    }
    let sub = subs::get(&conn, id).map_err(db_error)?.ok_or_else(SubError::not_found)?;
    let value = summary_json(&conn, &sub).map_err(db_error)?;
    let count = subs::node_count(&conn, id).map_err(db_error)?;
    drop(conn);
    emit_changed(id, "enabled", count);
    log::info!("订阅启停 id={id} enabled={enabled}");
    Ok(value)
}

// ---------- 刷新 ----------

/// 手动/定时共用的收尾日志：只输出状态与原因，绝不含 URL。
fn log_refresh_done(id: &str, trigger: &str, outcome: &Value) {
    let state = outcome["state"].as_str().unwrap_or("unknown");
    if state == subs::RESULT_UNCHANGED {
        log::debug!(
            "订阅刷新完成 id={id} trigger={trigger} state=unchanged node_count={}",
            outcome["node_count"]
        );
    } else {
        log::info!(
            "订阅刷新完成 id={id} trigger={trigger} state={state} node_count={} added={} removed={} renamed={} reason={}",
            outcome["node_count"],
            outcome["added"],
            outcome["removed"],
            outcome["renamed"],
            outcome["reason"].as_str().unwrap_or("-"),
        );
    }
}

pub async fn refresh(store: &Store, id: &str) -> Result<Value, SubError> {
    refresh_with_trigger(store, id, now_ms(), "manual", |url, etag| async move {
        crate::public_http::get(&url, etag.as_deref(), MAX_BYTES).await
    })
    .await
}

/// 后台定时任务入口：与手动共用实现，只在日志 trigger 上区分。
pub async fn refresh_scheduled(store: &Store, id: &str) -> Result<Value, SubError> {
    refresh_with_trigger(store, id, now_ms(), "scheduled", |url, etag| async move {
        crate::public_http::get(&url, etag.as_deref(), MAX_BYTES).await
    })
    .await
}

/// 可注入 fetcher：测试不联网（生产路径走 refresh / refresh_scheduled）。
#[cfg(test)]
pub(crate) async fn refresh_with<F, Fut>(
    store: &Store,
    id: &str,
    now: i64,
    fetch: F,
) -> Result<Value, SubError>
where
    F: Fn(String, Option<String>) -> Fut,
    Fut: Future<Output = Result<crate::public_http::PublicResponse, String>>,
{
    refresh_with_trigger(store, id, now, "manual", fetch).await
}

pub(crate) async fn refresh_with_trigger<F, Fut>(
    store: &Store,
    id: &str,
    now: i64,
    trigger: &'static str,
    fetch: F,
) -> Result<Value, SubError>
where
    F: Fn(String, Option<String>) -> Fut,
    Fut: Future<Output = Result<crate::public_http::PublicResponse, String>>,
{
    let sub = {
        let conn = store.conn();
        match subs::get(&conn, id).map_err(db_error)? {
            Some(sub) => sub,
            None => return Err(SubError::not_found()),
        }
    };
    let Some(_guard) = begin_refresh(id) else {
        return Err(SubError::conflict());
    };
    log::debug!("订阅刷新开始 id={id} trigger={trigger}");

    // 1. URL 只从 secrets.enc 取；解不开就记 invalid，节点不动。
    let url = match crate::secrets::get_secret(&sub.url_ref) {
        Ok(Some(url)) if !url.trim().is_empty() => url,
        _ => {
            record_failure(store, &sub.id, subs::RESULT_INVALID, Some("secret_unavailable"), now);
            let count = node_count(store, &sub.id);
            emit_changed(&sub.id, "refreshed", count);
            let outcome = outcome_json(
                subs::RESULT_INVALID,
                count,
                0,
                0,
                0,
                false,
                None,
                Some("secret_unavailable"),
            );
            log_refresh_done(&sub.id, trigger, &outcome);
            return Ok(outcome);
        }
    };

    // 兜底：存量地址也应满足 https 且不带 userinfo；不满足就不联网。
    if validate_subscription_url(&url).is_err() {
        record_failure(store, &sub.id, subs::RESULT_INVALID, Some("invalid_url"), now);
        let count = node_count(store, &sub.id);
        emit_changed(&sub.id, "refreshed", count);
        let outcome = outcome_json(
            subs::RESULT_INVALID,
            count,
            0,
            0,
            0,
            false,
            None,
            Some("invalid_url"),
        );
        log_refresh_done(&sub.id, trigger, &outcome);
        return Ok(outcome);
    }

    // 2. 条件请求：304 直接算 unchanged。
    let response = match fetch(url, sub.etag.clone()).await {
        Ok(response) => response,
        Err(message) => {
            let reason = fetch_reason(&message);
            record_failure(store, &sub.id, subs::RESULT_OFFLINE, Some(reason), now);
            let count = node_count(store, &sub.id);
            emit_changed(&sub.id, "refreshed", count);
            let outcome = outcome_json(
                subs::RESULT_OFFLINE,
                count,
                0,
                0,
                0,
                false,
                None,
                Some(reason),
            );
            log_refresh_done(&sub.id, trigger, &outcome);
            return Ok(outcome);
        }
    };
    if response.status == 304 {
        let count = {
            let conn = store.conn();
            let _ = subs::record_success(
                &conn,
                &sub.id,
                subs::RESULT_UNCHANGED,
                response.etag.as_deref().or(sub.etag.as_deref()),
                sub.content_hash.as_deref(),
                now,
            );
            subs::node_count(&conn, &sub.id).unwrap_or(0)
        };
        emit_changed(&sub.id, "refreshed", count);
        return Ok(outcome_json(
            subs::RESULT_UNCHANGED,
            count,
            0,
            0,
            0,
            false,
            None,
            None,
        ));
    }

    // 3. 解析；失败不动节点。
    let parsed = match parse_body(&response.body) {
        Ok(parsed) => parsed,
        Err(reason) => {
            record_failure(store, &sub.id, subs::RESULT_INVALID, Some(reason), now);
            let count = node_count(store, &sub.id);
            emit_changed(&sub.id, "refreshed", count);
            let outcome = outcome_json(
                subs::RESULT_INVALID,
                count,
                0,
                0,
                0,
                false,
                None,
                Some(reason),
            );
            log_refresh_done(&sub.id, trigger, &outcome);
            return Ok(outcome);
        }
    };
    let hash = subs::content_hash(&parsed);

    // 4. 内容没变：只更新状态，不碰节点。
    if sub.content_hash.as_deref() == Some(hash.as_str()) {
        let count = {
            let conn = store.conn();
            let _ = subs::record_success(
                &conn,
                &sub.id,
                subs::RESULT_UNCHANGED,
                response.etag.as_deref(),
                Some(&hash),
                now,
            );
            subs::node_count(&conn, &sub.id).unwrap_or(0)
        };
        emit_changed(&sub.id, "refreshed", count);
        let outcome = outcome_json(
            subs::RESULT_UNCHANGED,
            count,
            0,
            0,
            0,
            false,
            None,
            None,
        );
        log_refresh_done(&sub.id, trigger, &outcome);
        return Ok(outcome);
    }

    // 5. 数据事务：任何一步失败整体回滚，节点不变。
    let mut new_refs = Vec::new();
    let applied = {
        let conn = store.conn();
        let applied = (|| -> Result<Applied, ApplyError> {
            let tx = conn.unchecked_transaction()?;
            let applied = apply_tx(
                &tx,
                &sub.id,
                &parsed,
                response.etag.as_deref(),
                &hash,
                now,
                true,
                &mut new_refs,
            )?;
            tx.commit()?;
            Ok(applied)
        })();
        applied
    };
    let applied = match applied {
        Ok(applied) => applied,
        Err(error) => {
            error.log(&sub.id);
            // 新写进 secrets.enc 的密码要回滚；已有节点被覆盖的密码回滚不了（契约接受的窗口）。
            delete_secrets(&new_refs);
            // 数据事务失败：失败记录另开小事务写，保证留痕。
            record_failure(store, &sub.id, subs::RESULT_INVALID, Some("local_write"), now);
            log::warn!("订阅刷新失败 id={} trigger={trigger} reason=local_write", sub.id);
            return Err(SubError::internal());
        }
    };

    // 6. 提交成功后才删凭据、发事件。
    delete_secrets(&applied.removed_refs);
    for config_id in &applied.updated_configs {
        crate::seed::emit_config_updated(store, config_id);
    }
    emit_nodes_changed(store, "subscription_refreshed", &applied.changed_ids);
    emit_changed(&sub.id, "refreshed", applied.node_count);

    let outcome = outcome_json(
        subs::RESULT_UPDATED,
        applied.node_count,
        applied.added,
        applied.removed,
        applied.renamed,
        applied.current_changed,
        applied.replacement_name.as_deref(),
        None,
    );
    log_refresh_done(&sub.id, trigger, &outcome);
    Ok(outcome)
}

// ---------- 新建 ----------

pub async fn create(store: &Store, url: String, name: Option<String>) -> Result<Value, SubError> {
    create_with(store, url, name, now_ms(), |url, etag| async move {
        crate::public_http::get(&url, etag.as_deref(), MAX_BYTES).await
    })
    .await
}

pub(crate) async fn create_with<F, Fut>(
    store: &Store,
    url: String,
    name: Option<String>,
    now: i64,
    fetch: F,
) -> Result<Value, SubError>
where
    F: Fn(String, Option<String>) -> Fut,
    Fut: Future<Output = Result<crate::public_http::PublicResponse, String>>,
{
    let url = url.trim().to_string();
    let parsed_url = validate_subscription_url(&url)?;
    let host = parsed_url
        .host_str()
        .filter(|host| !host.is_empty())
        .unwrap_or("-")
        .to_string();

    let response = fetch(url.clone(), None)
        .await
        .map_err(|message| create_fetch_error(&message))?;
    let parsed = parse_body(&response.body)
        .map_err(|reason| SubError::new("INVALID_ARGUMENT", reason, false))?;
    let hash = subs::content_hash(&parsed);

    let id = new_id(&url, now);
    let url_ref = subs::url_ref(&id);
    let display_name = name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| host.clone());

    crate::secrets::set_secret(&url_ref, &url).map_err(|_| secret_error())?;

    let mut new_refs = Vec::new();
    let applied = {
        let conn = store.conn();
        let applied = (|| -> Result<Applied, ApplyError> {
            let tx = conn.unchecked_transaction()?;
            subs::insert(
                &tx,
                &subs::NewSubscription {
                    id: &id,
                    name: &display_name,
                    url_ref: &url_ref,
                },
            )?;
            let applied = apply_tx(
                &tx,
                &id,
                &parsed,
                response.etag.as_deref(),
                &hash,
                now,
                true,
                &mut new_refs,
            )?;
            tx.commit()?;
            Ok(applied)
        })();
        applied
    };

    let applied = match applied {
        Ok(applied) => applied,
        Err(error) => {
            error.log(&id);
            // 新节点密码先写 secrets.enc，事务失败要一并删；已覆盖的旧密码回滚不了。
            delete_secrets(&new_refs);
            let _ = crate::secrets::delete_secret(&url_ref);
            return Err(SubError::internal());
        }
    };

    delete_secrets(&applied.removed_refs);
    for config_id in &applied.updated_configs {
        crate::seed::emit_config_updated(store, config_id);
    }
    emit_nodes_changed(store, "subscription_created", &applied.changed_ids);
    emit_changed(&id, "created", applied.node_count);
    // 名字是用户输入或 URL host，不是完整地址。
    log::info!(
        "订阅已创建 id={id} name={display_name} node_count={} trigger=manual",
        applied.node_count
    );

    get_json(store, &id)
}

// ---------- 删除 ----------

pub fn delete(store: &Store, id: &str) -> Result<Value, SubError> {
    // 一个守卫贯穿「读 + 事务」：两段之间不能放开连接锁，否则别的刷新可能插进来。
    // emit_* 会再取同一把不可重入的锁，所以必须在 drop(conn) 之后调用。
    let conn = store.conn();
    let Some(sub) = subs::get(&conn, id).map_err(db_error)? else {
        return Err(SubError::not_found());
    };
    let links = subs::links(&conn, id).map_err(db_error)?;
    let (global, _) = configs::ensure_global(&conn).map_err(db_error)?;
    let global_id = global.id;
    let previous = previous_current(&conn, std::slice::from_ref(&global_id)).map_err(db_error)?;
    let mut previous_names = HashMap::new();
    for link in &links {
        if let Ok(Some(node)) = configs::get_node(&conn, &link.node_id) {
            previous_names.insert(node.id.clone(), node.name.clone());
        }
    }
    let active_id = configs::active(&conn).ok().flatten().map(|config| config.id);

    let result = (|| -> StoreResult<(i64, i64, Vec<String>, Option<String>, Option<String>, Vec<String>, Vec<String>)> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM subscription_nodes WHERE subscription_id = ?1",
            rusqlite::params![id],
        )?;

        // 删除订阅一律连带删除它独有的节点；仍被其他订阅引用的只解除关联。
        let mut removed_nodes = 0i64;
        let mut kept_nodes = 0i64;
        let mut removed_refs = Vec::new();
        let mut changed_ids = Vec::new();
        for link in &links {
            let others = subs::subscribers_of_node(&tx, &link.node_id)?;
            if !others.is_empty() {
                kept_nodes += 1;
                continue;
            }
            if let Some(node) = configs::get_node(&tx, &link.node_id)? {
                // 已在事务里：用它不开事务，且显式清 config_nodes（不靠连接级外键）。
                configs::delete_node_with_bindings(&tx, &link.node_id)?;
                removed_refs.push(node.password_ref.clone());
                changed_ids.push(link.node_id.clone());
                removed_nodes += 1;
            }
        }

        subs::delete_row(&tx, id)?;
        let (removed_name, replacement_name, updated_configs) =
            crate::community_nodes::reconcile_current(
                &tx,
                std::slice::from_ref(&global_id),
                &previous,
                &previous_names,
                active_id.as_ref(),
            )?;
        tx.commit()?;
        Ok((
            removed_nodes,
            kept_nodes,
            removed_refs,
            replacement_name,
            removed_name,
            updated_configs,
            changed_ids,
        ))
    })();

    let (removed_nodes, kept_nodes, removed_refs, replacement_name, removed_name, updated_configs, changed_ids) =
        result.map_err(db_error)?;
    drop(conn);
    delete_secrets(&removed_refs);
    let _ = crate::secrets::delete_secret(&sub.url_ref);
    for config_id in &updated_configs {
        crate::seed::emit_config_updated(store, config_id);
    }
    emit_nodes_changed(store, "subscription_deleted", &changed_ids);
    emit_changed(id, "deleted", 0);
    if !updated_configs.is_empty() {
        log::info!(
            "当前节点回落 id={id} from={} to={}",
            removed_name.as_deref().unwrap_or("-"),
            replacement_name.as_deref().unwrap_or("-"),
        );
    }
    log::info!(
        "订阅已删除 id={id} removed_nodes={removed_nodes} kept_nodes={kept_nodes} current_node_changed={} replacement={}",
        !updated_configs.is_empty(),
        replacement_name.as_deref().unwrap_or("-"),
    );

    Ok(json!({
        "removed_nodes": removed_nodes,
        "kept_nodes": kept_nodes,
        "current_node_changed": !updated_configs.is_empty(),
        "replacement_node_name": replacement_name,
    }))
}

// ---------- 主体 ----------

struct Applied {
    added: i64,
    removed: i64,
    renamed: i64,
    node_count: i64,
    changed_ids: Vec<String>,
    removed_refs: Vec<String>,
    current_changed: bool,
    replacement_name: Option<String>,
    updated_configs: Vec<String>,
}

fn previous_current(conn: &Connection, config_ids: &[String]) -> StoreResult<HashMap<String, String>> {
    let mut out = HashMap::new();
    for config_id in config_ids {
        if let Some(config) = configs::get(conn, config_id)? {
            if let Some(node_id) = config.current_node_id {
                out.insert(config_id.clone(), node_id);
            }
        }
    }
    Ok(out)
}

/// 整组替换的落库主体；调用方负责事务与提交后的凭据/事件。
#[allow(clippy::too_many_arguments)]
fn apply_tx(
    tx: &Connection,
    subscription_id: &str,
    nodes: &[crate::nodes::ParsedNode],
    etag: Option<&str>,
    content_hash: &str,
    now: i64,
    record_success: bool,
    new_refs: &mut Vec<String>,
) -> Result<Applied, ApplyError> {
    let (global, _) = configs::ensure_global(tx)?;
    let existing = subs::links(tx, subscription_id)?;
    let mut remaining: HashMap<String, subs::Link> = existing
        .iter()
        .map(|link| (link.remote_key.clone(), link.clone()))
        .collect();
    let previous = previous_current(tx, std::slice::from_ref(&global.id))?;
    let mut previous_names = HashMap::new();
    for link in &existing {
        if let Some(node) = configs::get_node(tx, &link.node_id)? {
            previous_names.insert(node.id.clone(), node.name.clone());
        }
    }
    let active_id = configs::active(tx).ok().flatten().map(|config| config.id);

    let mut seen = HashSet::new();
    let mut new_links = Vec::new();
    let mut added = 0i64;
    let mut renamed = 0i64;
    let mut changed_ids = Vec::new();

    for (position, node) in nodes.iter().enumerate() {
        let key = subs::remote_key(&node.server, node.port, &node.method);
        if !seen.insert(key.clone()) {
            // 同一订阅内重复 endpoint：首个胜出，其余跳过。
            log::warn!(
                "[subscriptions] 订阅内重复节点，只保留首个 id={subscription_id} key={key}"
            );
            continue;
        }
        let own_link = remaining.remove(&key);
        let node_row = match &own_link {
            Some(link) => configs::get_node(tx, &link.node_id)?,
            None => configs::find_node_by_source_key(tx, configs::SOURCE_URL, &key)?,
        };

        let node_id = match node_row {
            Some(row) => {
                let shared_elsewhere = subs::subscribers_of_node(tx, &row.id)?
                    .iter()
                    .any(|other| other != subscription_id);
                // 本订阅已拥有这个关联时照常写密码（服务商轮换密码后能自愈）；
                // 只有「首次采纳且已被别的订阅引用」才沿用先到先得。
                if shared_elsewhere && own_link.is_none() {
                    log::warn!(
                        "[subscriptions] 节点已被其他订阅引用，沿用先到凭据 id={subscription_id} key={key}"
                    );
                } else {
                    crate::secrets::set_secret(&row.password_ref, &node.password)?;
                }
                // 孤儿节点（没有任何配置关联）被采纳时挂回全局配置，否则切不过去。
                if configs::config_ids_for_node(tx, &row.id)?.is_empty() {
                    configs::attach_node(tx, &global.id, &row.id)?;
                }
                if let Some(link) = &own_link {
                    if let Some(old_remote) = link.remote_name.as_deref() {
                        // 远端改名：只有本地名仍是旧 remote_name（用户没改过）才跟随。
                        if old_remote != node.name && row.name == old_remote {
                            configs::rename_node(tx, &row.id, &node.name)?;
                            renamed += 1;
                            changed_ids.push(row.id.clone());
                        }
                    }
                }
                row.id
            }
            None => {
                let id = crate::nodes::node_id(configs::SOURCE_URL, &key);
                let password_ref = crate::nodes::password_ref(&id);
                // 跨存储没有事务：先写密码；事务失败由调用方按 new_refs 删掉。
                crate::secrets::set_secret(&password_ref, &node.password)?;
                new_refs.push(password_ref.clone());
                configs::upsert_node(
                    tx,
                    &configs::NewNode {
                        id: &id,
                        name: &node.name,
                        server: &node.server,
                        port: node.port,
                        method: &node.method,
                        password_ref: &password_ref,
                        source: configs::SOURCE_URL,
                        source_key: &key,
                    },
                )?;
                configs::attach_node(tx, &global.id, &id)?;
                changed_ids.push(id.clone());
                id
            }
        };

        if own_link.is_none() {
            added += 1;
        }
        new_links.push(subs::Link {
            node_id,
            remote_key: key,
            remote_name: Some(node.name.clone()),
            position: position as i64,
        });
    }

    // 远端消失的节点：先解除本订阅的关联，再决定要不要删行。
    let removed_links: Vec<subs::Link> = remaining.into_values().collect();
    let removed = removed_links.len() as i64;
    subs::replace_links(tx, subscription_id, &new_links)?;
    let mut removed_refs = Vec::new();
    for link in &removed_links {
        if !subs::subscribers_of_node(tx, &link.node_id)?.is_empty() {
            // 仍被其他订阅引用：只解除关联，节点行保留。
            continue;
        }
        if let Some(node) = configs::get_node(tx, &link.node_id)? {
            // 已在事务里：用它不开事务，且显式清 config_nodes（不靠连接级外键）。
            configs::delete_node_with_bindings(tx, &link.node_id)?;
            removed_refs.push(node.password_ref.clone());
            changed_ids.push(link.node_id.clone());
        }
    }

    // 当前节点被删：复用 community 的回落规则；只写库、不停运行时（下一次连接生效）。
    let (removed_name, replacement_name, updated_configs) =
        crate::community_nodes::reconcile_current(
            tx,
            std::slice::from_ref(&global.id),
            &previous,
            &previous_names,
            active_id.as_ref(),
        )?;
    if !updated_configs.is_empty() {
        log::info!(
            "当前节点回落 id={subscription_id} from={} to={}",
            removed_name.as_deref().unwrap_or("-"),
            replacement_name.as_deref().unwrap_or("-"),
        );
    }

    // 首次导入与刷新一样不自动选当前节点（与 NodeImport URL 路径一致），由用户自己选。
    if record_success {
        subs::record_success(
            tx,
            subscription_id,
            subs::RESULT_UPDATED,
            etag,
            Some(content_hash),
            now,
        )?;
    }

    Ok(Applied {
        added,
        removed,
        renamed,
        node_count: new_links.len() as i64,
        changed_ids,
        removed_refs,
        current_changed: !updated_configs.is_empty(),
        replacement_name,
        updated_configs,
    })
}

fn delete_secrets(refs: &[String]) {
    for reference in refs {
        let _ = crate::secrets::delete_secret(reference);
    }
}

fn record_failure(store: &Store, id: &str, result: &str, reason: Option<&str>, now: i64) {
    let conn = store.conn();
    if let Err(error) = subs::record_failure(&conn, id, result, reason, now) {
        log::warn!("[subscriptions] 写失败记录失败 id={id} error={error}");
    }
}

fn node_count(store: &Store, id: &str) -> i64 {
    let conn = store.conn();
    subs::node_count(&conn, id).unwrap_or(0)
}

// ---------- 定时 ----------

/// 定时刷新是否到期。`interval_minutes = 0` 表示只手动刷新，永不自动。
///
/// 判据用持久化的 `last_checked_at`（失败也会推进），所以失败不会每分钟重试；
/// 从未尝试（0）视为到期。
pub(crate) fn is_due(last_checked_at: i64, now: i64, interval_minutes: u16) -> bool {
    if interval_minutes == 0 {
        return false;
    }
    if last_checked_at <= 0 {
        return true;
    }
    now.saturating_sub(last_checked_at) >= i64::from(interval_minutes) * 60_000
}

/// 定时任务起跑前再确认一次：从「列出到期」到任务真正开始之间，用户可能刚停用。
/// 读库失败不是「停用」，要由调用方单独记 warn。
pub fn is_enabled(store: &Store, id: &str) -> Result<bool, SubError> {
    let conn = store.conn();
    match subs::get(&conn, id) {
        Ok(Some(sub)) => Ok(sub.enabled),
        Ok(None) => Ok(false),
        Err(error) => Err(db_error(error)),
    }
}

/// 这一轮该刷新的订阅 id。只读库、读完立刻释放连接，供后台循环每分钟调用。
pub fn due_subscription_ids(store: &Store, now: i64, interval_minutes: u16) -> Vec<String> {
    if interval_minutes == 0 {
        return Vec::new();
    }
    let rows = {
        let conn = store.conn();
        match subs::list_enabled(&conn) {
            Ok(rows) => rows,
            Err(error) => {
                log::warn!("[subscriptions] 读启用订阅失败：{error}");
                return Vec::new();
            }
        }
    };
    rows.iter()
        .filter(|sub| is_due(sub.last_checked_at, now, interval_minutes))
        .map(|sub| sub.id.clone())
        .collect()
}

fn parse_body(body: &[u8]) -> Result<Vec<crate::nodes::ParsedNode>, &'static str> {
    let text = String::from_utf8_lossy(body);
    let parsed = crate::nodes::parse_subscription(&text).map_err(|error| error.reason())?;
    if parsed.nodes.is_empty() {
        return Err("not_node_text");
    }
    Ok(parsed.nodes)
}

fn fetch_reason(message: &str) -> &'static str {
    if message.contains("请求超时") {
        "timeout"
    } else if message.starts_with("连接失败") {
        "offline"
    } else {
        "fetch_failed"
    }
}

/// 订阅地址校验：只收 https，拒绝带 userinfo 的地址（`https://user:pass@…` 等于把
/// 凭据塞进地址，日志与错误文案都可能带出去）。错误只给 reason，不回显地址。
fn validate_subscription_url(url: &str) -> Result<reqwest::Url, SubError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| SubError::new("INVALID_ARGUMENT", "invalid_url", false))?;
    if parsed.scheme() != "https" {
        return Err(SubError::insecure_url());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SubError::new("INVALID_ARGUMENT", "invalid_url", false));
    }
    Ok(parsed)
}

fn create_fetch_error(message: &str) -> SubError {
    match fetch_reason(message) {
        "timeout" => SubError::new("TIMEOUT", "timeout", true),
        "offline" => SubError::new("UPSTREAM_ERROR", "fetch_failed", true),
        _ => SubError::new("UPSTREAM_ERROR", "fetch_failed", true),
    }
}

fn new_id(url: &str, now: i64) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(format!("{}\x1f{}\x1f{}", url, now, rand::random::<u64>()).as_bytes());
    format!("sub_{}", &hex::encode(hasher.finalize())[..16])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_http::PublicResponse;

    /// secrets 是进程级的：所有碰它的用例串行，写法同其他 secrets 用例。
    fn secrets_guard() -> std::sync::MutexGuard<'static, ()> {
        crate::test_support::install_test_secrets();
        crate::test_support::AUTH_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn body(nodes: &[(&str, &str, u16, &str)]) -> String {
        nodes
            .iter()
            .map(|(name, server, port, password)| {
                format!("ss://aes-256-gcm:{password}@{server}:{port}#{name}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn response(body: String) -> PublicResponse {
        PublicResponse {
            status: 200,
            etag: Some("etag-1".into()),
            body: body.into_bytes(),
        }
    }

    async fn create_one(store: &Store, content: String, name: Option<&str>) -> Result<Value, SubError> {
        let fetch = move |_url: String, _etag: Option<String>| {
            let content = content.clone();
            async move { Ok(response(content)) }
        };
        create_with(
            store,
            "https://example.com/sub".into(),
            name.map(str::to_string),
            1_000,
            fetch,
        )
        .await
    }

    async fn refresh_once(store: &Store, id: &str, content: String, status: u16) -> Result<Value, SubError> {
        let fetch = move |_url: String, _etag: Option<String>| {
            let content = content.clone();
            async move {
                if status == 304 {
                    Ok(PublicResponse {
                        status: 304,
                        etag: Some("etag-2".into()),
                        body: Vec::new(),
                    })
                } else {
                    Ok(response(content))
                }
            }
        };
        refresh_with(store, id, 2_000, fetch).await
    }

    fn url_nodes(store: &Store) -> Vec<configs::Node> {
        let conn = store.conn();
        configs::list_nodes_by_source(&conn, configs::SOURCE_URL).unwrap()
    }

    fn current_node(store: &Store) -> Option<String> {
        let conn = store.conn();
        configs::global(&conn)
            .unwrap()
            .and_then(|config| config.current_node_id)
    }

    #[tokio::test]
    async fn create_imports_nodes_attaches_them_and_defaults_the_name_to_the_host() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[
                ("n1", "1.1.1.1", 8388, "pw1"),
                ("n2", "2.2.2.2", 8388, "pw2"),
                ("n3", "3.3.3.3", 8388, "pw3"),
            ]),
            None,
        )
        .await
        .unwrap();

        assert_eq!(detail["name"], "example.com", "省略名字时用 URL host");
        assert_eq!(detail["node_count"], 3);
        assert_eq!(
            detail["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["n1", "n2", "n3"],
            "按订阅里的顺序保存"
        );
        assert_eq!(
            detail["nodes"][0]["current"], false,
            "首次导入不自动选当前节点（与 NodeImport URL 路径一致）"
        );
        assert_eq!(current_node(&store), None);
        assert_eq!(url_nodes(&store).len(), 3);
        let conn = store.conn();
        let attached = configs::list_nodes(&conn, &configs::global(&conn).unwrap().unwrap().id).unwrap();
        assert_eq!(attached.len(), 3, "节点并入全局配置");
        assert!(detail["nodes"][0].get("password").is_none(), "不返回密码");
    }

    #[tokio::test]
    async fn a_non_https_url_is_rejected_without_writing() {
        let _guard = secrets_guard();
        let store = store();
        let fetch = |_url: String, _etag: Option<String>| async {
            Ok(response(body(&[("n1", "1.1.1.1", 8388, "pw")])))
        };
        let error = create_with(&store, "http://example.com/sub".into(), None, 1_000, fetch)
            .await
            .unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert_eq!(error.details["reason"], "insecure_url");
        {
            let conn = store.conn();
            assert!(subs::list(&conn).unwrap().is_empty());
        }
        assert!(url_nodes(&store).is_empty());
    }

    #[tokio::test]
    async fn a_failed_first_fetch_creates_nothing() {
        let _guard = secrets_guard();
        let store = store();
        let fetch = |_url: String, _etag: Option<String>| async {
            Err::<PublicResponse, String>("连接失败（https://example.com）".into())
        };
        let error = create_with(&store, "https://example.com/sub".into(), None, 1_000, fetch)
            .await
            .unwrap_err();
        assert_eq!(error.code, "UPSTREAM_ERROR");
        assert_eq!(error.details["reason"], "fetch_failed");
        let conn = store.conn();
        assert!(subs::list(&conn).unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_offline_refresh_keeps_the_nodes() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("n1", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let fetch = |_url: String, _etag: Option<String>| async {
            Err::<PublicResponse, String>("连接失败（https://example.com）".into())
        };
        let outcome = refresh_with(&store, &id, 2_000, fetch).await.unwrap();
        assert_eq!(outcome["state"], "offline");
        assert_eq!(outcome["reason"], "offline");
        assert_eq!(url_nodes(&store).len(), 1, "失败不动节点");
        let conn = store.conn();
        let sub = subs::get(&conn, &id).unwrap().unwrap();
        assert_eq!(sub.last_result, "offline");
        assert_eq!(sub.last_reason.as_deref(), Some("offline"));
    }

    #[tokio::test]
    async fn refresh_replaces_the_whole_set() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let outcome = refresh_once(
            &store,
            &id,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("c", "3.3.3.3", 8388, "pw3")]),
            200,
        )
        .await
        .unwrap();
        assert_eq!(outcome["state"], "updated");
        assert_eq!(outcome["added"], 1);
        assert_eq!(outcome["removed"], 1);
        let conn = store.conn();
        assert_eq!(subs::node_count(&conn, &id).unwrap(), 2);
    }

    #[tokio::test]
    async fn a_remote_rename_follows_when_the_user_has_not_renamed() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("old", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let node_id = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();

        let outcome = refresh_once(&store, &id, body(&[("new", "1.1.1.1", 8388, "pw1")]), 200)
            .await
            .unwrap();
        assert_eq!(outcome["renamed"], 1);
        let conn = store.conn();
        let node = configs::get_node(&conn, &node_id).unwrap().unwrap();
        assert_eq!(node.name, "new");
        assert_eq!(node.id, node_id, "改名不换节点 id");
    }

    #[tokio::test]
    async fn a_user_rename_survives_the_remote_rename() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("old", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let node_id = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();
        {
            let conn = store.conn();
            configs::rename_node(&conn, &node_id, "mine").unwrap();
        }

        let outcome = refresh_once(&store, &id, body(&[("new", "1.1.1.1", 8388, "pw1")]), 200)
            .await
            .unwrap();
        assert_eq!(outcome["renamed"], 0);
        let conn = store.conn();
        assert_eq!(configs::get_node(&conn, &node_id).unwrap().unwrap().name, "mine");
    }

    #[tokio::test]
    async fn a_shared_node_keeps_one_row_and_survives_the_other_refresh() {
        let _guard = secrets_guard();
        let store = store();
        let a = create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let b = create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(url_nodes(&store).len(), 1, "同一 endpoint 只有一行节点");

        refresh_once(&store, &a, body(&[("y", "2.2.2.2", 8388, "pw2")]), 200)
            .await
            .unwrap();
        {
            let conn = store.conn();
            assert_eq!(subs::node_count(&conn, &a).unwrap(), 1);
            assert_eq!(subs::node_count(&conn, &b).unwrap(), 1, "A 的整组替换不删 B 的节点");
        }
        assert_eq!(url_nodes(&store).len(), 2);
    }

    #[tokio::test]
    async fn removing_the_current_node_reconciles_to_the_first_remaining() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        // 首次导入不自动选当前节点：这里先手动选中第一个，再验证被删后的回落。
        {
            let conn = store.conn();
            let global = configs::global(&conn).unwrap().unwrap();
            configs::update(
                &conn,
                &global.id,
                &configs::ConfigPatch {
                    current_node_id: Some(Some(
                        detail["nodes"][0]["node_id"].as_str().unwrap().to_string(),
                    )),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        let outcome = refresh_once(&store, &id, body(&[("b", "2.2.2.2", 8388, "pw2")]), 200)
            .await
            .unwrap();
        assert_eq!(outcome["current_node_changed"], true);
        assert_eq!(outcome["replacement_node_name"], "b");
        let conn = store.conn();
        let config = configs::global(&conn).unwrap().unwrap();
        assert_eq!(config.current_node_id.as_deref(), Some(detail["nodes"][1]["node_id"].as_str().unwrap()));
    }

    #[tokio::test]
    async fn deleting_a_subscription_always_removes_its_exclusive_nodes() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let result = delete(&store, &id).unwrap();
        assert_eq!(result["removed_nodes"], 2);
        assert_eq!(result["kept_nodes"], 0);
        assert_eq!(url_nodes(&store).len(), 0, "独有的节点随订阅删除");
        let conn = store.conn();
        assert!(subs::get(&conn, &id).unwrap().is_none());
        assert!(subs::links(&conn, &id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn deleting_a_subscription_removes_only_the_exclusive_nodes() {
        let _guard = secrets_guard();
        let store = store();
        let a = create_one(
            &store,
            body(&[("shared", "1.1.1.1", 8388, "pw1"), ("only-a", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let _b = create_one(&store, body(&[("shared", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();

        let result = delete(&store, &a).unwrap();
        assert_eq!(result["removed_nodes"], 1);
        assert_eq!(result["kept_nodes"], 1);
        let names: Vec<String> = url_nodes(&store).into_iter().map(|node| node.name).collect();
        assert_eq!(names, vec!["shared"]);
    }

    #[test]
    fn a_second_refresh_for_the_same_subscription_is_a_conflict() {
        let first = begin_refresh("sub_conflict").expect("第一次应当拿到闸门");
        assert!(begin_refresh("sub_conflict").is_none(), "同一订阅只允许一个刷新");
        drop(first);
        assert!(begin_refresh("sub_conflict").is_some(), "释放后可以再刷新");
    }

    #[tokio::test]
    async fn a_missing_subscription_secret_is_invalid_and_keeps_the_nodes() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("a", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let conn = store.conn();
        let sub = subs::get(&conn, &id).unwrap().unwrap();
        drop(conn);
        let _ = crate::secrets::delete_secret(&sub.url_ref);

        let outcome = refresh_once(&store, &id, String::new(), 200).await.unwrap();
        assert_eq!(outcome["state"], "invalid");
        assert_eq!(outcome["reason"], "secret_unavailable");
        assert_eq!(url_nodes(&store).len(), 1);
    }

    #[tokio::test]
    async fn etag_304_and_identical_content_are_unchanged() {
        let _guard = secrets_guard();
        let store = store();
        let content = body(&[("a", "1.1.1.1", 8388, "pw1")]);
        let detail = create_one(&store, content.clone(), None).await.unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let outcome = refresh_once(&store, &id, String::new(), 304).await.unwrap();
        assert_eq!(outcome["state"], "unchanged");
        assert_eq!(url_nodes(&store).len(), 1);
    }

    #[tokio::test]
    async fn an_unknown_id_is_not_found() {
        let _guard = secrets_guard();
        let store = store();
        let error = get_json(&store, "sub_missing").unwrap_err();
        assert_eq!(error.code, "NOT_FOUND");
        assert_eq!(error.details["reason"], "subscription_not_found");
    }

    #[tokio::test]
    async fn an_orphan_url_node_is_adopted_not_duplicated() {
        let _guard = secrets_guard();
        let store = store();
        let key = subs::remote_key("1.1.1.1", 8388, "aes-256-gcm");
        let node_id = crate::nodes::node_id(configs::SOURCE_URL, &key);
        let password_ref = crate::nodes::password_ref(&node_id);
        crate::secrets::set_secret(&password_ref, "pw-orphan").unwrap();
        {
            let conn = store.conn();
            let (global, _) = configs::ensure_global(&conn).unwrap();
            configs::upsert_node(
                &conn,
                &configs::NewNode {
                    id: &node_id,
                    name: "orphan",
                    server: "1.1.1.1",
                    port: 8388,
                    method: "aes-256-gcm",
                    password_ref: &password_ref,
                    source: configs::SOURCE_URL,
                    source_key: &key,
                },
            )
            .unwrap();
            configs::attach_node(&conn, &global.id, &node_id).unwrap();
        }

        let detail = create_one(&store, body(&[("new name", "1.1.1.1", 8388, "pw-orphan")]), None)
            .await
            .unwrap();
        assert_eq!(detail["node_count"], 1);
        assert_eq!(url_nodes(&store).len(), 1, "历史孤儿节点被接管，不新建");
        assert_eq!(detail["nodes"][0]["node_id"], node_id);
    }

    #[tokio::test]
    async fn an_adopted_orphan_without_config_bindings_is_attached_to_the_global_config() {
        let _guard = secrets_guard();
        let store = store();
        let key = subs::remote_key("1.1.1.1", 8388, "aes-256-gcm");
        let node_id = crate::nodes::node_id(configs::SOURCE_URL, &key);
        let password_ref = crate::nodes::password_ref(&node_id);
        crate::secrets::set_secret(&password_ref, "pw-orphan").unwrap();
        {
            // 只有节点行，没有任何 config_nodes 关联。
            let conn = store.conn();
            configs::upsert_node(
                &conn,
                &configs::NewNode {
                    id: &node_id,
                    name: "orphan",
                    server: "1.1.1.1",
                    port: 8388,
                    method: "aes-256-gcm",
                    password_ref: &password_ref,
                    source: configs::SOURCE_URL,
                    source_key: &key,
                },
            )
            .unwrap();
            let global = configs::ensure_global(&conn).unwrap().0;
            assert!(
                configs::list_nodes(&conn, &global.id).unwrap().is_empty(),
                "前提：节点还没挂到任何配置"
            );
        }

        create_one(&store, body(&[("new name", "1.1.1.1", 8388, "pw-orphan")]), None)
            .await
            .unwrap();

        {
            let conn = store.conn();
            let global = configs::global(&conn).unwrap().unwrap();
            let attached = configs::list_nodes(&conn, &global.id).unwrap();
            assert_eq!(attached.len(), 1, "采纳时挂回全局配置，节点组里切得到");
            assert_eq!(attached[0].id, node_id);
        }
    }

    #[tokio::test]
    async fn a_disabled_subscription_can_still_be_refreshed_manually() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("a", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        set_enabled(&store, &id, false).unwrap();

        let outcome = refresh_once(&store, &id, body(&[("a", "1.1.1.1", 8388, "pw1")]), 304)
            .await
            .unwrap();
        assert_eq!(outcome["state"], "unchanged");
    }

    #[tokio::test]
    async fn a_cross_subscription_password_conflict_keeps_the_first() {
        let _guard = secrets_guard();
        let store = store();
        let first = create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw-first")]), None)
            .await
            .unwrap();
        let first_id = first["nodes"][0]["node_id"].as_str().unwrap().to_string();
        let node_id = first_id.clone();

        create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw-second")]), None)
            .await
            .unwrap();

        let conn = store.conn();
        let node = configs::get_node(&conn, &node_id).unwrap().unwrap();
        drop(conn);
        assert_eq!(
            crate::secrets::get_secret(&node.password_ref).unwrap().as_deref(),
            Some("pw-first"),
            "先到的密码胜出，后到的订阅不改写"
        );
    }

    #[tokio::test]
    async fn a_shared_node_follows_the_owning_subscriptions_password_rotation() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let node_id = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();
        // 第二个订阅采纳同一节点（共享）：首次采纳沿用先到凭据。
        create_one(&store, body(&[("x", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();

        let outcome = refresh_once(&store, &id, body(&[("x", "1.1.1.1", 8388, "pw2")]), 200)
            .await
            .unwrap();
        assert_eq!(outcome["state"], "updated", "密码变了，哈希推进");
        assert_eq!(
            crate::secrets::get_secret(&crate::nodes::password_ref(&node_id))
                .unwrap()
                .as_deref(),
            Some("pw2"),
            "本订阅已拥有该关联：共享节点也跟随密码轮换"
        );
    }

    #[tokio::test]
    async fn deleting_a_subscription_clears_the_url_and_its_node_secrets() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("a", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let url_ref = subs::url_ref(&id);
        let node_id = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();
        let password_ref = crate::nodes::password_ref(&node_id);
        assert!(crate::secrets::get_secret(&url_ref).unwrap().is_some());

        delete(&store, &id).unwrap();
        assert!(crate::secrets::get_secret(&url_ref).unwrap().is_none(), "URL 密钥要删");
        assert!(
            crate::secrets::get_secret(&password_ref).unwrap().is_none(),
            "节点密码要删"
        );
    }

    #[tokio::test]
    async fn toggling_enabled_does_not_touch_nodes_or_the_current_node() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let current = current_node(&store);

        set_enabled(&store, &id, false).unwrap();
        assert_eq!(url_nodes(&store).len(), 2);
        assert_eq!(current_node(&store), current);

        set_enabled(&store, &id, true).unwrap();
        let value = get_json(&store, &id).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["node_count"], 2);
    }

    #[tokio::test]
    async fn a_duplicate_endpoint_inside_one_subscription_keeps_the_first() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[
                ("first", "1.1.1.1", 8388, "pw1"),
                ("second", "1.1.1.1", 8388, "pw2"),
            ]),
            None,
        )
        .await
        .unwrap();
        assert_eq!(detail["node_count"], 1);
        assert_eq!(detail["nodes"][0]["name"], "first");
        let id = detail["id"].as_str().unwrap().to_string();

        let outcome = refresh_once(
            &store,
            &id,
            body(&[
                ("first", "1.1.1.1", 8388, "pw1"),
                ("second", "1.1.1.1", 8388, "pw2"),
            ]),
            200,
        )
        .await
        .unwrap();
        assert_eq!(outcome["added"], 0, "重复 endpoint 不重复计数");
    }
    #[tokio::test]
    async fn reordering_the_same_nodes_is_unchanged() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let outcome = refresh_once(
            &store,
            &id,
            body(&[("b", "2.2.2.2", 8388, "pw2"), ("a", "1.1.1.1", 8388, "pw1")]),
            200,
        )
        .await
        .unwrap();
        assert_eq!(outcome["state"], "unchanged", "只调顺序不算更新");
        assert_eq!(url_nodes(&store).len(), 2);
    }

    #[tokio::test]
    async fn a_password_only_change_updates_the_secret_and_keeps_the_node_id() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(&store, body(&[("a", "1.1.1.1", 8388, "pw1")]), None)
            .await
            .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let node_id = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();

        let outcome = refresh_once(&store, &id, body(&[("a", "1.1.1.1", 8388, "pw2")]), 200)
            .await
            .unwrap();
        assert_eq!(outcome["state"], "updated");
        assert_eq!(outcome["added"], 0);
        assert_eq!(outcome["removed"], 0);
        assert_eq!(outcome["renamed"], 0);
        {
            let conn = store.conn();
            assert_eq!(
                configs::get_node(&conn, &node_id).unwrap().unwrap().id,
                node_id,
                "只改密码不换节点 id"
            );
        }
        assert_eq!(
            crate::secrets::get_secret(&crate::nodes::password_ref(&node_id))
                .unwrap()
                .as_deref(),
            Some("pw2")
        );
    }

    #[tokio::test]
    async fn deleting_the_current_node_falls_back_without_touching_the_runtime() {
        let _guard = secrets_guard();
        let store = store();
        let detail = create_one(
            &store,
            body(&[("a", "1.1.1.1", 8388, "pw1"), ("b", "2.2.2.2", 8388, "pw2")]),
            None,
        )
        .await
        .unwrap();
        let id = detail["id"].as_str().unwrap().to_string();
        let first = detail["nodes"][0]["node_id"].as_str().unwrap().to_string();

        // 手挂一个不被订阅管理的节点：删订阅后它必须留下，并成为当前节点的回落目标。
        let survivor = "nd_manual_survivor";
        let survivor_ref = crate::nodes::password_ref(survivor);
        crate::secrets::set_secret(&survivor_ref, "pw-survivor").unwrap();
        {
            let conn = store.conn();
            let global = configs::global(&conn).unwrap().unwrap();
            configs::upsert_node(
                &conn,
                &configs::NewNode {
                    id: survivor,
                    name: "survivor",
                    server: "9.9.9.9",
                    port: 8388,
                    method: "aes-256-gcm",
                    password_ref: &survivor_ref,
                    source: configs::SOURCE_MANUAL,
                    source_key: "manual-survivor",
                },
            )
            .unwrap();
            configs::attach_node(&conn, &global.id, survivor).unwrap();
            configs::update(
                &conn,
                &global.id,
                &configs::ConfigPatch {
                    current_node_id: Some(Some(first)),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        let result = delete(&store, &id).unwrap();
        assert_eq!(result["removed_nodes"], 2, "订阅独有的 a、b 都随订阅删除");
        assert_eq!(result["current_node_changed"], true);
        assert_eq!(result["replacement_node_name"], "survivor");
        assert_eq!(current_node(&store), Some(survivor.to_string()));
        // 只写库、不停运行时：引擎里没有 runtime 调用（与 community 回落一致）。
    }

    #[tokio::test]
    async fn a_url_with_userinfo_is_rejected() {
        let _guard = secrets_guard();
        let store = store();
        let fetch = |_url: String, _etag: Option<String>| async {
            Ok(response(body(&[("a", "1.1.1.1", 8388, "pw1")])))
        };
        let error = create_with(
            &store,
            "https://user:pass@example.com/sub".into(),
            None,
            1_000,
            fetch,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert_eq!(error.details["reason"], "invalid_url");
        let conn = store.conn();
        assert!(subs::list(&conn).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_concurrent_refresh_through_refresh_with_is_a_conflict() {
        let _guard = secrets_guard();
        let store = store();
        let content = body(&[("a", "1.1.1.1", 8388, "pw1")]);
        let detail = create_one(&store, content.clone(), None).await.unwrap();
        let id = detail["id"].as_str().unwrap().to_string();

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let first_barrier = barrier.clone();
        let first = {
            let store = &store;
            let id = id.clone();
            let content = content.clone();
            async move {
                let fetch = move |_url: String, _etag: Option<String>| {
                    let barrier = first_barrier.clone();
                    let content = content.clone();
                    async move {
                        // 已经占住 in-flight 闸门后才让第二个请求进来。
                        barrier.wait().await;
                        Ok(response(content))
                    }
                };
                refresh_with(store, &id, 2_000, fetch).await
            }
        };
        let second = {
            let store = &store;
            let id = id.clone();
            async move {
                barrier.wait().await;
                let fetch = |_url: String, _etag: Option<String>| async {
                    Ok(response(String::new()))
                };
                refresh_with(store, &id, 3_000, fetch).await
            }
        };
        let (first_result, second_result) = tokio::join!(first, second);
        assert!(first_result.is_ok(), "{first_result:?}");
        let error = second_result.unwrap_err();
        assert_eq!(error.code, "CONFLICT");
        assert_eq!(error.details["reason"], "refresh_in_progress");
    }

    #[test]
    fn the_periodic_gate_never_runs_when_the_interval_is_zero() {
        assert!(!is_due(0, 10_000_000, 0), "0 档只手动，从未尝试也不自动跑");
        assert!(!is_due(1_000, 10_000_000, 0));
    }

    #[test]
    fn a_subscription_never_checked_is_due() {
        assert!(is_due(0, 1_000, 30));
    }

    #[test]
    fn the_periodic_gate_waits_until_the_interval_has_passed() {
        let checked = 1_000_000;
        let cadence = 30 * 60_000;
        assert!(!is_due(checked, checked + cadence - 1, 30), "未到间隔不跑");
        assert!(is_due(checked, checked + cadence, 30), "到间隔就跑");
    }

    #[test]
    fn a_failed_check_that_advanced_the_timestamp_delays_the_retry() {
        let now = 5_000_000;
        // 失败也写 last_checked_at：一分钟前刚试过，30 分钟档不该立刻重试。
        assert!(!is_due(now - 60_000, now, 30));
    }

    #[test]
    fn the_periodic_gate_lists_only_due_enabled_subscriptions() {
        let store = store();
        {
            let conn = store.conn();
            for id in ["sub_due", "sub_off", "sub_fresh"] {
                subs::insert(
                    &conn,
                    &subs::NewSubscription {
                        id,
                        name: id,
                        url_ref: &subs::url_ref(id),
                    },
                )
                .unwrap();
            }
        }
        set_enabled(&store, "sub_off", false).unwrap();
        {
            let conn = store.conn();
            // 一分钟前刚成功检查过：30 分钟档还没到期。
            subs::record_success(&conn, "sub_fresh", subs::RESULT_UNCHANGED, None, None, 1_000)
                .unwrap();
        }

        let now = 1_000 + 60_000;
        assert_eq!(
            due_subscription_ids(&store, now, 30),
            vec!["sub_due".to_string()],
            "停用的、未到期的都跳过；从未尝试的到期"
        );
        assert!(
            due_subscription_ids(&store, now, 0).is_empty(),
            "0 档永不自动刷新"
        );
    }

    #[test]
    fn the_periodic_gate_skips_a_disabled_subscription() {
        let store = store();
        {
            let conn = store.conn();
            subs::insert(
                &conn,
                &subs::NewSubscription {
                    id: "sub_a",
                    name: "A",
                    url_ref: &subs::url_ref("sub_a"),
                },
            )
            .unwrap();
        }
        assert!(is_enabled(&store, "sub_a").unwrap());
        set_enabled(&store, "sub_a", false).unwrap();
        assert!(!is_enabled(&store, "sub_a").unwrap());
        assert!(!is_enabled(&store, "sub_missing").unwrap());
    }
}
