//! 公开免费节点（`community`）：用户明示同意后，从固定的第三方公开列表整组导入并定时刷新。
//!
//! 契约：`docs/contracts/commands.md` §7.38、`docs/contracts/events.md` §4.10、
//! 设计：`docs/design/free-node-sources.md` §5.3–§5.5。
//!
//! 与种子（`seed`）的差别只有三点：
//! 1. 没有试用闸门；前提是用户同意（`community_nodes_consent = "1"`）。
//! 2. 去重键不含名称、含密码哈希：列表整批改名是常态，改名不该换 id。
//! 3. 同意撤销即整组清空，没有「用户移除过的节点」排除表。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::nodes::ParsedNode;
use crate::public_http::{self, PublicResponse};
use crate::store::error::{StoreError, StoreResult};
use crate::store::{configs, db::iso_from_ms, settings, Store};

/// 唯一来源。站点每 6 小时重建一次内容，靠 ETag / 内容哈希避免无谓写库。
pub const COMMUNITY_URL: &str = "https://radarhub.top/sing-box.json";
/// 同意状态；`"1"` = 已同意。缺失或其它值一律视为未同意。
pub const CONSENT_KEY: &str = "community_nodes_consent";
/// 缓存元数据（一条 JSON）：`{ etag, checked_at, node_count, content_sha256 }`。
///
/// `lib.rs` 的刷新调度也要读它判到期，键只在这里定义一处。
pub(crate) const CACHE_SETTINGS_KEY: &str = "community_nodes_cache";
const MAX_BYTES: usize = 1024 * 1024;
/// `sync_nodes` 的内部哨兵：刷新途中用户撤销了同意，本次内容必须丢弃。
const CONSENT_REVOKED: &str = "consent_revoked";

/// 同一时刻只允许一个刷新请求在飞，避免并发写坏节点集合与缓存。
///
/// 只保护**生产路径**（[`refresh`]）。测试路径由 `tests::TEST_LOCK`（std 锁）
/// 串行，不跨 runtime 抢这把 tokio 锁——多个 `#[tokio::test]` 各有独立 runtime，
/// tokio 锁的等待者会丢唤醒，表现为整组用例挂起。
static REFRESH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 拉取结局；形状与 `seed::RefreshOutcome` 对齐，UI 可以走同一套渲染分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Updated {
        node_count: i64,
        added: i64,
        removed: i64,
        removed_node_name: Option<String>,
        replacement_node_name: Option<String>,
        /// 本次新增的节点 id：刷新后重建运行配置时，回滚要把它们排除掉。
        added_ids: Vec<String>,
    },
    /// 304 或内容哈希未变。
    Unchanged {
        node_count: i64,
    },
    /// 拉取或解析失败；旧集合原样保留。
    Offline {
        cached: bool,
        error: String,
        reason: crate::seed::OfflineReason,
    },
    /// 用户还没点「已知晓」：没有联网，也没有改动任何东西。
    NotConsented,
    /// 已有刷新在跑：不排队等锁，调用方按「正在同步」处理。
    Busy,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CacheMeta {
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    checked_at: i64,
    #[serde(default)]
    node_count: i64,
    #[serde(default)]
    content_sha256: Option<String>,
}

pub fn consent(conn: &rusqlite::Connection) -> bool {
    settings::get(conn, CONSENT_KEY)
        .ok()
        .flatten()
        .as_deref()
        .map(str::trim)
        == Some("1")
}

pub fn set_consent(conn: &rusqlite::Connection, consented: bool) -> StoreResult<()> {
    settings::set(conn, CONSENT_KEY, if consented { "1" } else { "0" })
}

/// 社区节点的去重键：`sha256(server \x1f port \x1f method \x1f password)`。
///
/// 不含名称：公开列表每次整批改名，带名称会让整组节点天天换 id。
/// 密码只参与哈希，键里不出现明文。
pub fn source_key(server: &str, port: u16, method: &str, password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{server}\x1f{port}\x1f{method}\x1f{password}").as_bytes());
    hex::encode(hasher.finalize())
}

fn content_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// 上次成功检查时间（Unix 毫秒）：0 = 没有记录。统一刷新编排用它判到期。
pub(crate) fn last_checked_at(conn: &rusqlite::Connection) -> i64 {
    load_meta(conn).checked_at
}

fn load_meta(conn: &rusqlite::Connection) -> CacheMeta {
    settings::get(conn, CACHE_SETTINGS_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_meta(conn: &rusqlite::Connection, meta: &CacheMeta) -> StoreResult<()> {
    let text = serde_json::to_string(meta)
        .map_err(|error| StoreError::Invalid(format!("缓存元数据不是合法 JSON：{error}")))?;
    settings::set(conn, CACHE_SETTINGS_KEY, &text)
}

/// 本地是否还有可用的收集结果：有行、且**每一条**密码都还能取到。
///
/// 只抽查第一条会在部分密钥丢失时误判成「有缓存」，带 ETag 拿到 304，
/// 缺的那几条密码就永远不重写。逐条检查的成本与刷新频率相比可以接受。
fn cached_available(store: &Store) -> bool {
    let references: Vec<String> = {
        let conn = store.conn();
        match configs::list_nodes_by_source(&conn, configs::SOURCE_COMMUNITY) {
            Ok(rows) => rows.into_iter().map(|node| node.password_ref).collect(),
            Err(error) => {
                log::warn!("读取公开节点失败，按没有缓存处理：{error}");
                return false;
            }
        }
    };
    if references.is_empty() {
        return false;
    }
    references
        .iter()
        .all(|reference| matches!(crate::secrets::get_secret(reference), Ok(Some(_))))
}

/// 拉取并整组替换。前提：用户已同意。由调度器决定调用节奏，这里不做时间门槛。
///
/// 单类命令与测试**排队等锁**；只有聚合入口（[`refresh_try`]）会撞锁回 `Busy`。
pub async fn refresh(store: &Store) -> Outcome {
    let _guard = REFRESH_LOCK.lock().await;
    refresh_with_public(store).await
}

/// 聚合入口用：撞上已有刷新立刻回 [`Outcome::Busy`]，不排队。
pub(crate) async fn refresh_try(store: &Store) -> Outcome {
    let Ok(_guard) = REFRESH_LOCK.try_lock() else {
        return Outcome::Busy;
    };
    refresh_with_public(store).await
}

async fn refresh_with_public(store: &Store) -> Outcome {
    refresh_locked(store, |etag| async move {
        match public_http::get(COMMUNITY_URL, etag.as_deref(), MAX_BYTES).await {
            Ok(response) => Ok(response),
            Err(error) => Err(error),
        }
    })
    .await
}

/// 测试入口：占住刷新锁，验证单类 `refresh` 会排队、`refresh_try` 会立刻回 `Busy`。
#[cfg(test)]
pub(crate) async fn lock_refresh_for_test() -> tokio::sync::MutexGuard<'static, ()> {
    REFRESH_LOCK.lock().await
}

/// 测试入口：把「发请求」抽出来，其余逻辑与 [`refresh`] 完全一致。
/// **不加 `REFRESH_LOCK`**：测试已由 `TEST_LOCK` 串行，而每个测试的 runtime 互相独立，
/// 跨 runtime 抢 tokio 锁会丢唤醒（见 `REFRESH_LOCK` 的注释）。
#[cfg(test)]
async fn refresh_with<F, Fut>(store: &Store, fetch: F) -> Outcome
where
    F: Fn(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<PublicResponse, String>>,
{
    refresh_locked(store, fetch).await
}

/// 刷新实现本体：调用方负责串行化。
async fn refresh_locked<F, Fut>(store: &Store, fetch: F) -> Outcome
where
    F: Fn(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<PublicResponse, String>>,
{
    if !consent(&store.conn()) {
        return Outcome::NotConsented;
    }

    let meta = {
        let conn = store.conn();
        load_meta(&conn)
    };
    let cached = cached_available(store);
    // ETag 只在本地内容确实可用时才发；否则 304 会把「行在、密码丢了」永远留住。
    let mut response = match fetch(meta.etag.clone().filter(|_| cached)).await {
        Ok(response) => response,
        Err(error) => {
            log::warn!("公开节点拉取失败，保留现有集合：{error}");
            return Outcome::Offline {
                cached,
                error,
                reason: crate::seed::OfflineReason::Offline,
            };
        }
    };

    if response.status == 304 && !cached {
        log::warn!("公开节点元数据在但本地集合不可用，强制重拉一次");
        response = match fetch(None).await {
            Ok(response) => response,
            Err(error) => {
                return Outcome::Offline {
                    cached: false,
                    error,
                    reason: crate::seed::OfflineReason::Offline,
                };
            }
        };
    }

    if response.status == 304 {
        let now = crate::store::now_ms();
        {
            let conn = store.conn();
            let mut touched = meta.clone();
            touched.checked_at = now;
            if let Err(error) = save_meta(&conn, &touched) {
                log::warn!("公开节点缓存时间写入失败：{error}");
            }
        }
        log::debug!(
            "公开节点刷新：state=unchanged source=304 node_count={}",
            meta.node_count
        );
        return Outcome::Unchanged {
            node_count: meta.node_count,
        };
    }

    let hash = content_sha256(&response.body);
    let body = String::from_utf8_lossy(&response.body).into_owned();
    let subscription = match crate::nodes::parse_subscription(&body) {
        Ok(subscription) => subscription,
        Err(error) => {
            log::warn!("公开节点内容不可用，保留现有集合：{error}");
            return Outcome::Offline {
                cached,
                error: error.to_string(),
                reason: crate::seed::OfflineReason::InvalidContent,
            };
        }
    };
    let node_count = subscription.nodes.len() as i64;
    // 跳过汇总只记原因与数量：不含名称、地址或任何凭据。
    let mut skip_counts: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for skip in &subscription.skipped {
        *skip_counts.entry(skip.reason.as_str()).or_insert(0) += 1;
    }
    let skip_summary = skip_counts
        .iter()
        .map(|(reason, count)| format!("{reason}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    log::info!(
        "公开节点解析完成：nodes={node_count} skipped={} {skip_summary}",
        subscription.skipped.len()
    );

    if meta.content_sha256.as_deref() == Some(hash.as_str()) && cached {
        let now = crate::store::now_ms();
        {
            let conn = store.conn();
            let mut touched = meta.clone();
            touched.checked_at = now;
            touched.node_count = node_count;
            if let Err(error) = save_meta(&conn, &touched) {
                log::warn!("公开节点缓存时间写入失败：{error}");
            }
        }
        log::debug!("公开节点刷新：state=unchanged source=hash node_count={node_count}");
        return Outcome::Unchanged { node_count };
    }

    let sync = match sync_nodes(store, &subscription.nodes, !cached) {
        Ok(sync) => sync,
        Err(error) if error == CONSENT_REVOKED => {
            log::info!("刷新期间用户撤销了同意，本次内容不落库");
            return Outcome::NotConsented;
        }
        Err(error) => {
            log::warn!("公开节点写入失败，整批回滚：{error}");
            return Outcome::Offline {
                cached,
                error: format!("保存公开节点失败：{error}"),
                reason: crate::seed::OfflineReason::LocalWrite,
            };
        }
    };
    let changed_ids = sync.changed_ids.clone();

    {
        let conn = store.conn();
        let meta = CacheMeta {
            etag: response.etag.clone(),
            checked_at: crate::store::now_ms(),
            node_count,
            content_sha256: Some(hash),
        };
        if let Err(error) = save_meta(&conn, &meta) {
            log::warn!("公开节点缓存元数据写入失败：{error}");
        }
    }

    for config_id in &sync.updated_configs {
        crate::seed::emit_config_updated(store, config_id);
    }
    // 无条件发：改名不会进 `changed`，但名称已经变了，前端要靠这条事件重载列表。
    // 内容没变的两条早退分支（304 / 哈希相同）在更早处返回，不会走到这里。
    crate::seed::emit_node_list_changed(store, "community_refreshed", None, &changed_ids);
    log::info!("公开免费节点已更新：{node_count} 个");

    Outcome::Updated {
        node_count,
        added: sync.added,
        removed: sync.removed,
        removed_node_name: sync.removed_node_name,
        replacement_node_name: sync.replacement_node_name,
        added_ids: sync.added_ids,
    }
}

struct Sync {
    added: i64,
    removed: i64,
    added_ids: Vec<String>,
    changed_ids: Vec<String>,
    removed_node_name: Option<String>,
    replacement_node_name: Option<String>,
    updated_configs: Vec<String>,
}

/// `rewrite_existing`：本地凭据不全（`cached` 为假）时连已存在节点的密文也重写一遍；
/// 正常刷新只给新增节点写，避免每次刷新多写几百条。
fn sync_nodes(
    store: &Store,
    parsed: &[ParsedNode],
    rewrite_existing: bool,
) -> Result<Sync, String> {
    let conn = store.conn();
    let existing = configs::list_nodes_by_source(&conn, configs::SOURCE_COMMUNITY)
        .map_err(|error| error.to_string())?;
    // 全局单配置 + 全局节点池：公开节点只落在唯一那套配置上，
    // 不新建配置、不切换 active、不改名称 / 连接方式。
    let (global, _) = configs::ensure_global(&conn).map_err(|error| error.to_string())?;
    let targets = vec![global.id.clone()];

    let existing_names: HashMap<String, String> = existing
        .iter()
        .map(|node| (node.id.clone(), node.name.clone()))
        .collect();
    let existing_by_id: HashMap<String, configs::Node> = existing
        .into_iter()
        .map(|node| (node.id.clone(), node))
        .collect();

    let previous_current =
        previous_current(&conn, &targets).map_err(|error| error.to_string())?;
    let active_id = configs::active(&conn)
        .ok()
        .flatten()
        .map(|config| config.id);

    // 凭据先于事务落盘。节点行只记 `password_ref`，不要求密文在写入时就存在；
    // 事务失败时必须能清理本次**新增**的条目，否则会留下没有引用的孤儿密钥。
    // 已存在的 id 正常刷新跳过密文（键含密码，内容必然相同）；只有本地凭据不全时
    // （`rewrite_existing`）才重写，且失败清理只针对本次新增的条目。
    let mut new_refs: Vec<String> = Vec::new();
    let mut keys = HashSet::new();
    for node in parsed {
        let key = source_key(&node.server, node.port, &node.method, &node.password);
        if !keys.insert(key.clone()) {
            continue;
        }
        let id = crate::nodes::node_id(configs::SOURCE_COMMUNITY, &key);
        let known = existing_by_id.contains_key(&id);
        if known && !rewrite_existing {
            continue;
        }
        let reference = crate::nodes::password_ref(&id);
        if let Err(error) = crate::secrets::set_secret(&reference, &node.password) {
            delete_secrets(&new_refs);
            return Err(format!("保存公开节点凭据失败：{error}"));
        }
        if !known {
            new_refs.push(reference);
        }
    }

    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(error) => {
            delete_secrets(&new_refs);
            return Err(error.to_string());
        }
    };

    let applied = (|| -> Result<Applied, String> {
        let mut added = 0i64;
        let mut added_ids = Vec::new();
        let mut changed = Vec::new();
        let mut keep = HashSet::new();
        for node in parsed {
            let key = source_key(&node.server, node.port, &node.method, &node.password);
            if !keep.insert(key.clone()) {
                continue;
            }
            let id = crate::nodes::node_id(configs::SOURCE_COMMUNITY, &key);
            let reference = crate::nodes::password_ref(&id);
            configs::upsert_node(
                &tx,
                &configs::NewNode {
                    id: &id,
                    name: &node.name,
                    server: &node.server,
                    port: node.port,
                    method: &node.method,
                    password_ref: &reference,
                    source: configs::SOURCE_COMMUNITY,
                    source_key: &key,
                },
            )
            .map_err(|error| error.to_string())?;
            for config_id in &targets {
                configs::attach_node(&tx, config_id, &id).map_err(|error| error.to_string())?;
            }
            // 名称跟随列表更新，但**改名不算节点集合变化**：`changed` 只喂
            // `node-list-changed.changed_node_ids`，前端拿它判「正在用的节点没了」，
            // 整批改名推进去会误报「配置已变更」。
            if !existing_by_id.contains_key(&id) {
                added += 1;
                added_ids.push(id.clone());
                changed.push(id.clone());
            }
        }

        let mut removed = 0i64;
        let mut removed_refs = Vec::new();
        for row in existing_by_id.values() {
            if keep.contains(&row.source_key) {
                continue;
            }
            configs::delete_node(&tx, &row.id).map_err(|error| error.to_string())?;
            removed_refs.push(row.password_ref.clone());
            removed += 1;
            changed.push(row.id.clone());
        }

        let (removed_node_name, replacement_node_name, updated_configs) = reconcile_current(
            &tx,
            &targets,
            &previous_current,
            &existing_names,
            active_id.as_ref(),
        )
        .map_err(|error| error.to_string())?;

        Ok(Applied {
            added,
            removed,
            added_ids,
            changed,
            removed_refs,
            removed_node_name,
            replacement_node_name,
            updated_configs,
        })
    })();

    let applied = match applied {
        Ok(applied) => applied,
        Err(error) => {
            drop(tx);
            delete_secrets(&new_refs);
            return Err(error);
        }
    };

    // 刷新期间用户撤销了同意：不能在撤销之后把节点写回去。事务在这里 drop 即回滚。
    if !consent(&tx) {
        drop(tx);
        delete_secrets(&new_refs);
        return Err(CONSENT_REVOKED.to_string());
    }

    if let Err(error) = tx.commit() {
        // 提交失败：节点行没写进去，本次新增的密文同样不能留。
        log::warn!("公开节点写入提交失败，整批回滚：{error}");
        delete_secrets(&new_refs);
        return Err(error.to_string());
    }
    drop(conn);

    // 提交成功后才删下架节点的凭据：失败只留下没有引用的孤儿密钥，不会出现
    // 「节点还在、密码没了」。
    delete_secrets(&applied.removed_refs);

    Ok(Sync {
        added: applied.added,
        removed: applied.removed,
        added_ids: applied.added_ids,
        changed_ids: applied.changed,
        removed_node_name: applied.removed_node_name,
        replacement_node_name: applied.replacement_node_name,
        updated_configs: applied.updated_configs,
    })
}

struct Applied {
    added: i64,
    removed: i64,
    added_ids: Vec<String>,
    changed: Vec<String>,
    removed_refs: Vec<String>,
    removed_node_name: Option<String>,
    replacement_node_name: Option<String>,
    updated_configs: Vec<String>,
}

/// 只删凭据，失败只记日志：孤儿密钥没有引用、不可用。引用名不是凭据。
fn delete_secrets(refs: &[String]) {
    for reference in refs {
        if let Err(error) = crate::secrets::delete_secret(reference) {
            log::warn!("删除节点凭据失败 ref={reference}：{error}");
        }
    }
}

fn previous_current(
    conn: &rusqlite::Connection,
    config_ids: &[String],
) -> StoreResult<HashMap<String, String>> {
    let mut map = HashMap::new();
    for config_id in config_ids {
        if let Some(node_id) = configs::get(conn, config_id)?.and_then(|config| config.current_node_id)
        {
            map.insert(config_id.clone(), node_id);
        }
    }
    Ok(map)
}

/// 当前节点被移除时回落到剩余列表第一个，并回报「原来的是谁、换成了谁」。
///
/// 订阅刷新 / 删除也复用它：回落顺序只有一套，不按来源挑。
pub(crate) fn reconcile_current(
    conn: &rusqlite::Connection,
    config_ids: &[String],
    previous: &HashMap<String, String>,
    previous_names: &HashMap<String, String>,
    active_id: Option<&String>,
) -> StoreResult<(Option<String>, Option<String>, Vec<String>)> {
    let mut ordered = config_ids.to_vec();
    if let Some(active) = active_id {
        ordered.sort_by_key(|id| id != active);
    }
    let (mut removed_name, mut replacement_name) = (None, None);
    let mut updated = Vec::new();
    for config_id in &ordered {
        let nodes = configs::list_nodes(conn, config_id)?;
        let Some(current) = previous.get(config_id).cloned() else {
            continue;
        };
        if nodes.iter().any(|node| node.id == current) {
            continue;
        }
        let replacement = nodes.first().cloned();
        configs::update(
            conn,
            config_id,
            &configs::ConfigPatch {
                current_node_id: Some(replacement.as_ref().map(|node| node.id.clone())),
                ..Default::default()
            },
        )?;
        if removed_name.is_none() {
            removed_name = previous_names.get(&current).cloned();
            replacement_name = replacement.as_ref().map(|node| node.name.clone());
        }
        updated.push(config_id.clone());
    }
    Ok((removed_name, replacement_name, updated))
}

/// 撤销同意：删除全部公开节点、配置关联与凭据，清掉缓存，停止刷新。
///
/// 返回删除数量与被换掉的当前节点信息（与刷新共用一套回落规则）。
pub fn revoke(store: &Store) -> StoreResult<Value> {
    let conn = store.conn();
    let existing = configs::list_nodes_by_source(&conn, configs::SOURCE_COMMUNITY)?;
    if existing.is_empty() {
        set_consent(&conn, false)?;
        let _ = settings::delete(&conn, CACHE_SETTINGS_KEY);
        return Ok(json!({
            "removed": 0,
            "removed_node_name": Value::Null,
            "replacement_node_name": Value::Null,
        }));
    }
    // 同上：撤销也只动唯一那套配置，不新建、不切换 active。
    let (global, _) = configs::ensure_global(&conn)?;
    let targets = vec![global.id.clone()];
    let existing_names: HashMap<String, String> = existing
        .iter()
        .map(|node| (node.id.clone(), node.name.clone()))
        .collect();
    let previous = previous_current(&conn, &targets)?;
    let active_id = configs::active(&conn).ok().flatten().map(|config| config.id);

    let tx = conn.unchecked_transaction()?;
    let mut removed = 0i64;
    let mut removed_refs = Vec::new();
    for row in &existing {
        configs::delete_node(&tx, &row.id)?;
        removed_refs.push(row.password_ref.clone());
        removed += 1;
    }
    let (removed_name, replacement_name, updated_configs) =
        reconcile_current(&tx, &targets, &previous, &existing_names, active_id.as_ref())?;
    set_consent(&tx, false)?;
    settings::delete(&tx, CACHE_SETTINGS_KEY)?;
    tx.commit()?;
    drop(conn);

    // 提交成功后才删凭据：提交失败时节点行还在，密码不能先没。
    delete_secrets(&removed_refs);

    for config_id in &updated_configs {
        crate::seed::emit_config_updated(store, config_id);
    }
    let changed: Vec<String> = existing.iter().map(|node| node.id.clone()).collect();
    if !changed.is_empty() {
        crate::seed::emit_node_list_changed(store, "community_revoked", None, &changed);
    }
    log::info!("公开免费节点已关闭：删除 {removed} 个");

    Ok(json!({
        "removed": removed,
        "removed_node_name": removed_name,
        "replacement_node_name": replacement_name,
    }))
}

/// 刷新后是否要让运行配置重建一次：只有节点集合真的变了（新增或移除）才值得断连。
pub fn needs_runtime_rebuild(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Updated { added, removed, .. } if added + removed > 0)
}

/// 只读状态（不联网）：同意与否、节点数、最近一次成功检查时间。
pub fn status(store: &Store) -> Value {
    let conn = store.conn();
    let consented = consent(&conn);
    let node_count = configs::list_nodes_by_source(&conn, configs::SOURCE_COMMUNITY)
        .map(|nodes| nodes.len())
        .unwrap_or(0);
    let meta = load_meta(&conn);
    json!({
        "consented": consented,
        "node_count": node_count,
        "checked_at": if meta.checked_at > 0 { Some(iso_from_ms(meta.checked_at)) } else { None },
        "source": COMMUNITY_URL,
    })
}

/// 命令返回值：与 UI 约定的一层薄包装。
pub fn outcome_json(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Updated {
            node_count,
            added,
            removed,
            removed_node_name,
            replacement_node_name,
            ..
        } => json!({
            "state": "updated",
            "node_count": node_count,
            "added": added,
            "removed": removed,
            "removed_node_name": removed_node_name,
            "replacement_node_name": replacement_node_name,
        }),
        Outcome::Unchanged { node_count } => json!({
            "state": "unchanged",
            "node_count": node_count,
        }),
        Outcome::Offline {
            cached,
            error,
            reason,
        } => json!({
            "state": "offline",
            "cached": cached,
            "message": error,
            "reason": reason.as_str(),
        }),
        Outcome::NotConsented => json!({
            "state": "not_consented",
        }),
        // 命令层会先把 Busy 转成 CONFLICT；这里只保证穷尽。
        Outcome::Busy => json!({ "state": "busy" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::configs::SOURCE_COMMUNITY;
    use crate::test_support::install_test_secrets;

    /// secrets 是进程级共享的：并行跑会互相删掉同一批节点凭据，用例统一串行。
    ///
    /// 用 std Mutex 而不是 tokio Mutex：每个 `#[tokio::test]` 是独立 runtime，
    /// tokio 锁在持锁用例 panic 后，其它 runtime 等不到唤醒会永远卡住；
    /// std 锁在 current_thread runtime 下可以跨 await 持有，`into_inner`
    /// 又保证 panic 之后仍能继续拿到锁——失败一个不会拖死整组。
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 固定节点数据：`secrets` 是进程级、按 `node:<id>` 存，测试数据必须在进程内唯一，
    /// 否则并行跑同一份 crate 的其它测试进程会互相覆盖凭据。
    fn sample() -> String {
        json!({
            "outbounds": [
                {
                    "tag": "🇳🇱 Netherlands 01",
                    "server": "198.51.100.21",
                    "server_port": 8080,
                    "type": "shadowsocks",
                    "method": "chacha20-ietf-poly1305",
                    "password": "fixed-pass-a"
                },
                {
                    "tag": "🇳🇱 Netherlands 02",
                    "server": "198.51.100.22",
                    "server_port": 8080,
                    "type": "shadowsocks",
                    "method": "chacha20-ietf-poly1305",
                    "password": "fixed-pass-b"
                },
                { "type": "urltest", "tag": "auto", "outbounds": [] },
                { "type": "direct", "tag": "direct" },
                {
                    "tag": "🇫🇷 France 03",
                    "server": "198.51.100.23",
                    "server_port": 443,
                    "type": "vmess",
                    "uuid": "5c040f1d-45db-43bd-8d46-e4950e433735"
                }
            ]
        })
        .to_string()
    }

    fn response(body: &str) -> PublicResponse {
        PublicResponse {
            status: 200,
            etag: Some("\"v1\"".into()),
            body: body.as_bytes().to_vec(),
        }
    }

    /// 全局单配置由 `ensure_global` 惰性创建：测试也走同一条路径，不手工造配置。
    fn store_with_config() -> Store {
        install_test_secrets();
        let store = Store::open_in_memory().unwrap();
        {
            let conn = store.conn();
            configs::ensure_global(&conn).unwrap();
            set_consent(&conn, true).unwrap();
        }
        store
    }

    fn global_id(store: &Store) -> String {
        let conn = store.conn();
        configs::ensure_global(&conn).unwrap().0.id
    }

    /// 单配置不变式：行数、id、名称、接管方式与 active 状态。
    fn config_shape(store: &Store) -> (usize, String, String, String, usize) {
        let conn = store.conn();
        let rows = configs::list(&conn).unwrap();
        let active = rows.iter().filter(|config| config.is_active).count();
        let first = rows.first().expect("全局配置必须存在");
        (
            rows.len(),
            first.id.clone(),
            first.name.clone(),
            first.connection_mode.clone(),
            active,
        )
    }

    fn node_rows(store: &Store) -> Vec<configs::Node> {
        let conn = store.conn();
        configs::list_nodes_by_source(&conn, SOURCE_COMMUNITY).unwrap()
    }

    fn config_node_ids(store: &Store) -> Vec<String> {
        // 不能再调 global_id(store)：它自己会锁 conn，同线程重入 std Mutex 会死锁。
        let conn = store.conn();
        let global = configs::ensure_global(&conn).unwrap().0.id;
        configs::list_nodes(&conn, &global)
            .unwrap()
            .into_iter()
            .map(|node| node.id)
            .collect()
    }

    /// 只有节点集合真的变了才值得为一次断连重建运行配置。
    #[test]
    fn only_a_changed_node_set_needs_a_runtime_rebuild() {
        let updated = |added: i64, removed: i64| Outcome::Updated {
            node_count: 3,
            added,
            removed,
            removed_node_name: None,
            replacement_node_name: None,
            added_ids: Vec::new(),
        };
        assert!(needs_runtime_rebuild(&updated(2, 0)));
        assert!(needs_runtime_rebuild(&updated(0, 1)));
        assert!(!needs_runtime_rebuild(&updated(0, 0)));
        assert!(!needs_runtime_rebuild(&Outcome::Unchanged { node_count: 3 }));
        assert!(!needs_runtime_rebuild(&Outcome::NotConsented));
        assert!(!needs_runtime_rebuild(&Outcome::Busy));
        assert!(!needs_runtime_rebuild(&Outcome::Offline {
            cached: true,
            error: String::new(),
            reason: crate::seed::OfflineReason::Offline,
        }));
    }

    #[tokio::test]
    async fn refresh_without_consent_never_touches_the_network() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        install_test_secrets();
        let store = Store::open_in_memory().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        let outcome = refresh_with(&store, |_etag| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { Ok(response(&sample())) }
        })
        .await;
        assert_eq!(outcome, Outcome::NotConsented);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(node_rows(&store).is_empty());
    }

    #[tokio::test]
    async fn consent_then_refresh_imports_ss_and_skips_groups() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert!(matches!(
            outcome,
            Outcome::Updated { node_count: 2, added: 2, removed: 0, .. }
        ));
        let rows = node_rows(&store);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|node| node.source == SOURCE_COMMUNITY));
        // 新节点并入全局配置，界面才看得到。
        let bound = config_node_ids(&store);
        assert_eq!(bound.len(), 2);
        assert!(bound.iter().all(|id| rows.iter().any(|row| &row.id == id)));
    }

    #[tokio::test]
    async fn refresh_and_revoke_keep_the_single_global_config() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        let before = config_shape(&store);
        assert_eq!(before.0, 1, "初始只有一套配置");
        assert_eq!(before.4, 1, "唯一配置必须是 active");

        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert_eq!(config_shape(&store), before, "刷新不得新建 / 切换 / 改名配置");

        revoke(&store).unwrap();
        assert_eq!(config_shape(&store), before, "撤销不得新建 / 切换 / 改名配置");
    }

    #[tokio::test]
    async fn a_partially_lost_secret_forces_a_rewrite() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let rows = node_rows(&store);
        let missing = rows
            .iter()
            .find(|node| node.name == "🇳🇱 Netherlands 02")
            .expect("样例里应有 Netherlands 02")
            .password_ref
            .clone();
        crate::secrets::delete_secret(&missing).unwrap();

        let outcome = refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        // 任何一条密钥丢了都算「本地不可用」：不带 ETag 重拉并重写全部凭据。
        assert!(matches!(
            outcome,
            Outcome::Updated {
                added: 0,
                removed: 0,
                ..
            }
        ));
        assert!(
            matches!(crate::secrets::get_secret(&missing), Ok(Some(_))),
            "丢失的凭据必须被补写"
        );
    }

    #[tokio::test]
    async fn a_second_identical_fetch_is_unchanged() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let before: Vec<String> = node_rows(&store).into_iter().map(|node| node.id).collect();
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert!(matches!(outcome, Outcome::Unchanged { node_count: 2 }));
        let after: Vec<String> = node_rows(&store).into_iter().map(|node| node.id).collect();
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn a_renamed_node_keeps_its_id_and_takes_the_new_name() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let before = node_rows(&store);
        // created_at 可能相同，列表顺序不保证：按名字找到目标节点，不依赖下标。
        let target_id = before
            .iter()
            .find(|node| node.name == "🇳🇱 Netherlands 01")
            .expect("样例里应有 Netherlands 01")
            .id
            .clone();
        let renamed = sample().replace("Netherlands 01", "荷兰 01");
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&renamed)) }).await;
        assert!(matches!(
            outcome,
            Outcome::Updated { added: 0, removed: 0, .. }
        ));
        let after = node_rows(&store);
        assert_eq!(after.len(), before.len());
        let renamed_row = after
            .iter()
            .find(|node| node.id == target_id)
            .expect("改名不应换 id");
        assert_eq!(renamed_row.name, "🇳🇱 荷兰 01");

        // 事件没有可注入的捕获钩子：这里断言喂给事件的那份 changed_node_ids 为空；
        // 上面的 refresh_with 已覆盖「只改名也返回 Updated、库里名称已更新」，
        // 事件在写入成功后无条件发出（空数组也发），前端据此重载列表。
        let parsed = crate::nodes::parse_subscription(&renamed).unwrap();
        let sync = sync_nodes(&store, &parsed.nodes, false).unwrap();
        assert!(sync.changed_ids.is_empty(), "改名不应出现在 changed_node_ids");
        assert_eq!(sync.added, 0);
        assert_eq!(sync.removed, 0);
    }

    #[tokio::test]
    async fn same_address_with_different_passwords_keeps_both() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        let body = json!({
            "outbounds": [
                {
                    "tag": "🇦🇱 Albania 01",
                    "server": "198.51.100.31",
                    "server_port": 43558,
                    "type": "shadowsocks",
                    "method": "chacha20-ietf-poly1305",
                    "password": "albania-pass-a"
                },
                {
                    "tag": "🇦🇱 Albania 02",
                    "server": "198.51.100.31",
                    "server_port": 43558,
                    "type": "shadowsocks",
                    "method": "chacha20-ietf-poly1305",
                    "password": "albania-pass-b"
                }
            ]
        })
        .to_string();
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&body)) }).await;
        assert!(matches!(
            outcome,
            Outcome::Updated { node_count: 2, added: 2, .. }
        ));
        assert_eq!(node_rows(&store).len(), 2);
    }

    #[tokio::test]
    async fn a_removed_current_node_falls_back_and_reports_it() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let rows = node_rows(&store);
        // 顺序不保证：按名字选被移除的节点与幸存者，不依赖下标。
        let removed = rows
            .iter()
            .find(|node| node.name == "🇳🇱 Netherlands 01")
            .expect("样例里应有 Netherlands 01")
            .clone();
        let survivor = rows
            .iter()
            .find(|node| node.id != removed.id)
            .expect("样例里应还有一条节点")
            .clone();
        let config_id = global_id(&store);
        {
            let conn = store.conn();
            configs::update(
                &conn,
                &config_id,
                &configs::ConfigPatch {
                    current_node_id: Some(Some(removed.id.clone())),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let only_second = json!({
            "outbounds": [{
                "tag": "🇳🇱 Netherlands 02",
                "server": "198.51.100.22",
                "server_port": 8080,
                "type": "shadowsocks",
                "method": "chacha20-ietf-poly1305",
                "password": "fixed-pass-b"
            }]
        })
        .to_string();
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&only_second)) }).await;
        match outcome {
            Outcome::Updated {
                removed: 1,
                removed_node_name: Some(name),
                replacement_node_name: Some(replacement),
                ..
            } => {
                assert_eq!(name, removed.name);
                assert_eq!(replacement, "🇳🇱 Netherlands 02");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        let conn = store.conn();
        let current = configs::get(&conn, &config_id)
            .unwrap()
            .unwrap()
            .current_node_id;
        assert_eq!(current.as_deref(), Some(survivor.id.as_str()));
    }

    #[tokio::test]
    async fn a_failed_fetch_keeps_the_previous_set() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let outcome = refresh_with(&store, |_etag| async { Err("offline".to_string()) }).await;
        assert!(matches!(
            outcome,
            Outcome::Offline {
                cached: true,
                reason: crate::seed::OfflineReason::Offline,
                ..
            }
        ));
        assert_eq!(node_rows(&store).len(), 2);
    }

    #[tokio::test]
    async fn a_revocation_during_the_fetch_discards_the_response() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        let outcome = refresh_with(&store, |_etag| async {
            {
                let conn = store.conn();
                set_consent(&conn, false).unwrap();
            }
            Ok(response(&sample()))
        })
        .await;
        assert_eq!(outcome, Outcome::NotConsented);
        assert!(node_rows(&store).is_empty());
    }

    #[tokio::test]
    async fn a_304_does_not_touch_the_node_table() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let before: Vec<(String, i64)> = node_rows(&store)
            .into_iter()
            .map(|node| (node.id, node.updated_at))
            .collect();

        let seen = std::sync::Arc::new(std::sync::Mutex::new(None::<Option<String>>));
        let seen_in = seen.clone();
        let outcome = refresh_with(&store, move |etag| {
            *seen_in.lock().unwrap() = Some(etag);
            async {
                Ok(PublicResponse {
                    status: 304,
                    etag: None,
                    body: Vec::new(),
                })
            }
        })
        .await;

        assert!(matches!(outcome, Outcome::Unchanged { node_count: 2 }));
        assert_eq!(
            seen.lock().unwrap().clone(),
            Some(Some("\"v1\"".to_string())),
            "304 请求必须带上本地 ETag"
        );
        let after: Vec<(String, i64)> = node_rows(&store)
            .into_iter()
            .map(|node| (node.id, node.updated_at))
            .collect();
        assert_eq!(before, after, "304 不得改写节点行");
    }

    #[tokio::test]
    async fn a_failed_refresh_removes_the_secrets_it_wrote() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        let key = source_key("198.51.100.21", 8080, "chacha20-ietf-poly1305", "fixed-pass-a");
        let id = crate::nodes::node_id(configs::SOURCE_COMMUNITY, &key);
        let reference = crate::nodes::password_ref(&id);
        // 进程级 secrets 可能带着上一个用例写过的同键值：先清掉，断言才有意义。
        let _ = crate::secrets::delete_secret(&reference);
        {
            let conn = store.conn();
            conn.execute_batch(
                "CREATE TRIGGER block_node_insert BEFORE INSERT ON nodes
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        }

        let outcome = refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert!(matches!(
            outcome,
            Outcome::Offline {
                reason: crate::seed::OfflineReason::LocalWrite,
                ..
            }
        ));
        assert!(node_rows(&store).is_empty());
        assert!(
            matches!(crate::secrets::get_secret(&reference), Ok(None)),
            "事务失败后本次写入的凭据必须被清理"
        );
    }

    #[tokio::test]
    async fn a_failed_revoke_keeps_the_secrets() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let rows = node_rows(&store);
        {
            let conn = store.conn();
            conn.execute_batch(
                "CREATE TRIGGER block_node_delete BEFORE DELETE ON nodes
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        }

        assert!(revoke(&store).is_err(), "事务失败必须整体失败");
        assert_eq!(node_rows(&store).len(), rows.len(), "节点行应保持原样");
        for row in &rows {
            assert!(
                matches!(crate::secrets::get_secret(&row.password_ref), Ok(Some(_))),
                "提交失败前不能先删凭据"
            );
        }
    }

    #[tokio::test]
    async fn revoke_removes_the_node_secrets() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        let refs: Vec<String> = node_rows(&store)
            .into_iter()
            .map(|node| node.password_ref)
            .collect();
        assert_eq!(refs.len(), 2);

        revoke(&store).unwrap();
        for reference in &refs {
            assert!(
                matches!(crate::secrets::get_secret(reference), Ok(None)),
                "撤销提交后应删除对应凭据"
            );
        }
    }

    #[tokio::test]
    async fn revoke_clears_nodes_bindings_consent_and_cache() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert_eq!(node_rows(&store).len(), 2);

        let result = revoke(&store).unwrap();
        assert_eq!(result["removed"], 2);
        assert!(node_rows(&store).is_empty());
        assert!(config_node_ids(&store).is_empty());
        let conn = store.conn();
        assert!(!consent(&conn));
        assert!(settings::get(&conn, CACHE_SETTINGS_KEY).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_revoked_store_does_not_refresh_until_consent_returns() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let store = store_with_config();
        refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        revoke(&store).unwrap();
        let outcome = refresh_with(&store, |_etag| async { Ok(response(&sample())) }).await;
        assert_eq!(outcome, Outcome::NotConsented);
        assert!(node_rows(&store).is_empty());
    }
}
