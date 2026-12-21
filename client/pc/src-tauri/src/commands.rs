//! Tauri 命令层（技术设计 §7）。
//!
//! 命令名与返回形状按 §7；每个命令只负责取 `AppState`、发事件，真正的逻辑在
//! 同一文件里的普通函数中，便于脱离 Tauri 测试。
//!
//! **返回值里永远不出现完整 URL 或令牌**：订阅来源只带主机名。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rand::Rng;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};

use crate::assemble::{self, ConnectParams};
use crate::connection::{config_node_tags, ConnectionSnapshot, ConnectionState};
use crate::error::{AppError, AppResult};
use crate::fetch::{self, FetchOutcome, MAX_BODY_BYTES};
use crate::kernel_check::{self, KernelCheck as KernelOutcome};
use crate::models::{
    KernelCheck, NodeBrief, Profile, ProfileDetail, ProfileSource, SyncState,
};
use crate::secrets::SecretStore;
use crate::state::AppState;
use crate::store::{self, Store};
use crate::subscription_url::SubscriptionUrl;

pub const EVENT_PROFILES_CHANGED: &str = "profiles-changed";
pub const EVENT_SYNC_CHANGED: &str = "sync-changed";

/// 本地文件导入的大小上限：与订阅正文同一口径。
const MAX_FILE_BYTES: u64 = MAX_BODY_BYTES as u64;
const MAX_NAME_CHARS: usize = 60;
/// 同步错误进界面时截断：内核输出可能几百行，界面上放不下。
const MAX_SYNC_ERROR_CHARS: usize = 200;
/// 订阅导入的默认配置名。订阅只认 Veyl 自己的链接，用产品名即可，导入后仍可改名。
const SUBSCRIPTION_PROFILE_NAME: &str = "Veyl";

// ---------------------------------------------------------------------------
// 纯逻辑
// ---------------------------------------------------------------------------

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn preview_params() -> ConnectParams {
    let mut rng = rand::thread_rng();
    let port: u16 = rng.gen_range(15_000..25_000);
    let secret: String = (0..32)
        .map(|_| format!("{:x}", rng.gen_range(0..16u8)))
        .collect();
    ConnectParams {
        clash_port: port,
        clash_secret: secret,
        mode: crate::models::ConnectMode::Tun,
        scope: crate::models::TrafficScope::Smart,
        mixed_port: None,
    }
}

fn source_label(profile: &Profile) -> String {
    match &profile.source {
        ProfileSource::Subscription { host } => host.clone(),
        ProfileSource::File { path, name } => {
            if !name.is_empty() {
                return name.clone();
            }
            Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "本地文件".to_string())
        }
    }
}

fn validate_name(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("名称不能为空").with_hint("换一个名字再保存。"));
    }
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::invalid(format!("名称最多 {MAX_NAME_CHARS} 个字符"))
            .with_hint("缩短一点再保存。"));
    }
    Ok(trimmed.to_string())
}

/// 导入来源的内容指纹。用于判断「这个文件已经导入过」，不参与任何校验。
fn content_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 订阅的指纹口径：主机 + 令牌。
///
/// 不拿链接原文去哈希：同一个订阅，结尾多个斜杠、写成 http 而不是 https，
/// 都会让原文不同，但那是同一份。换一个令牌或换一台主机才算另一份。
fn subscription_fingerprint(url: &SubscriptionUrl) -> String {
    content_hash(&format!("{}:{}", url.host(), url.token()))
}

struct Prepared {
    raw: serde_json::Value,
    nodes: Vec<NodeBrief>,
    kernel: KernelCheck,
    /// 装配后的运行时配置；零节点时是 `None`，调用方要顺手删掉旧预览。
    runtime: Option<serde_json::Value>,
}

/// 解析 → 结构校验 → 装配 → 内核校验。
///
/// **全程不碰正式路径**：内核校验写在 `staging/` 的临时文件上，校验完就删。
/// 是否落盘由调用方在拿到结果之后决定——这样任何一步失败都不会留下一个
/// 含节点凭据的孤儿 `runtime.json`，也不会毁掉上一次可用的预览。
async fn prepare(state: &AppState, raw_text: &str) -> AppResult<Prepared> {
    let raw = assemble::parse(raw_text)?;
    assemble::validate_structure(&raw)?;
    let nodes = assemble::nodes_of(&raw);

    if nodes.is_empty() {
        return Ok(Prepared {
            raw,
            nodes,
            kernel: KernelCheck::Unavailable,
            runtime: None,
        });
    }

    let assembled = assemble::assemble(&raw, &preview_params())?;
    let staging_dir = state.data_dir.join(crate::state::STAGING_DIR);
    crate::fsutil::ensure_private_dir(&staging_dir)?;
    let staging = staging_dir.join(format!("{}.json", store::new_id()));
    crate::fsutil::write_json(&staging, &assembled.runtime)?;
    let outcome = kernel_check::check(&state.sing_box, &state.data_dir, &staging).await;
    let _ = crate::fsutil::remove_file_if_exists(&staging);

    if let KernelOutcome::Failed(message) = &outcome {
        return Err(AppError::new("KERNEL_CHECK_FAILED", "内核不认这份配置")
            .with_reason(message.clone())
            .with_hint("重新导入一次；反复出现就回主客户端重新导出配置。"));
    }

    let kernel = match outcome {
        KernelOutcome::Passed => KernelCheck::Passed,
        _ => KernelCheck::Unavailable,
    };

    Ok(Prepared {
        raw,
        nodes,
        kernel,
        runtime: Some(assembled.runtime),
    })
}

fn commit(
    store: &Store,
    id: &str,
    prepared: &Prepared,
    name: String,
    source: ProfileSource,
    sync_state: SyncState,
    synced_at: Option<i64>,
    sync_error: Option<String>,
) -> AppResult<Profile> {
    let raw_text = serde_json::to_string(&prepared.raw)
        .map_err(|error| AppError::internal(format!("保存配置失败：{error}")))?;
    store.write_raw(id, &raw_text)?;
    // 零节点要显式删掉预览：留着上一次的 runtime.json 与「0 个节点」自相矛盾。
    match &prepared.runtime {
        Some(runtime) => store.write_runtime(id, runtime)?,
        None => store.remove_runtime(id)?,
    }

    let profile = Profile {
        id: id.to_string(),
        name,
        source,
        node_count: prepared.nodes.len(),
        last_synced_at: synced_at,
        sync_state,
        sync_error,
        created_at: now_millis(),
        kernel_check: prepared.kernel,
        connect_mode: crate::models::ConnectMode::Tun,
        traffic_scope: crate::models::TrafficScope::Smart,
        current_node: None,
    };
    store.insert(&profile)?;
    Ok(profile)
}

/// 密钥读写都走阻塞线程池：release 默认后端是系统钥匙串，读写可能弹系统授权
/// 框，直接在 async 命令里同步调用会占住 tokio worker，把其他命令一起卡住。
async fn secret_set(
    secrets: Arc<dyn SecretStore>,
    id: &str,
    value: &str,
) -> AppResult<()> {
    let id = id.to_string();
    let value = value.to_string();
    let result = tauri::async_runtime::spawn_blocking(move || secrets.set(&id, &value))
        .await
        .map_err(|error| AppError::internal(format!("保存订阅链接失败：{error}")))?;
    result.map_err(|error| {
        AppError::internal(format!("保存订阅链接失败：{error}"))
            .with_hint("重试一次；仍然失败就检查系统钥匙串/应用目录权限。")
    })
}

async fn secret_get(secrets: Arc<dyn SecretStore>, id: &str) -> AppResult<Option<String>> {
    let id = id.to_string();
    let result = tauri::async_runtime::spawn_blocking(move || secrets.get(&id))
        .await
        .map_err(|error| AppError::internal(format!("读取订阅链接失败：{error}")))?;
    result.map_err(|error| {
        AppError::internal(format!("读取订阅链接失败：{error}")).with_hint("重新粘贴一次链接。")
    })
}

async fn secret_delete(secrets: Arc<dyn SecretStore>, id: &str) {
    let id = id.to_string();
    let _ = tauri::async_runtime::spawn_blocking(move || secrets.delete(&id)).await;
}

fn fetch_error(outcome: FetchOutcome) -> AppError {
    match outcome {
        FetchOutcome::Unauthorized => AppError::new("UNAUTHORIZED", "订阅链接已失效")
            .with_reason("主客户端重新生成过令牌，旧链接不再有效")
            .with_hint("回主客户端重新生成并复制新链接。"),
        FetchOutcome::Forbidden => AppError::new("FORBIDDEN", "账户当前不可用")
            .with_hint("回主客户端确认账户状态。"),
        FetchOutcome::RateLimited(Some(seconds)) => AppError::new(
            "RATE_LIMITED",
            format!("请求太频繁，{seconds} 秒后再试"),
        )
        .with_hint("稍等一会儿再刷新。"),
        FetchOutcome::RateLimited(None) => AppError::new("RATE_LIMITED", "请求太频繁")
            .with_hint("稍等一会儿再刷新。"),
        FetchOutcome::Failed(message) => AppError::new("SYNC_FAILED", format!("同步失败：{message}"))
            .with_hint("检查网络后重试；现有配置不受影响。"),
        FetchOutcome::Ok(_) => AppError::internal("内部状态错误"),
    }
}

// ---------------------------------------------------------------------------
// 可测试的实现
// ---------------------------------------------------------------------------

pub async fn import_url(state: &AppState, raw_url: &str) -> AppResult<Profile> {
    let url = SubscriptionUrl::parse(raw_url)?;
    let body = match fetch::fetch_profile(&state.http, &url).await {
        FetchOutcome::Ok(body) => body,
        other => return Err(fetch_error(other)),
    };

    let id = store::new_id();
    let prepared = prepare(state, &body).await?;

    // 链接先写密钥存储：写不进去就不落配置——否则会留下一个永远刷不了的配置。
    // 此时还没有创建配置目录，失败也不会留下任何东西。
    secret_set(state.secrets.clone(), &id, url.as_str()).await?;
    let result = commit(
        &state.store,
        &id,
        &prepared,
        SUBSCRIPTION_PROFILE_NAME.to_string(),
        // 来源标签与查重指纹都要主机名，别跟着默认名一起改。
        ProfileSource::Subscription { host: url.host() },
        SyncState::Ok,
        Some(now_millis()),
        None,
    );
    match &result {
        Ok(profile) => {
            // 指纹只用来提示重复，写不进去不该把已经导入好的配置一起判失败。
            if let Err(error) = state
                .store
                .write_source_hash(&profile.id, &subscription_fingerprint(&url))
            {
                log::warn!("写入导入指纹失败 code={}", error.code);
            }
        }
        Err(_) => {
            // 回滚：密钥与可能已建出的目录都清掉，别留下界面看不见的残留。
            secret_delete(state.secrets.clone(), &id).await;
            let _ = state.store.remove(&id);
        }
    }
    result
}

/// 校验并读入一个待导入的本地文件。查重与真正导入共用这一份判定，免得两边
/// 对「什么算同一个文件」各说各话。
fn read_import_file(path: &str) -> AppResult<(PathBuf, String)> {
    let path = PathBuf::from(path.trim());
    if !path.is_absolute() {
        return Err(AppError::invalid("需要一个绝对路径")
            .with_hint("重新选一次文件。"));
    }
    let metadata = std::fs::metadata(&path).map_err(|error| {
        AppError::new("FILE_UNREADABLE", format!("读不了这个文件：{error}"))
            .with_hint("确认文件还在，并且有读取权限。")
    })?;
    if !metadata.is_file() {
        return Err(AppError::invalid("选中的不是文件").with_hint("重新选一次文件。"));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(AppError::invalid(format!(
            "文件过大（{} 字节，上限 {MAX_FILE_BYTES}）",
            metadata.len()
        ))
        .with_hint("选一份 sing-box 配置 JSON。"));
    }

    let text = crate::fsutil::read_text(&path)?;
    Ok((path, text))
}

/// 选中的文件和已经导入过的那份逐字节相同时，返回那条配置——界面据此先问一句
/// 「仍要再导一份？」，而不是默默在左栏多出一行。
///
/// 只比文件导入：订阅的链接只在密钥存储里，元数据里没有可比对的东西。
pub fn find_duplicate_file(state: &AppState, path: &str) -> AppResult<Option<Profile>> {
    let (_, text) = read_import_file(path)?;
    let hash = content_hash(&text);
    Ok(state.store.list()?.into_iter().find(|profile| {
        matches!(profile.source, ProfileSource::File { .. })
            && state.store.source_hash(&profile.id).as_deref() == Some(hash.as_str())
    }))
}

/// 粘贴的链接和已经导入过的那条订阅是同一个时，返回那条配置——界面据此先问
/// 一句，而不是默默多出一条各刷各的配置。
///
/// 与 `find_duplicate_file` 各比各的来源：一份文件和一条订阅不该因为指纹撞上
/// 就互相误判。
pub fn find_duplicate_url(state: &AppState, raw_url: &str) -> AppResult<Option<Profile>> {
    // 先按导入时的口径解析：不合法的链接在这里就报错，与真正导入时报的是同一个。
    let url = SubscriptionUrl::parse(raw_url)?;
    let hash = subscription_fingerprint(&url);
    Ok(state.store.list()?.into_iter().find(|profile| {
        matches!(profile.source, ProfileSource::Subscription { .. })
            && state.store.source_hash(&profile.id).as_deref() == Some(hash.as_str())
    }))
}

pub async fn import_file(state: &AppState, path: &str) -> AppResult<Profile> {
    let (path, text) = read_import_file(path)?;
    // 原文件名只用于展示；配置名取文件主名，先校验：不合格就不必再做装配与
    // 内核校验（那些会写 staging 文件）。
    let source_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "本地配置".to_string());
    let name = validate_name(&name)?;

    let id = store::new_id();
    let prepared = prepare(state, &text).await?;

    let result = commit(
        &state.store,
        &id,
        &prepared,
        name,
        ProfileSource::File {
            path: store::raw_relative_path(&id),
            name: source_name.clone(),
        },
        SyncState::Never,
        None,
        None,
    );
    match &result {
        Ok(profile) => {
            // 指纹只用来提示重复，写不进去不该把已经导入好的配置一起判失败。
            if let Err(error) = state.store.write_source_hash(&profile.id, &content_hash(&text)) {
                log::warn!("写入导入指纹失败 code={}", error.code);
            }
        }
        Err(_) => {
            let _ = state.store.remove(&id);
        }
    }
    result
}

pub async fn refresh(state: &AppState, id: &str) -> AppResult<Profile> {
    // 自动同步与手动刷新共用这一条路径：同一时刻只刷一份，避免两次写入交叉。
    let _serial = state.sync_lock.lock().await;
    let profile = state
        .store
        .get(id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;

    if matches!(profile.source, ProfileSource::File { .. }) {
        return Err(AppError::invalid("文件导入的配置不参与同步")
            .with_hint("要换内容就重新导入一份文件。"));
    }

    let Some(raw_url) = secret_get(state.secrets.clone(), id).await? else {
        // 本地读不到链接，不等于「令牌失效」：密钥后端换了、数据目录被动过都会这样。
        // 标 Failed（而不是 Unauthorized）让自动刷新下一轮再试，凭据恢复后能自愈；
        // 真的 401 走下面的 FetchOutcome::Unauthorized，那条才停自动刷新。
        return mark_sync(
            state,
            profile,
            SyncState::Failed,
            Some("这台机器上读不到这条订阅的链接；重新粘贴一次可恢复".to_string()),
        );
    };

    let url = match SubscriptionUrl::parse(&raw_url) {
        Ok(url) => url,
        Err(error) => {
            return mark_sync(
                state,
                profile,
                SyncState::Unauthorized,
                Some(format!("{} {}", error.message, error.hint)),
            );
        }
    };

    match fetch::fetch_profile(&state.http, &url).await {
        FetchOutcome::Ok(body) => match prepare(state, &body).await {
            Ok(prepared) => {
                let raw_text = serde_json::to_string(&prepared.raw)
                    .map_err(|error| AppError::internal(error.to_string()))?;
                let node_count = prepared.nodes.len();
                let kernel = prepared.kernel;
                // 拉取最长 20 秒，这期间用户可能改了名、换了接管方式 / 流量范围，甚至删了
                // 这份配置：raw / runtime 与同步字段一起在清单锁内落盘，只覆盖同步字段，
                // 别的以磁盘为准；已删的连目录都不重建。
                let Some(updated) = state.store.commit_sync(
                    id,
                    &raw_text,
                    prepared.runtime.as_ref(),
                    |profile| {
                        profile.node_count = node_count;
                        profile.last_synced_at = Some(now_millis());
                        profile.sync_state = SyncState::Ok;
                        profile.sync_error = None;
                        profile.kernel_check = kernel;
                        true
                    },
                )? else {
                    return Err(AppError::not_found("这套配置已经不存在了")
                        .with_hint("刷新列表。"));
                };
                Ok(updated)
            }
            // 新配置不可用：保留旧配置，只标记这次同步失败。
            Err(error) => mark_sync(
                state,
                profile,
                SyncState::Failed,
                Some(format!("{} {}", error.message, error.reason)),
            ),
        },
        FetchOutcome::Unauthorized => mark_sync(
            state,
            profile,
            SyncState::Unauthorized,
            Some("链接已失效，回主客户端重新复制".to_string()),
        ),
        FetchOutcome::Forbidden => mark_sync(
            state,
            profile,
            SyncState::Failed,
            Some("账户不可用".to_string()),
        ),
        FetchOutcome::RateLimited(Some(seconds)) => mark_sync(
            state,
            profile,
            SyncState::Failed,
            Some(format!("请求太频繁，{seconds} 秒后再试")),
        ),
        FetchOutcome::RateLimited(None) => mark_sync(
            state,
            profile,
            SyncState::Failed,
            Some("请求太频繁，稍后再试".to_string()),
        ),
        FetchOutcome::Failed(message) => {
            mark_sync(state, profile, SyncState::Failed, Some(message))
        }
    }
}

/// 就地换上一条新链接（配置右键菜单的「编辑信息」）。
///
/// 令牌轮换后链接失效，用户手里只有一条新链接；导入它只会多出一条各刷各的配置。
/// 这里换成在原来这条上换链接：名称、接管方式、流量范围与创建时间都留在原地。
///
/// **拉取与校验全程不写本机**：链接形态不对、拉不通、装配或内核校验不过，都不落任何东西，
/// 旧配置与旧链接原样可用。
pub async fn edit_url(state: &AppState, id: &str, raw_url: &str) -> AppResult<Profile> {
    // 与 refresh 同一把锁：两条路径都会写 raw / runtime，不能交叉。
    let _serial = state.sync_lock.lock().await;

    let current = state
        .store
        .get(id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    if matches!(current.source, ProfileSource::File { .. }) {
        return Err(AppError::invalid("文件导入的配置没有订阅链接")
            .with_hint("本地文件要换内容就删掉重新导入一份。"));
    }
    let url = SubscriptionUrl::parse(raw_url)?;

    let body = match fetch::fetch_profile(&state.http, &url).await {
        FetchOutcome::Ok(body) => body,
        other => return Err(fetch_error(other)),
    };
    let prepared = prepare(state, &body).await?;

    // 拉取最长 20 秒，这期间用户可能改了名、换了接管方式、流量范围，甚至删了这份配置。
    // 先看一眼还在不在：这一个判断只为「不给已删的配置写密钥」——密钥写不进去是最常见的
    // 失败，必须先于任何落盘。后面的收尾一律走 `commit_sync`：它以磁盘为准，只覆盖这次
    // 编辑自己拥有的字段，也不会把已删的配置（连目录一起）写回来。
    if state.store.get(id)?.is_none() {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    }

    // 密钥先写：系统钥匙串被拒是最常见的失败，这时还什么都没动过。反过来（先把节点
    // 落盘、最后写链接）会留下「节点已换新、链接还是旧的、状态却写着已同步」的静默
    // 错位，而 401 之后的配置又不会再被自动刷新，只能等人自己猜出来。
    // 密钥写好之后才落盘：这一段失败会停在「新链接 + 旧节点」，报错看得见，
    // 再点一次保存（或刷新）就能前滚——重试是幂等的。
    secret_set(state.secrets.clone(), id, url.as_str()).await?;

    let raw_text = serde_json::to_string(&prepared.raw)
        .map_err(|error| AppError::internal(error.to_string()))?;
    let host = url.host();
    let node_count = prepared.nodes.len();
    let kernel = prepared.kernel;
    // 换了订阅之后记住的节点可能已经不在新节点里：清掉，界面才不会高亮一个不存在的 tag。
    let tags: Vec<&str> = prepared.nodes.iter().map(|node| node.tag.as_str()).collect();
    let Some(updated) = state.store.commit_sync(
        id,
        &raw_text,
        prepared.runtime.as_ref(),
        |profile| {
            if profile
                .current_node
                .as_deref()
                .is_some_and(|tag| !tags.contains(&tag))
            {
                profile.current_node = None;
            }
            profile.source = ProfileSource::Subscription { host };
            profile.node_count = node_count;
            profile.last_synced_at = Some(now_millis());
            profile.sync_state = SyncState::Ok;
            profile.sync_error = None;
            profile.kernel_check = kernel;
            true
        },
    )? else {
        // 这条是在等密钥的时候被删的：`remove` 删的是它删那一刻盘上的旧密钥，挡不住
        // 我们刚才写进去的这条，所以自己收回来——否则「配置删了、钥匙串里还留着一条
        // 孤儿密钥」会一直留在系统里。尽力而为，删不掉也只留噪音，不改返回的错。
        secret_delete(state.secrets.clone(), id).await;
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };

    // 指纹只用来提示重复，写不进去不该把已经换好的链接判失败。
    if let Err(error) = state
        .store
        .write_source_hash(id, &subscription_fingerprint(&url))
    {
        log::warn!("写入订阅指纹失败 code={}", error.code);
    }
    Ok(updated)
}

fn mark_sync(
    state: &AppState,
    profile: Profile,
    sync_state: SyncState,
    sync_error: Option<String>,
) -> AppResult<Profile> {
    // 与成功分支同一个理由：拉取期间用户可能改过名字、换过接管方式或流量范围，甚至删掉了
    // 这份配置。收尾只覆盖同步字段，别的以磁盘为准；已删的不要再写回来。
    let Some(_) = state.store.modify(&profile.id, |current| {
        current.sync_state = sync_state;
        current.sync_error = sync_error.map(|text| {
            if text.chars().count() > MAX_SYNC_ERROR_CHARS {
                text.chars().take(MAX_SYNC_ERROR_CHARS).collect::<String>() + "…"
            } else {
                text
            }
        });
        true
    })? else {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };
    // 交给界面的那份以磁盘为准：这期间并发改过的字段要跟着一起回去。
    state
        .store
        .get(&profile.id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))
}

pub fn rename(state: &AppState, id: &str, name: &str) -> AppResult<Profile> {
    let name = validate_name(name)?;
    // 只写名字：整条写回会把刷新刚落盘的同步字段、接管方式、流量范围盖回旧快照，
    // 已删的那条还会被 push 回清单。
    let Some(_) = state.store.modify(id, |profile| {
        profile.name = name;
        true
    })? else {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };
    state
        .store
        .get(id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))
}

pub async fn remove(state: &AppState, id: &str) -> AppResult<()> {
    // 先删记录与目录、最后删密钥：反过来的话，写清单失败会变成
    // 「配置还在、链接没了」，界面只会让用户重新粘贴，查不出原因。
    state.store.remove(id)?;
    secret_delete(state.secrets.clone(), id).await;
    Ok(())
}

pub fn detail(state: &AppState, id: &str) -> AppResult<ProfileDetail> {
    let profile = state
        .store
        .get(id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    let (nodes, scope_supported, default) = match state.store.read_raw(id)? {
        Some(text) => {
            // 配置坏了要明确报错，不能显示成「0 个节点」——那会被当成真的没有节点。
            let config = assemble::parse(&text).map_err(|error| {
                AppError::new("CONFIG_INVALID", "这份配置读不出来")
                    .with_reason(error.message)
                    .with_hint("重新导入这份配置。")
            })?;
            (
                assemble::nodes_of(&config),
                assemble::scope_support(&config),
                assemble::default_node(&config),
            )
        }
        None => (Vec::new(), false, None),
    };
    let valid_tags: Vec<String> = nodes.iter().map(|node| node.tag.clone()).collect();
    // 记住过、且仍在列表里就用它；否则回退到配置默认节点——内核没被指定时用的
    // 就是那一个，界面得和它一致，不能空着。回退值只用于高亮，不写 current_node
    // （「记住的是实际用过」这一语义由连接成功后的写回负责）。
    let remembered = remembered_node(&profile, &valid_tags).or(default);
    restore_remembered_node(state, remembered.clone());
    Ok(ProfileDetail {
        source_label: source_label(&profile),
        profile,
        nodes,
        scope_supported,
        selected_node: remembered,
    })
}

/// 配置里记住、且仍在当前节点列表里的节点。
fn remembered_node(profile: &Profile, valid_tags: &[String]) -> Option<String> {
    profile
        .current_node
        .as_deref()
        .filter(|tag| valid_tags.iter().any(|valid| valid == tag))
        .map(str::to_string)
}

/// 未连接时把界面高亮对齐到配置里记住的节点。
///
/// 已连接/正在连接时不改：内核的当前节点才是真源，别的配置的高亮也不该被
/// 这份配置覆盖。记住的 tag 已不在节点列表里（订阅刷新换过节点）就清空，
/// 让连接走配置默认值，再由连接成功后的写回重新学习。
fn restore_remembered_node(state: &AppState, remembered: Option<String>) {
    match state.connection.snapshot().state {
        ConnectionState::Connected { .. } | ConnectionState::Connecting { .. } => return,
        _ => {}
    }
    state.connection.set_selected_node(remembered);
}

/// 连接前对齐选中节点：同一份配置正在连接/已连接时保留内核当前节点；
/// 否则恢复这份配置记住的节点（tag 已失效时清空，交给配置默认值）。
fn prepare_selected_node_for_connect(state: &AppState, id: &str, profile: &Profile, raw: &str) {
    let same = match &state.connection.snapshot().state {
        ConnectionState::Connected { config_id, .. } | ConnectionState::Connecting { config_id } => {
            config_id == id
        }
        _ => false,
    };
    if same {
        return;
    }
    let tags = config_node_tags(raw);
    state
        .connection
        .set_selected_node(remembered_node(profile, &tags));
}

/// 把实际使用的节点写回配置。幂等；写失败只告警，不影响连接。
fn remember_node(store: &Store, id: &str, node: Option<&str>) {
    let Some(node) = node else { return };
    match store.modify(id, |profile| {
        if profile.current_node.as_deref() == Some(node) {
            return false;
        }
        profile.current_node = Some(node.to_string());
        true
    }) {
        Ok(Some(true)) => log::info!("记录当前节点 id={id}"),
        Ok(_) => {}
        Err(error) => log::warn!("记录当前节点失败 id={id} code={}", error.code),
    }
}

/// 启动时补检历史配置：旧版本导入/刷新时找不到随包内核，`kernel_check`
/// 停在 `Unavailable`。随包内核现在可用，对已有预览补跑一次 `sing-box check`，
/// 通过就改回 `Passed`，避免详情页一直显示「这台机器上还没有随包内核」。
///
/// 只碰已有 `runtime.json` 且节点数大于 0 的配置；失败或内核仍缺失时保持原样。
pub async fn recheck_unchecked_profiles(state: &AppState) -> bool {
    let profiles = match state.store.list() {
        Ok(profiles) => profiles,
        Err(error) => {
            log::warn!("补检内核时读配置列表失败 code={}", error.code);
            return false;
        }
    };
    let mut changed = false;
    for profile in profiles {
        if profile.kernel_check != KernelCheck::Unavailable || profile.node_count == 0 {
            continue;
        }
        // 与刷新共用一把锁：校验期间预览不会被换掉，补检也不会和同一份配置的
        // 刷新交叉。锁按配置逐条拿，避免一份慢配置拖住所有刷新。
        let _serial = state.sync_lock.lock().await;
        // 快照可能已经过期：拿锁后以磁盘为准。删了、已通过、节点没了都不碰。
        let Ok(Some(current)) = state.store.get(&profile.id) else {
            continue;
        };
        if current.kernel_check != KernelCheck::Unavailable || current.node_count == 0 {
            continue;
        }
        let Ok(runtime) = state.store.runtime_path(&current.id) else {
            continue;
        };
        if !runtime.is_file() {
            continue;
        }
        if kernel_check::check(&state.sing_box, &state.data_dir, &runtime).await
            != KernelOutcome::Passed
        {
            continue;
        }
        // 只改 kernel_check：整条覆盖会把校验期间发生的改名 / 刷新写回旧值，
        // 配置已被删除时 modify 返回 None，也不会把它写回来。
        match state.store.modify(&current.id, |stored| {
            if stored.kernel_check == KernelCheck::Unavailable {
                stored.kernel_check = KernelCheck::Passed;
                true
            } else {
                false
            }
        }) {
            Ok(Some(true)) => changed = true,
            Ok(_) => {}
            Err(error) => log::warn!(
                "补检内核后写回失败 id={} code={}",
                current.id,
                error.code
            ),
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// Tauri 命令
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone)]
struct ProfilesChanged {
    active_id: Option<String>,
}

/// 泛型 runtime 只为测试：`tauri::test` 的 mock app 与真 app 是两套 runtime，
/// 要让命令在两者上都能跑，通知函数跟着命令一起放宽。
fn emit_profiles<R: tauri::Runtime>(app: &AppHandle<R>, state: &AppState) {
    let active_id = state.store.active_id().unwrap_or(None);
    let _ = app.emit(EVENT_PROFILES_CHANGED, ProfilesChanged { active_id });
}

/// 与 `emit_profiles` 同一条理由：泛型 runtime 只为测试，让 mock app 上的命令也能广播。
fn emit_sync<R: tauri::Runtime>(app: &AppHandle<R>, profile: &Profile) {
    let _ = app.emit(EVENT_SYNC_CHANGED, profile.clone());
}

#[tauri::command]
pub fn profiles_list(state: State<'_, AppState>) -> AppResult<Vec<Profile>> {
    state.inner().store.list()
}

#[tauri::command]
pub fn profiles_active(state: State<'_, AppState>) -> AppResult<Option<String>> {
    state.inner().store.active_id()
}

#[tauri::command]
pub fn profile_select(app: AppHandle, state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.inner().store.set_active(&id)?;
    emit_profiles(&app, state.inner());
    Ok(())
}

#[tauri::command]
pub async fn profile_import_url(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
) -> AppResult<Profile> {
    let profile = match import_url(state.inner(), &url).await {
        Ok(profile) => profile,
        Err(error) => {
            // 失败也要留痕：应用里没有查看日志的入口了，出问题时就靠这行 code 去盘上的日志里定位。
            log::warn!("导入订阅失败 code={}", error.code);
            return Err(error);
        }
    };
    log::info!(
        "导入订阅 profile={} nodes={}",
        profile.id,
        profile.node_count
    );
    emit_profiles(&app, state.inner());
    Ok(profile)
}

#[tauri::command]
pub async fn profile_import_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> AppResult<Profile> {
    let profile = match import_file(state.inner(), &path).await {
        Ok(profile) => profile,
        Err(error) => {
            log::warn!("导入文件失败 code={}", error.code);
            return Err(error);
        }
    };
    log::info!(
        "导入文件 profile={} nodes={}",
        profile.id,
        profile.node_count
    );
    emit_profiles(&app, state.inner());
    Ok(profile)
}

/// 真正导入之前的一次查重：命中就由界面先问一句，不直接落库。
#[tauri::command]
pub fn profile_find_duplicate_file(
    state: State<'_, AppState>,
    path: String,
) -> AppResult<Option<Profile>> {
    find_duplicate_file(state.inner(), &path)
}

/// 同上，比的是订阅链接。命中的那条会先问一句，连拉取都不必发生。
#[tauri::command]
pub fn profile_find_duplicate_url(
    state: State<'_, AppState>,
    url: String,
) -> AppResult<Option<Profile>> {
    find_duplicate_url(state.inner(), &url)
}

#[tauri::command]
pub async fn profile_refresh<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    id: String,
) -> AppResult<Profile> {
    let profile = match refresh(state.inner(), &id).await {
        Ok(profile) => profile,
        Err(error) => {
            log::warn!("刷新订阅失败 profile={id} code={}", error.code);
            return Err(error);
        }
    };
    // 拉取 / 装配失败走的是「返回 Ok 但 sync_state 不是 ok」这条软路径：以前只打一行
    // INFO「刷新订阅 profile=… nodes=…」，原因（sync_error）一个字都不落盘，事后只能看到
    // 「刷新过」、看不到为什么没换成新节点。所以按状态分叉，失败那两条带上原因。
    match profile.sync_state {
        SyncState::Ok => log::info!(
            "刷新订阅 profile={} state=ok nodes={}",
            profile.id,
            profile.node_count
        ),
        SyncState::Never => log::info!(
            "刷新订阅 profile={} state=never nodes={}",
            profile.id,
            profile.node_count
        ),
        SyncState::Failed => log::warn!(
            "刷新订阅 profile={} state=failed nodes={} error={}",
            profile.id,
            profile.node_count,
            profile.sync_error.as_deref().unwrap_or("(未记录)")
        ),
        SyncState::Unauthorized => log::warn!(
            "刷新订阅 profile={} state=unauthorized nodes={} error={}",
            profile.id,
            profile.node_count,
            profile.sync_error.as_deref().unwrap_or("(未记录)")
        ),
    }
    emit_sync(&app, &profile);
    Ok(profile)
}

#[tauri::command]
pub fn profile_rename(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> AppResult<Profile> {
    let profile = rename(state.inner(), &id, &name)?;
    emit_profiles(&app, state.inner());
    Ok(profile)
}

/// 换上一条新链接（「编辑信息」）。名称与连接偏好留在原地，节点按新链接更新。
#[tauri::command]
pub async fn profile_edit_url(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    url: String,
) -> AppResult<Profile> {
    let result = edit_url(state.inner(), &id, &url).await;
    match &result {
        Ok(profile) => log::info!(
            "编辑订阅链接 profile={} nodes={}",
            profile.id,
            profile.node_count
        ),
        // 与导入同一条理由：出问题时就靠这行 code 去盘上的日志里定位。
        Err(error) => log::warn!("编辑订阅链接失败 profile={id} code={}", error.code),
    }
    // 失败也广播：密钥写完而落盘失败时磁盘上已经有了新链接，界面必须照实重读，
    // 不能停在一份比磁盘更旧的说法上。
    emit_profiles(&app, state.inner());
    result
}

/// 切换智能/全局。已连接这套配置时先热切选择器，成功才落盘。
///
/// 泛型 runtime 只为测试：热切那一段要停在控制口上（见测试里的控制口替身），
/// 而 mock app 用的是另一套 runtime。
#[tauri::command]
pub async fn profile_set_traffic_scope<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    id: String,
    scope: crate::models::TrafficScope,
) -> AppResult<ConnectionSnapshot> {
    let profile = state
        .store
        .get(&id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    if profile.traffic_scope == scope {
        return Ok(state.connection.snapshot());
    }

    let snapshot = state.connection.snapshot();
    if matches!(
        snapshot.state,
        crate::connection::ConnectionState::Connecting { .. }
            | crate::connection::ConnectionState::Disconnecting
    ) {
        return Err(AppError::new("BUSY", "上一次连接还没结束")
            .with_hint("等它完成，或者先断开。"));
    }
    let connected_here = matches!(
        &snapshot.state,
        crate::connection::ConnectionState::Connected { config_id, .. }
            if config_id == &id || config_id.is_empty()
    );
    if connected_here {
        state.connection.switch_scope(scope).await?;
    }

    // 只写流量范围：整条写回会把刷新刚落盘的同步字段（node_count / last_synced_at /
    // sync_state）盖回切换前读到的快照，已删的那条还会被 push 回清单。
    let Some(_) = state.store.modify(&id, |profile| {
        profile.traffic_scope = scope;
        true
    })? else {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };
    emit_profiles(&app, state.inner());
    log::info!("流量范围 profile={id} -> {scope:?}");
    Ok(state.connection.snapshot())
}

/// 切换接管方式。已连接这套配置时断开再按新模式重连；失败回滚持久化值。
///
/// 泛型 runtime 只为测试：回滚那条路要先站在「已连接」上才走得到（测试环境起不来
/// 真隧道，见 connection.rs 的 `force_connected_for_tests`），而 mock app 用的是
/// 另一套 runtime。
#[tauri::command]
pub async fn profile_set_connect_mode<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    id: String,
    mode: crate::models::ConnectMode,
) -> AppResult<ConnectionSnapshot> {
    let profile = state
        .store
        .get(&id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    if profile.connect_mode == mode {
        return Ok(state.connection.snapshot());
    }

    let snapshot = state.connection.snapshot();
    let busy = matches!(
        snapshot.state,
        crate::connection::ConnectionState::Connecting { .. }
            | crate::connection::ConnectionState::Disconnecting
    );
    if busy {
        return Err(AppError::new("BUSY", "上一次连接还没结束")
            .with_hint("等它完成，或者先断开。"));
    }
    let was_connected_here = matches!(
        &snapshot.state,
        crate::connection::ConnectionState::Connected { config_id, .. }
            if config_id == &id || config_id.is_empty()
    );

    let previous = profile.connect_mode;
    // 只写接管方式：整条写回会把刷新刚落盘的同步字段（以及这期间改的名字、流量范围）
    // 盖回切换前读到的快照，已删的那条还会被 push 回清单。
    let Some(_) = state.store.modify(&id, |profile| {
        profile.connect_mode = mode;
        true
    })? else {
        return Err(AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"));
    };
    emit_profiles(&app, state.inner());
    log::info!("接管方式 profile={id} -> {mode:?}");

    if !was_connected_here {
        // 没有连接可断：模式切换取代上一次失败的结论，别把旧 `Failed`
        // 原样交给界面（界面会把它当成本次切换失败）。
        state.connection.clear_failed();
        return Ok(state.connection.snapshot());
    }

    // 回滚也只写接管方式：`disconnect` 加 `connect_profile` 是秒级的窗口，这期间刷新
    // 落盘的同步字段、用户改的名字 / 流量范围都会被整条写回盖回切换前的快照。
    // 回滚失败只忽略——下一次重读以磁盘为准。
    let rollback = |state: &AppState, id: &str| {
        let _ = state.store.modify(id, |profile| {
            profile.connect_mode = previous;
            true
        });
    };

    if let Err(error) = state.connection.disconnect().await {
        rollback(state.inner(), &id);
        emit_profiles(&app, state.inner());
        return Err(error);
    }
    match connect_profile(state.inner(), &id).await {
        Ok(snapshot) => {
            // 连接失败被 `connect_profile` 折成 `Failed` 快照返回、不再是 `Err`：
            // 原来 `Err` 路径上的回滚要在这里补上，否则模式停在新的接管方式、
            // 连接却是断的，界面与库里的状态对不上。
            if matches!(
                snapshot.state,
                crate::connection::ConnectionState::Failed { .. }
            ) {
                rollback(state.inner(), &id);
                emit_profiles(&app, state.inner());
            }
            Ok(snapshot)
        }
        Err(error) => {
            rollback(state.inner(), &id);
            emit_profiles(&app, state.inner());
            Err(error)
        }
    }
}

/// 测一次当前配置里所有节点的延迟。需要已连接——控制口在运行的内核里。
#[tauri::command]
pub async fn nodes_test(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<Vec<crate::speed::NodeDelay>> {
    state
        .store
        .get(&id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    let raw = state
        .store
        .read_raw(&id)?
        .ok_or_else(|| AppError::new("CONFIG_MISSING", "找不到这套配置的内容").with_hint("重新导入一次。"))?;
    let config = assemble::parse(&raw)?;
    let nodes = assemble::nodes_of(&config);
    if nodes.is_empty() {
        return Ok(Vec::new());
    }

    // 已连接就用现有内核；未连接临时起一个只带控制口的随包内核。
    let mut probe = None;
    let (addr, secret) = match state.connection.clash_api() {
        Some(api) => (api.addr, api.secret),
        None => {
            let started = crate::probe_kernel::ProbeKernel::start(
                &state.sing_box,
                &state.data_dir.join(crate::state::STAGING_DIR),
                &config,
                &state.http,
            )
            .await
            .map_err(|message| {
                AppError::new("PROBE_FAILED", message)
                    .with_hint("也可以先连接，再用连接中的内核测速。")
            })?;
            let addr = started.addr.clone();
            let secret = started.secret.clone();
            probe = Some(started);
            (addr, secret)
        }
    };

    const WORKERS: usize = 4;
    let mut results = Vec::with_capacity(nodes.len());
    let mut pending = nodes.into_iter().enumerate();
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..WORKERS {
        if let Some((index, node)) = pending.next() {
            spawn_delay(&mut set, &state.http, &addr, &secret, index, node);
        }
    }
    while let Some(joined) = set.join_next().await {
        if let Ok(item) = joined {
            results.push(item);
        }
        if let Some((index, node)) = pending.next() {
            spawn_delay(&mut set, &state.http, &addr, &secret, index, node);
        }
    }
    drop(probe);
    results.sort_by_key(|(index, _)| *index);
    let results: Vec<crate::speed::NodeDelay> =
        results.into_iter().map(|(_, delay)| delay).collect();
    let ok = results.iter().filter(|item| item.delay_ms.is_some()).count();
    log::info!("测速完成 共={} 成功={}", results.len(), ok);
    Ok(results)
}

fn spawn_delay(
    set: &mut tokio::task::JoinSet<(usize, crate::speed::NodeDelay)>,
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    index: usize,
    node: NodeBrief,
) {
    let http = http.clone();
    let addr = addr.to_string();
    let secret = secret.to_string();
    set.spawn(async move {
        let outcome = crate::speed::delay_with_retry(&http, &addr, &secret, &node.tag).await;
        let delay = crate::speed::NodeDelay {
            tag: node.tag,
            delay_ms: outcome.as_ref().ok().copied(),
            error: outcome.err(),
        };
        (index, delay)
    });
}

#[tauri::command]
pub async fn profile_remove(app: AppHandle, state: State<'_, AppState>, id: String) -> AppResult<()> {
    remove(state.inner(), &id).await?;
    emit_profiles(&app, state.inner());
    Ok(())
}

#[tauri::command]
pub fn profile_detail(state: State<'_, AppState>, id: String) -> AppResult<ProfileDetail> {
    detail(state.inner(), &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn sample_config() -> serde_json::Value {
        serde_json::json!({
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy"}
        })
    }

    /// 换链接用的第二份配置：节点名与 `sample_config()` 不同，用来证明节点真的换了。
    fn config_with_node(tag: &str) -> serde_json::Value {
        serde_json::json!({
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": [tag], "default": tag},
                {"type": "vless", "tag": tag, "server": "b.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy"}
        })
    }

    fn write_config(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("import.json");
        std::fs::write(&path, sample_config().to_string()).unwrap();
        path
    }

    #[tokio::test]
    async fn importing_a_file_copies_it_into_private_storage() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());

        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();
        assert_eq!(profile.node_count, 1);
        assert_eq!(profile.sync_state, SyncState::Never);
        assert_eq!(profile.kernel_check, KernelCheck::Unavailable);
        assert!(matches!(profile.source, ProfileSource::File { .. }));

        // 副本在应用目录里，原文件删掉也不影响。
        let copy = state.store.read_raw(&profile.id).unwrap().unwrap();
        assert!(copy.contains("node-a"));
        std::fs::remove_file(&source).unwrap();
        assert!(state.store.read_raw(&profile.id).unwrap().is_some());

        let stored_path = match &profile.source {
            ProfileSource::File { path, .. } => path.clone(),
            _ => panic!("来源应当是文件"),
        };
        assert_eq!(stored_path, format!("profiles/{}/profile.json", profile.id));
        assert!(!stored_path.starts_with('/'), "元数据里不该出现绝对路径");
    }

    /// 同一个文件再导一次：查重要命中，界面才有机会先问一句。
    #[tokio::test]
    async fn the_same_file_comes_back_as_a_duplicate() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let path = source.to_string_lossy().to_string();
        let state = AppState::for_tests(data.path().to_path_buf());

        assert!(
            find_duplicate_file(&state, &path).unwrap().is_none(),
            "还没导入过，不该报重复"
        );

        let profile = import_file(&state, &path).await.unwrap();
        assert_eq!(
            find_duplicate_file(&state, &path).unwrap().map(|item| item.id),
            Some(profile.id)
        );
    }

    /// 路径与文件名都没变、内容变了，就是另一份配置——不能因为「同一个文件」
    /// 三个字把人挡在门外。
    #[tokio::test]
    async fn a_changed_file_is_not_a_duplicate() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        import_file(&state, &source.to_string_lossy()).await.unwrap();

        let mut changed = sample_config();
        changed["outbounds"][1]["server"] = serde_json::json!("b.example.com");
        std::fs::write(&source, changed.to_string()).unwrap();

        assert!(find_duplicate_file(&state, &source.to_string_lossy())
            .unwrap()
            .is_none());
    }

    /// 指纹认的是内容，不是名字：改过名的配置仍然是同一个文件。
    #[tokio::test]
    async fn renaming_a_profile_keeps_it_a_duplicate() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        rename(&state, &profile.id, "改过的名字").unwrap();
        assert_eq!(
            find_duplicate_file(&state, &source.to_string_lossy())
                .unwrap()
                .map(|item| item.id),
            Some(profile.id)
        );
    }

    /// 删掉配置，指纹跟着目录一起消失，不该再拦下一次导入。
    #[tokio::test]
    async fn deleting_a_profile_drops_its_fingerprint() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        remove(&state, &profile.id).await.unwrap();
        assert!(find_duplicate_file(&state, &source.to_string_lossy())
            .unwrap()
            .is_none());
    }

    /// 老数据（这项能力之前导入的）没有指纹文件，不能因此误报重复。
    #[tokio::test]
    async fn a_profile_without_a_fingerprint_never_matches() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        std::fs::remove_file(data.path().join("profiles").join(&profile.id).join("source.sha256"))
            .unwrap();
        assert!(find_duplicate_file(&state, &source.to_string_lossy())
            .unwrap()
            .is_none());
    }

    /// 同一条订阅链接再导一次：查重要命中。
    #[tokio::test]
    async fn the_same_link_comes_back_as_a_duplicate() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let link = url_for(addr);

        assert!(
            find_duplicate_url(&state, &link).unwrap().is_none(),
            "还没导入过，不该报重复"
        );

        let profile = import_url(&state, &link).await.unwrap();
        assert_eq!(
            find_duplicate_url(&state, &link).unwrap().map(|item| item.id),
            Some(profile.id)
        );
    }

    /// 链接的写法变了还是同一份订阅：结尾多一个斜杠不该被当成另一条。
    #[tokio::test]
    async fn a_rewritten_link_is_still_the_same_subscription() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        let rewritten = format!("{}/", url_for(addr));
        assert_eq!(
            find_duplicate_url(&state, &rewritten).unwrap().map(|item| item.id),
            Some(profile.id)
        );
    }

    /// 换一个令牌就是另一份订阅——不能因为主机一样就把人挡在门外。
    #[tokio::test]
    async fn a_different_token_is_not_a_duplicate() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        import_url(&state, &url_for(addr)).await.unwrap();
        let another = format!(
            "http://veyl:mp_{}@127.0.0.1:{}/v1/mobile/profile",
            "c".repeat(43),
            addr.port()
        );
        assert!(find_duplicate_url(&state, &another).unwrap().is_none());
    }

    /// 文件和链接各查各的：一个配置文件不会因为指纹撞上一条订阅而被误判。
    #[tokio::test]
    async fn file_and_link_checks_stay_apart() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());

        let file_profile = import_file(&state, &source.to_string_lossy()).await.unwrap();
        import_url(&state, &url_for(addr)).await.unwrap();

        assert_eq!(
            find_duplicate_file(&state, &source.to_string_lossy())
                .unwrap()
                .map(|item| item.id),
            Some(file_profile.id)
        );
        assert!(find_duplicate_url(&state, &url_for(addr))
            .unwrap()
            .is_some_and(|item| matches!(item.source, ProfileSource::Subscription { .. })));
    }

    #[tokio::test]
    async fn importing_invalid_json_leaves_nothing_behind() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = source_dir.path().join("bad.json");
        std::fs::write(&source, "{not json").unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let error = import_file(&state, &source.to_string_lossy()).await.unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
        assert!(state.store.list().unwrap().is_empty());
        let leftovers: Vec<_> = std::fs::read_dir(data.path().join("profiles"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(leftovers.is_empty(), "不该留下目录：{leftovers:?}");
    }

    #[tokio::test]
    async fn importing_a_relative_path_is_rejected() {
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        assert!(import_file(&state, "import.json").await.is_err());
    }

    #[test]
    fn names_are_trimmed_and_capped() {
        assert_eq!(validate_name("  我的订阅 ").unwrap(), "我的订阅");
        assert!(validate_name("   ").is_err());
        assert!(validate_name(&"字".repeat(61)).is_err());
        assert!(validate_name(&"字".repeat(60)).is_ok());
    }

    #[tokio::test]
    async fn file_profiles_do_not_refresh() {
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        let error = refresh(&state, &profile.id).await.unwrap_err();
        assert!(error.message.contains("不参与同步"));
    }

    /// 本地读不到凭据只是「这次读不到」，不该把自动刷新永久关掉。
    #[tokio::test]
    async fn a_missing_local_link_keeps_auto_sync_alive() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        // 模拟换了密钥后端 / 数据目录被动过：凭据读不到了。
        state.secrets.delete(&profile.id).unwrap();

        let updated = refresh(&state, &profile.id).await.unwrap();
        assert_eq!(updated.sync_state, SyncState::Failed);
        assert!(
            crate::autosync::should_auto_sync(&updated),
            "下一轮自动刷新还要继续试，凭据恢复后能自愈"
        );
        assert!(!state.store.list().unwrap().is_empty(), "配置不能被删掉");
    }

    /// 拉取期间用户改了名：同步结果只覆盖同步字段，名字不能被旧快照盖回去。
    #[tokio::test]
    async fn a_sync_result_does_not_undo_a_rename() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let stale = import_url(&state, &url_for(addr)).await.unwrap();

        rename(&state, &stale.id, "改过的名字").unwrap();
        let updated = mark_sync(&state, stale, SyncState::Failed, Some("拉取失败".into()))
            .expect("配置还在，标记应当成功");

        assert_eq!(updated.name, "改过的名字");
        assert_eq!(state.store.list().unwrap()[0].name, "改过的名字");
    }

    /// 刷新卡在拉取时用户删掉了配置：回来不能把它写回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refresh_that_outlives_a_delete_does_not_bring_it_back() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;

        let body = sample_config().to_string();
        let stall = Arc::new(AtomicBool::new(false));
        let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let arrived_tx = std::sync::Mutex::new(arrived_tx);
        let release_rx = std::sync::Mutex::new(release_rx);
        let stall_for_server = stall.clone();
        // 第二次请求（刷新）先挂住，等测试把「删除」做完再放行。
        let addr = serve(move |_| {
            if stall_for_server.load(Ordering::SeqCst) {
                let _ = arrived_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv();
            }
            ok_json(&body)
        });

        let data = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::for_tests(data.path().to_path_buf()));
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        stall.store(true, Ordering::SeqCst);
        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            tokio::spawn(async move { refresh(&state, &id).await })
        };
        arrived_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("刷新应当发出请求");
        state.store.remove(&profile.id).unwrap();
        release_tx.send(()).unwrap();

        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.code, "NOT_FOUND");
        assert!(
            state.store.list().unwrap().is_empty(),
            "删掉的配置不能被刷新写回来"
        );
    }

    /// 拉取卡住时用户改了流量范围（切接管方式、改名走的是同一条「读快照 → 落盘」）：
    /// 刷新收尾不能拿拉取前的旧快照把范围盖回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refresh_that_outlives_a_scope_change_keeps_the_new_scope() {
        use std::sync::mpsc;

        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let stall = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let arrived_tx = std::sync::Mutex::new(arrived_tx);
        let release_rx = std::sync::Mutex::new(release_rx);
        let stall_for_server = stall.clone();
        // 第一次请求（导入）直接回；第二次（刷新）先挂住，等测试把范围改完再放行。
        let addr = serve(move |_| {
            let body = if stall_for_server.load(Ordering::SeqCst) {
                let _ = arrived_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv();
                &second
            } else {
                &first
            };
            ok_json(body)
        });

        let data = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::for_tests(data.path().to_path_buf()));
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        // 用户那条路径整段持清单锁：改了范围再落盘。刷新的收尾要写清单就得排在它后面，
        // 于是「改动落在快照与写回之间」不靠时序去撞，能稳定复现。
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        let changer = {
            let state = state.clone();
            let id = profile.id.clone();
            std::thread::spawn(move || {
                state
                    .store
                    .modify(&id, |current| {
                        locked_tx.send(()).unwrap();
                        let _ = go_rx
                            .lock()
                            .unwrap()
                            .recv_timeout(std::time::Duration::from_secs(5));
                        current.traffic_scope = crate::models::TrafficScope::Global;
                        true
                    })
                    .expect("改动应当落盘");
            })
        };
        locked_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("用户改动应当先拿到清单锁");

        stall.store(true, Ordering::SeqCst);
        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            tokio::spawn(async move { refresh(&state, &id).await })
        };
        arrived_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("刷新应当发出请求");
        release_tx.send(()).unwrap();

        // 等刷新走到「就要写回清单」那一步：老实现先把 raw 落盘再去等清单锁，新实现直接
        // 等清单锁。两种实现都卡在锁上，改动于是稳稳落在快照与写回之间。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            let refreshed = state
                .store
                .read_raw(&profile.id)
                .unwrap()
                .is_some_and(|raw| raw.contains("node-b"));
            if refreshed {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        go_tx.send(()).unwrap();

        let updated = task.await.unwrap().unwrap();
        changer.join().unwrap();

        // 刷新本身照常落地。
        assert!(
            state
                .store
                .read_raw(&profile.id)
                .unwrap()
                .unwrap()
                .contains("node-b"),
            "刷新应当把新节点落盘"
        );
        assert_eq!(updated.sync_state, SyncState::Ok);
        // 拉取期间用户改的范围还在：收尾只该覆盖同步字段。
        assert_eq!(
            state.store.get(&profile.id).unwrap().unwrap().traffic_scope,
            crate::models::TrafficScope::Global,
            "拉取期间改的流量范围被刷新收尾盖回了旧值"
        );
    }

    // ---- 订阅导入与刷新：进程内 HTTP ----

    fn serve<F>(handler: F) -> std::net::SocketAddr
    where
        F: Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let request = read_request(&mut stream);
                let _ = stream.write_all(&handler(&request));
                let _ = stream.flush();
            }
        });
        addr
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while stream.read(&mut byte).is_ok() && byte[0] != 0 {
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn ok_json(body: &str) -> Vec<u8> {
        let out = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        out.into_bytes()
    }

    fn status(code: &str) -> Vec<u8> {
        format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
    }

    fn token() -> String {
        format!("mp_{}", "b".repeat(43))
    }

    fn url_for_token(addr: std::net::SocketAddr, token: &str) -> String {
        format!("http://veyl:{token}@127.0.0.1:{}/v1/mobile/profile", addr.port())
    }

    fn url_for(addr: std::net::SocketAddr) -> String {
        url_for_token(addr, &token())
    }

    #[tokio::test]
    async fn importing_a_subscription_stores_the_link_but_not_in_metadata() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        assert_eq!(profile.node_count, 1);
        // 默认名用产品名，不是订阅链接的主机名。
        assert_eq!(profile.name, "Veyl");
        // 但来源标签仍取链接主机名（用户可见面），别跟着默认名一起改。
        let shown = detail(&state, &profile.id).unwrap();
        assert!(
            shown.source_label.starts_with("127.0.0.1"),
            "来源标签应是链接主机名，实际是 {}",
            shown.source_label
        );
        assert_eq!(profile.sync_state, SyncState::Ok);
        assert!(matches!(profile.source, ProfileSource::Subscription { .. }));

        // 密钥确实写进去了（内存实现直接读）。
        assert_eq!(
            state.secrets.get(&profile.id).unwrap().as_deref(),
            Some(url_for(addr).as_str())
        );

        let listed = serde_json::to_string(&state.store.list().unwrap()).unwrap();
        assert!(!listed.contains(&token()), "元数据里出现了令牌：{listed}");
        assert!(!listed.contains("http"), "元数据里出现了链接：{listed}");
    }

    #[tokio::test]
    async fn a_revoked_token_marks_the_profile_unauthorized() {
        let hits = Arc::new(AtomicUsize::new(0));
        let body = sample_config().to_string();
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            let count = hits_clone.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                ok_json(&body)
            } else {
                status("401 Unauthorized")
            }
        });

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        let after = refresh(&state, &profile.id).await.unwrap();
        assert_eq!(after.sync_state, SyncState::Unauthorized);
        assert!(after.sync_error.is_some());
        // 旧配置仍在。
        assert!(state.store.read_raw(&profile.id).unwrap().is_some());
    }

    #[tokio::test]
    async fn a_failed_sync_keeps_the_old_config() {
        let body = sample_config().to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            let count = hits_clone.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                ok_json(&body)
            } else {
                status("503 Service Unavailable")
            }
        });

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        let after = refresh(&state, &profile.id).await.unwrap();
        assert_eq!(after.sync_state, SyncState::Failed);
        assert_eq!(after.node_count, 1);
        assert!(state.store.read_raw(&profile.id).unwrap().is_some());
    }

    // ---- 日志捕获：只给要断言日志的测试用，全进程只装一次 ----

    fn capture_logs() -> &'static std::sync::Mutex<Vec<String>> {
        use std::sync::{Mutex, Once, OnceLock};

        struct Capture(&'static Mutex<Vec<String>>);
        impl log::Log for Capture {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, record: &log::Record) {
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("{} {}", record.level(), record.args()));
            }
            fn flush(&self) {}
        }

        static LINES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        static INSTALL: Once = Once::new();
        let lines = LINES.get_or_init(|| Mutex::new(Vec::new()));
        INSTALL.call_once(|| {
            if log::set_boxed_logger(Box::new(Capture(lines))).is_ok() {
                log::set_max_level(log::LevelFilter::Trace);
            }
        });
        lines
    }

    /// 取这次刷新打的那一行：按 profile 标识过滤，免得掺进别的测试或导入那次的日志
    /// （捕获器装在导入之后，所以只会收到刷新这一行）。
    fn refresh_log_line(lines: &[String], id: &str) -> String {
        lines
            .iter()
            .find(|line| line.contains(id) && line.contains("刷新订阅"))
            .cloned()
            .unwrap_or_else(|| panic!("刷新那行日志没打出来，抓到的是：{lines:?}"))
    }

    /// 软失败（拉取 / 装配失败、令牌失效）走的是「返回 Ok 但 sync_state 不是 ok」这条路径：
    /// 日志里只有一行 INFO「刷新订阅 profile=… nodes=…」的话，原因一个字都不落盘 ——
    /// 2026-12-18 真机上那 20 分钟没刷新成功，事后从日志里查不出为什么。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_soft_failed_refresh_puts_the_reason_in_the_log() {
        use tauri::Manager;

        let body = sample_config().to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            let count = hits_clone.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                ok_json(&body)
            } else {
                status("503 Service Unavailable")
            }
        });

        let data = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_app();
        app.manage(AppState::for_tests(data.path().to_path_buf()));
        let profile = {
            let state = app.state::<AppState>();
            import_url(&state, &url_for(addr)).await.unwrap()
        };

        // 装在导入之后：只收这次刷新打的那行，不会被导入的日志掺进来。
        let captured = capture_logs();
        let refreshed = profile_refresh(
            app.handle().clone(),
            app.state::<AppState>(),
            profile.id.clone(),
        )
        .await
        .unwrap();

        assert_eq!(refreshed.sync_state, SyncState::Failed);
        let lines = captured.lock().unwrap().clone();
        let line = refresh_log_line(&lines, &profile.id);
        assert!(line.starts_with("WARN"), "失败那行该是 warn：{line}");
        assert!(line.contains("state=failed"), "日志没带状态：{line}");
        assert!(line.contains("HTTP 503"), "日志没带失败原因：{line}");
    }

    /// 反例：成功那次别被刷成噪声——仍是 INFO，带 ok 状态，不带失败原因。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_successful_refresh_does_not_log_a_warning() {
        use tauri::Manager;

        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));

        let data = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_app();
        app.manage(AppState::for_tests(data.path().to_path_buf()));
        let profile = {
            let state = app.state::<AppState>();
            import_url(&state, &url_for(addr)).await.unwrap()
        };

        let captured = capture_logs();
        let refreshed = profile_refresh(
            app.handle().clone(),
            app.state::<AppState>(),
            profile.id.clone(),
        )
        .await
        .unwrap();

        assert_eq!(refreshed.sync_state, SyncState::Ok);
        let lines = captured.lock().unwrap().clone();
        let line = refresh_log_line(&lines, &profile.id);
        assert!(line.starts_with("INFO"), "成功那次不该走 warn：{line}");
        assert!(line.contains("state=ok"), "日志没带状态：{line}");
        let warned: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains(&profile.id) && line.starts_with("WARN"))
            .collect();
        assert!(
            warned.is_empty(),
            "成功路径给这条配置刷出了 warn：{warned:?}"
        );
    }

    /// 换链接：节点换新，名称 / 接管方式 / 流量范围 / 创建时间都留在原地。
    #[tokio::test]
    async fn editing_a_link_keeps_the_profile_and_swaps_the_nodes() {
        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let addr_a = serve(move |_| ok_json(&first));
        let addr_b = serve(move |_| ok_json(&second));

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let imported = import_url(&state, &url_for(addr_a)).await.unwrap();

        // 用户已经把这条配置改成自己的样子：改名、切接管方式与流量范围、选过一个节点。
        rename(&state, &imported.id, "我的订阅").unwrap();
        let mut tuned = state.store.get(&imported.id).unwrap().unwrap();
        tuned.connect_mode = crate::models::ConnectMode::SystemProxy;
        tuned.traffic_scope = crate::models::TrafficScope::Global;
        tuned.current_node = Some("node-a".to_string());
        state.store.upsert(&tuned).unwrap();

        let edited = edit_url(&state, &imported.id, &url_for(addr_b))
            .await
            .unwrap();

        // 还是同一条配置：名字、连接偏好与创建时间都没被这次编辑碰过。
        assert_eq!(edited.id, imported.id);
        assert_eq!(edited.name, "我的订阅");
        assert_eq!(edited.connect_mode, crate::models::ConnectMode::SystemProxy);
        assert_eq!(edited.traffic_scope, crate::models::TrafficScope::Global);
        assert_eq!(edited.created_at, imported.created_at);
        // 换了的只有来源与节点。
        match &edited.source {
            ProfileSource::Subscription { host } => {
                assert_eq!(host.as_str(), format!("127.0.0.1:{}", addr_b.port()))
            }
            other => panic!("来源应当还是订阅：{other:?}"),
        }
        assert_eq!(edited.node_count, 1);
        assert_eq!(edited.sync_state, SyncState::Ok);
        assert!(edited.sync_error.is_none());
        // node-a 不在新订阅里：记住的节点要清掉，界面才不会高亮一个不存在的节点。
        assert_eq!(edited.current_node, None);

        let raw = state.store.read_raw(&imported.id).unwrap().unwrap();
        assert!(raw.contains("node-b"));
        assert!(!raw.contains("node-a"));
        assert_eq!(
            state.secrets.get(&imported.id).unwrap().as_deref(),
            Some(url_for(addr_b).as_str())
        );
        // 指纹跟着链接走，否则新链接下次导入会被误判成「和已导入的那条重复」。
        assert_eq!(
            find_duplicate_url(&state, &url_for(addr_b))
                .unwrap()
                .map(|item| item.id),
            Some(imported.id.clone())
        );
        assert!(find_duplicate_url(&state, &url_for(addr_a)).unwrap().is_none());
    }

    /// 最常见的失效恢复：同一台主机换令牌，指纹必须跟着换。
    #[tokio::test]
    async fn a_rotated_token_on_the_same_host_moves_the_fingerprint() {
        let hits = Arc::new(AtomicUsize::new(0));
        let before_body = sample_config().to_string();
        let after_body = config_with_node("node-b").to_string();
        let addr = serve(move |_| {
            let count = hits.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                ok_json(&before_body)
            } else {
                ok_json(&after_body)
            }
        });

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let old_link = url_for_token(addr, &token());
        let new_link = url_for_token(addr, &format!("mp_{}", "c".repeat(43)));
        let profile = import_url(&state, &old_link).await.unwrap();

        let edited = edit_url(&state, &profile.id, &new_link).await.unwrap();

        assert_eq!(edited.node_count, 1);
        // 主机没变：来源标签仍是同一台。
        match &edited.source {
            ProfileSource::Subscription { host } => {
                assert_eq!(host.as_str(), format!("127.0.0.1:{}", addr.port()))
            }
            other => panic!("来源应当还是订阅：{other:?}"),
        }
        assert_eq!(
            find_duplicate_url(&state, &new_link).unwrap().map(|item| item.id),
            Some(profile.id.clone())
        );
        assert!(
            find_duplicate_url(&state, &old_link).unwrap().is_none(),
            "旧令牌不该再指向这条配置"
        );
        assert_eq!(
            state.secrets.get(&profile.id).unwrap().as_deref(),
            Some(new_link.as_str())
        );
    }

    /// 新链接拉不通：旧配置、旧链接、旧状态一样都不动。
    #[tokio::test]
    async fn editing_to_a_link_that_fails_keeps_everything_untouched() {
        let body = sample_config().to_string();
        let good = serve(move |_| ok_json(&body));
        let revoked = serve(move |_| status("401 Unauthorized"));

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(good)).await.unwrap();

        let before = state.store.get(&profile.id).unwrap().unwrap();
        let before_hash = state.store.source_hash(&profile.id);
        let before_raw = state.store.read_raw(&profile.id).unwrap();
        let before_secret = state.secrets.get(&profile.id).unwrap();

        let error = edit_url(&state, &profile.id, &url_for(revoked))
            .await
            .unwrap_err();
        assert_eq!(error.code, "UNAUTHORIZED");

        let after = state.store.get(&profile.id).unwrap().unwrap();
        assert_eq!(after.source, before.source);
        assert_eq!(after.node_count, before.node_count);
        assert_eq!(after.sync_state, before.sync_state);
        assert_eq!(after.sync_error, before.sync_error);
        assert_eq!(after.last_synced_at, before.last_synced_at);
        assert_eq!(state.store.source_hash(&profile.id), before_hash);
        assert_eq!(state.store.read_raw(&profile.id).unwrap(), before_raw);
        assert_eq!(state.secrets.get(&profile.id).unwrap(), before_secret);
    }

    /// 文件来源没有订阅链接可改：要换内容就是重新导入一份。
    #[tokio::test]
    async fn editing_a_file_profile_is_rejected() {
        let hits = Arc::new(AtomicUsize::new(0));
        let body = sample_config().to_string();
        let counter = hits.clone();
        let addr = serve(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            ok_json(&body)
        });
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();
        let before_raw = state.store.read_raw(&profile.id).unwrap();

        let error = edit_url(&state, &profile.id, &url_for(addr))
            .await
            .unwrap_err();
        assert!(error.message.contains("订阅"), "{}", error.message);
        assert_eq!(state.store.read_raw(&profile.id).unwrap(), before_raw);
        assert!(state.secrets.get(&profile.id).unwrap().is_none());
        // 来源不合在拉取之前就判掉：一份本地配置不该为这次误点发出任何请求。
        assert_eq!(hits.load(Ordering::SeqCst), 0, "不该发出请求");
    }

    /// 链接形态不对：连请求都不该发出去。
    #[tokio::test]
    async fn editing_with_a_malformed_link_is_rejected() {
        let hits = Arc::new(AtomicUsize::new(0));
        let body = sample_config().to_string();
        let counter = hits.clone();
        let addr = serve(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            ok_json(&body)
        });

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        let before = hits.load(Ordering::SeqCst);

        let error = edit_url(
            &state,
            &profile.id,
            "https://vpn.example.com/v1/mobile/profile",
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert_eq!(hits.load(Ordering::SeqCst), before, "不该发出请求");
    }

    /// 密钥写不进去（系统钥匙串被拒是最常见的一种）：配置一点都不能动。
    #[tokio::test]
    async fn editing_keeps_everything_in_place_when_the_secret_cannot_be_written() {
        struct SwitchableStore {
            inner: crate::secrets::MemoryStore,
            refuse: std::sync::atomic::AtomicBool,
        }
        impl crate::secrets::SecretStore for SwitchableStore {
            fn get(&self, account: &str) -> Result<Option<String>, String> {
                self.inner.get(account)
            }
            fn set(&self, account: &str, value: &str) -> Result<(), String> {
                if self.refuse.load(Ordering::SeqCst) {
                    return Err("钥匙串拒绝了这次写入".to_string());
                }
                self.inner.set(account, value)
            }
            fn delete(&self, account: &str) -> Result<(), String> {
                self.inner.delete(account)
            }
        }

        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let addr_a = serve(move |_| ok_json(&first));
        let addr_b = serve(move |_| ok_json(&second));

        let data = tempfile::tempdir().unwrap();
        let http = crate::fetch::client().unwrap();
        let session = Arc::new(veyl_tun::session::TunSession::new(veyl_tun::privilege::select()));
        let helper = Arc::new(veyl_tun::helper_update::HelperUpdater::new(session.backend()));
        let switchable = Arc::new(SwitchableStore {
            inner: crate::secrets::MemoryStore::new(),
            refuse: std::sync::atomic::AtomicBool::new(false),
        });
        let secrets: Arc<dyn crate::secrets::SecretStore> = switchable.clone();
        let state = AppState {
            data_dir: data.path().to_path_buf(),
            sing_box: std::path::PathBuf::from("/nonexistent/sing-box"),
            store: Store::new(data.path()).unwrap(),
            secrets: secrets.clone(),
            connection: Arc::new(crate::connection::ConnectionManager::for_tests(
                session,
                http.clone(),
            )),
            helper,
            http,
            settings: crate::app_settings::SettingsStore::load(data.path()),
            sync_lock: tokio::sync::Mutex::new(()),
            shutdown_started: std::sync::atomic::AtomicBool::new(false),
        };

        let profile = import_url(&state, &url_for(addr_a)).await.unwrap();
        let before = state.store.get(&profile.id).unwrap().unwrap();
        let before_hash = state.store.source_hash(&profile.id);
        let before_raw = state.store.read_raw(&profile.id).unwrap();
        let before_secret = secrets.get(&profile.id).unwrap();

        // 到这里为止一切正常，从这次编辑起钥匙串开始拒绝写入。
        switchable.refuse.store(true, Ordering::SeqCst);
        let error = edit_url(&state, &profile.id, &url_for(addr_b))
            .await
            .unwrap_err();
        assert!(error.message.contains("保存订阅链接失败"), "{}", error.message);

        // 密钥先写：写不进去就什么都没变，不留「节点已换新、链接还是旧的」。
        let after = state.store.get(&profile.id).unwrap().unwrap();
        assert_eq!(after.source, before.source);
        assert_eq!(after.node_count, before.node_count);
        assert_eq!(after.sync_state, before.sync_state);
        assert_eq!(after.last_synced_at, before.last_synced_at);
        assert_eq!(state.store.source_hash(&profile.id), before_hash);
        assert_eq!(state.store.read_raw(&profile.id).unwrap(), before_raw);
        assert_eq!(secrets.get(&profile.id).unwrap(), before_secret);
    }

    /// 拉取卡住时用户改了名字：回来不能把旧快照的名字盖回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_that_outlives_a_rename_keeps_the_new_name() {
        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let stall = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let arrived_tx = std::sync::Mutex::new(arrived_tx);
        let release_rx = std::sync::Mutex::new(release_rx);
        let stall_for_server = stall.clone();
        // 第一次请求（导入）直接回；第二次（编辑）先挂住，等测试改完名字再放行。
        let addr = serve(move |_| {
            let body = if stall_for_server.load(Ordering::SeqCst) {
                let _ = arrived_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv();
                &second
            } else {
                &first
            };
            ok_json(body)
        });

        let data = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::for_tests(data.path().to_path_buf()));
        let profile = import_url(&state, &url_for(addr)).await.unwrap();

        stall.store(true, Ordering::SeqCst);
        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            tokio::spawn(async move { edit_url(&state, &id, &url_for(addr)).await })
        };
        arrived_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("编辑应当发出请求");
        rename(&state, &profile.id, "改过的名字").unwrap();
        release_tx.send(()).unwrap();

        let edited = task.await.unwrap().unwrap();
        assert_eq!(edited.name, "改过的名字");
        assert_eq!(state.store.list().unwrap()[0].name, "改过的名字");
        // 名字之外的部分照常按这次编辑走：节点换新了。
        assert!(state
            .store
            .read_raw(&profile.id)
            .unwrap()
            .unwrap()
            .contains("node-b"));
    }

    /// 拉取卡住时用户删掉了配置：回来不能把它写回去，也别留下没人认领的密钥。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edit_that_outlives_a_delete_does_not_bring_it_back() {
        let body = sample_config().to_string();
        let stall = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let arrived_tx = std::sync::Mutex::new(arrived_tx);
        let release_rx = std::sync::Mutex::new(release_rx);
        let stall_for_server = stall.clone();
        let addr = serve(move |_| {
            if stall_for_server.load(Ordering::SeqCst) {
                let _ = arrived_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv();
            }
            ok_json(&body)
        });

        let data = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::for_tests(data.path().to_path_buf()));
        let old_link = url_for_token(addr, &token());
        let new_link = url_for_token(addr, &format!("mp_{}", "c".repeat(43)));
        let profile = import_url(&state, &old_link).await.unwrap();

        stall.store(true, Ordering::SeqCst);
        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            let url = new_link.clone();
            tokio::spawn(async move { edit_url(&state, &id, &url).await })
        };
        arrived_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("编辑应当发出请求");
        state.store.remove(&profile.id).unwrap();
        release_tx.send(()).unwrap();

        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.code, "NOT_FOUND");
        assert!(
            state.store.list().unwrap().is_empty(),
            "删掉的配置不能被这次编辑写回来"
        );
        // 存在性检查排在写密钥之前：删都删了，不能再往密钥存储里塞一条新的。
        assert_eq!(
            state.secrets.get(&profile.id).unwrap().as_deref(),
            Some(old_link.as_str()),
            "这条配置已经删了，新链接不该被写进密钥存储"
        );
    }

    /// 写密钥时卡住：真机上就是钥匙串弹授权框，这段窗口可以好几秒。
    /// 把「编辑已经读过快照、还没落盘」这一刻做成可控，好复现收尾用旧快照覆盖并发写入。
    struct KeychainGate {
        inner: crate::secrets::MemoryStore,
        parked: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
        released: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl crate::secrets::SecretStore for KeychainGate {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            self.inner.get(account)
        }
        fn set(&self, account: &str, value: &str) -> Result<(), String> {
            let _ = self.parked.lock().unwrap().send(());
            let _ = self
                .released
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5));
            self.inner.set(account, value)
        }
        fn delete(&self, account: &str) -> Result<(), String> {
            self.inner.delete(account)
        }
    }

    /// 写密钥卡住时用户改了名：换链接的收尾不能拿旧快照把名字盖回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_link_edit_parked_on_the_keychain_keeps_a_rename_that_landed_meanwhile() {
        use std::sync::mpsc;

        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let addr_a = serve(move |_| ok_json(&first));
        let addr_b = serve(move |_| ok_json(&second));

        let (parked_tx, parked_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let gate = Arc::new(KeychainGate {
            inner: crate::secrets::MemoryStore::new(),
            parked: std::sync::Mutex::new(parked_tx),
            released: std::sync::Mutex::new(go_rx),
        });

        let data = tempfile::tempdir().unwrap();
        let mut state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr_a)).await.unwrap();
        // 从这次编辑起密钥写入才卡住：导入那次要正常写。
        state.secrets = gate.clone();
        let state = Arc::new(state);

        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            let url = url_for(addr_b);
            tokio::spawn(async move { edit_url(&state, &id, &url).await })
        };
        parked_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("编辑应当走到写密钥");
        rename(&state, &profile.id, "改过的名字").unwrap();
        go_tx.send(()).unwrap();

        let edited = task.await.unwrap().unwrap();
        assert_eq!(edited.name, "改过的名字");
        assert_eq!(
            state.store.get(&profile.id).unwrap().unwrap().name,
            "改过的名字",
            "写密钥期间改的名字被这次编辑的收尾盖回了旧值"
        );
        // 这次编辑自己拥有的字段照常落地。
        assert_eq!(edited.node_count, 1);
        assert_eq!(edited.sync_state, SyncState::Ok);
        assert!(state
            .store
            .read_raw(&profile.id)
            .unwrap()
            .unwrap()
            .contains("node-b"));
    }

    /// 写密钥卡住时这条配置被删掉：收尾不能把它写回清单，也不该把目录建回来，
    /// 更不能把自己刚写进钥匙串的那条密钥留下（`remove` 删的是它删那一刻的旧密钥）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_delete_while_the_link_edit_waits_on_the_keychain_leaves_nothing() {
        use std::sync::mpsc;

        let first = sample_config().to_string();
        let second = config_with_node("node-b").to_string();
        let addr_a = serve(move |_| ok_json(&first));
        let addr_b = serve(move |_| ok_json(&second));

        let (parked_tx, parked_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let gate = Arc::new(KeychainGate {
            inner: crate::secrets::MemoryStore::new(),
            parked: std::sync::Mutex::new(parked_tx),
            released: std::sync::Mutex::new(go_rx),
        });

        let data = tempfile::tempdir().unwrap();
        let mut state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr_a)).await.unwrap();
        state.secrets = gate.clone();
        let state = Arc::new(state);

        let task = {
            let state = state.clone();
            let id = profile.id.clone();
            let url = url_for(addr_b);
            tokio::spawn(async move { edit_url(&state, &id, &url).await })
        };
        parked_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("编辑应当走到写密钥");
        remove(&state, &profile.id).await.unwrap();
        go_tx.send(()).unwrap();

        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.code, "NOT_FOUND");
        assert!(
            state.store.list().unwrap().is_empty(),
            "删掉的配置不能被这次编辑写回来"
        );
        assert!(
            !state.store.raw_path(&profile.id).unwrap().exists(),
            "删掉的配置不该被这次编辑重建出目录"
        );
        assert!(
            state.secrets.get(&profile.id).unwrap().is_none(),
            "这次编辑写进钥匙串的密钥要收回，不能留一条没人认领的"
        );
    }

    /// 切换接管方式失败要把库里的值放回去：库里写着新模式、隧道却是断的，界面会一直
    /// 显示错的接管方式，用户再点连接还会按错的方式连。
    ///
    /// 测试环境起不来真隧道（没有 helper），只能先把连接状态摆成「正连着」——
    /// 见 connection.rs 的 `force_connected_for_tests`。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mode_switch_that_cannot_reconnect_puts_the_old_mode_back() {
        use crate::models::ConnectMode;
        use tauri::{Listener, Manager};

        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));

        let data = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_app();
        app.manage(AppState::for_tests(data.path().to_path_buf()));
        let profile = {
            let state = app.state::<AppState>();
            import_url(&state, &url_for(addr)).await.unwrap()
        };
        {
            // 旧模式用系统代理：这条断开路径在测试里走得通（代理层是 Noop），
            // 切到 TUN 之后的重连则必然失败（没有 helper）。
            let state = app.state::<AppState>();
            state
                .store
                .modify(&profile.id, |item| {
                    item.connect_mode = ConnectMode::SystemProxy;
                    true
                })
                .unwrap();
            state
                .connection
                .force_connected_for_tests(&profile.id, ConnectMode::SystemProxy);
        }

        let emitted = Arc::new(AtomicUsize::new(0));
        {
            let emitted = emitted.clone();
            app.listen(EVENT_PROFILES_CHANGED, move |_| {
                emitted.fetch_add(1, Ordering::SeqCst);
            });
        }

        let result = profile_set_connect_mode(
            app.handle().clone(),
            app.state::<AppState>(),
            profile.id.clone(),
            ConnectMode::Tun,
        )
        .await;

        let state = app.state::<AppState>();
        assert_eq!(
            state.store.get(&profile.id).unwrap().unwrap().connect_mode,
            ConnectMode::SystemProxy,
            "重连失败要把接管方式放回去，不能停在没连上的新模式上"
        );
        assert_eq!(
            emitted.load(Ordering::SeqCst),
            2,
            "写完新模式一条、回滚一条：界面两次都得收到，否则列表上一直挂着新模式"
        );
        assert!(
            !matches!(
                state.connection.snapshot().state,
                crate::connection::ConnectionState::Connected { .. }
            ),
            "重连没成功，状态不该停在已连接"
        );
        let snapshot = result.expect("连接失败应当折成失败快照，而不是命令层错误");
        assert!(
            matches!(
                snapshot.state,
                crate::connection::ConnectionState::Failed { .. }
            ),
            "连接失败应当折成失败快照交给界面：{:?}",
            snapshot.state
        );
    }

    // ---- 「读快照 → 等待窗口 → 写回」：把窗口停住的两个替身 ----
    //
    // 命令里那两段窗口在真机上是秒级的（控制口热切、断开），测试里得能停在半路，
    // 否则「并发写入被整条盖回」这个形状只能靠线程抢占去撞。

    /// 带分流规则的配置：有可改写的直连规则时 `assemble::scope_plan` 才会给出
    /// 「选择器 / 直连 / 代理」三件套，已连接时的热切才有得切。`extra_nodes` 用来
    /// 让两次拉取的 `node_count` 不同，好看出刷新到底有没有被盖回。
    fn config_with_scope_rule(extra_nodes: usize) -> serde_json::Value {
        let mut outbounds = vec![
            serde_json::json!({"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"}),
            serde_json::json!({"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443}),
            serde_json::json!({"type": "direct", "tag": "direct"}),
        ];
        for index in 0..extra_nodes {
            outbounds.push(serde_json::json!({
                "type": "vless",
                "tag": format!("node-extra-{index}"),
                "server": "x.example.com",
                "server_port": 443,
            }));
        }
        serde_json::json!({
            "outbounds": outbounds,
            "route": {"rules": [{"rule_set": ["geosite-cn"], "outbound": "direct"}], "final": "proxy"}
        })
    }

    /// 控制口替身：GET 读回当前选择，PUT 更新它，并**卡在 PUT 上**——放行前不回响应。
    ///
    /// `switch_scope` 的顺序是「GET 旧值（读不到也不管）→ PUT 目标 → GET 复核必须等于
    /// 目标」，所以 PUT 卡住时那次热切正好停在半路。放宽点：这是真机上控制口慢 / 内核
    /// 正忙的那一段。
    fn clash_server(
        target: &'static str,
    ) -> (
        std::net::SocketAddr,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let arrived_tx = std::sync::Mutex::new(arrived_tx);
        let release_rx = std::sync::Mutex::new(release_rx);
        let now = std::sync::Mutex::new("direct".to_string());
        let addr = serve(move |request| {
            let line = request.lines().next().unwrap_or_default();
            if line.starts_with("PUT ") {
                let _ = arrived_tx.lock().unwrap().send(());
                let _ = release_rx.lock().unwrap().recv();
                *now.lock().unwrap() = target.to_string();
                return status("204 No Content");
            }
            ok_json(&format!("{{\"now\":\"{}\"}}", now.lock().unwrap()))
        });
        (addr, arrived_rx, release_tx)
    }

    /// 运行时替身：把控制口地址交给连接层，并让 `stop()` 可以卡住（断开路径的窗口）。
    struct StallRuntime {
        clash: Option<(String, String)>,
        park_on_stop: std::sync::atomic::AtomicBool,
        parked: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
        released: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl crate::proxy_runtime::RuntimeProcess for StallRuntime {
        fn start(
            &self,
            _profile_id: &str,
            _config: &serde_json::Value,
            _clash_port: u16,
            _clash_secret: &str,
            _mixed_port: u16,
        ) -> Result<crate::proxy_runtime::StartedProxy, String> {
            Err("测试未配置代理运行时".into())
        }

        fn stop(&self) -> Result<(), String> {
            if self.park_on_stop.load(Ordering::SeqCst) {
                let _ = self.parked.lock().unwrap().send(());
                let _ = self.released.lock().unwrap().recv();
            }
            Ok(())
        }

        fn is_alive(&self) -> bool {
            false
        }

        fn clash_api(&self) -> Option<(String, String)> {
            self.clash.clone()
        }

        fn cleanup_stale(&self) {}
    }

    type StallHandle = (
        Arc<StallRuntime>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    );

    /// 造一个「连接层协作对象可替换」的 state：控制口指向 `clash`，`stop()` 可卡。
    fn stalling_state(
        data: &std::path::Path,
        clash: Option<std::net::SocketAddr>,
    ) -> (AppState, StallHandle) {
        let (parked_tx, parked_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let runtime = Arc::new(StallRuntime {
            clash: clash.map(|addr| (addr.to_string(), "test-secret".into())),
            park_on_stop: std::sync::atomic::AtomicBool::new(false),
            parked: std::sync::Mutex::new(parked_tx),
            released: std::sync::Mutex::new(release_rx),
        });
        let mut state = AppState::for_tests(data.to_path_buf());
        let session = Arc::new(veyl_tun::session::TunSession::new(veyl_tun::privilege::select()));
        let http = crate::fetch::client().expect("测试网络客户端可用");
        state.set_connection_for_tests(Arc::new(
            crate::connection::ConnectionManager::for_tests_with(
                session,
                http,
                runtime.clone(),
                Arc::new(crate::proxy::ProxyController::with_backend(
                    data,
                    Box::new(crate::connection::NoopProxyBackend),
                )),
            ),
        ));
        (state, (runtime, parked_rx, release_tx))
    }

    /// 热切流量范围卡在控制口上、这期间刷新落盘：收尾只准写 `traffic_scope`，
    /// 刷新的 `node_count` 不能被切换前那份快照盖回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scope_switch_parked_on_the_control_port_keeps_a_refresh_that_landed_meanwhile() {
        use crate::models::TrafficScope;
        use tauri::Manager;

        let one_node = config_with_scope_rule(0).to_string();
        let two_nodes = config_with_scope_rule(1).to_string();
        let swap = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let body_for_server = swap.clone();
        let feed = serve(move |_| {
            if body_for_server.load(Ordering::SeqCst) {
                ok_json(&two_nodes)
            } else {
                ok_json(&one_node)
            }
        });
        let (clash_addr, put_arrived, put_release) = clash_server("proxy");

        let data = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_app();
        let (state, _) = stalling_state(data.path(), Some(clash_addr));
        let profile = import_url(&state, &url_for(feed)).await.unwrap();
        let raw: serde_json::Value = serde_json::from_str(
            &state.store.read_raw(&profile.id).unwrap().unwrap(),
        )
        .unwrap();
        let plan = crate::assemble::scope_plan(&raw, TrafficScope::Smart);
        assert!(plan.supported(), "夹具要能热切，否则这条钉子钉不到窗口");
        state
            .connection
            .force_connected_for_tests(&profile.id, crate::models::ConnectMode::SystemProxy);
        state.connection.force_scope_for_tests(plan);
        app.manage(state);

        let handle = app.handle().clone();
        let switching = {
            let handle = handle.clone();
            let id = profile.id.clone();
            tokio::spawn(async move {
                profile_set_traffic_scope(
                    handle.clone(),
                    handle.state::<AppState>(),
                    id,
                    TrafficScope::Global,
                )
                .await
            })
        };
        put_arrived
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("已连接时应当热切到控制口");

        // 窗口里刷新落盘：这份配置有 2 个节点，收尾要是拿旧快照整条写回就会退回 1。
        swap.store(true, Ordering::SeqCst);
        let refreshed = refresh(handle.state::<AppState>().inner(), &profile.id)
            .await
            .unwrap();
        assert_eq!(refreshed.node_count, 2, "刷新本身应当落到 2 个节点");
        put_release.send(()).unwrap();

        switching.await.unwrap().unwrap();
        let stored = handle
            .state::<AppState>()
            .store
            .get(&profile.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.traffic_scope, TrafficScope::Global, "热切成功要落盘");
        assert_eq!(
            stored.node_count, 2,
            "刷新的 node_count 被切换前那份快照盖回去了"
        );
    }

    /// 切接管方式卡在断开上、这期间刷新落盘：失败回滚只准写 `connect_mode`，
    /// 刷新的 `node_count` 不能被整条写回盖回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mode_switch_parked_on_the_disconnect_keeps_a_refresh_that_landed_meanwhile() {
        use crate::models::ConnectMode;
        use tauri::Manager;

        let one_node = config_with_scope_rule(0).to_string();
        let two_nodes = config_with_scope_rule(1).to_string();
        let swap = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let body_for_server = swap.clone();
        let feed = serve(move |_| {
            if body_for_server.load(Ordering::SeqCst) {
                ok_json(&two_nodes)
            } else {
                ok_json(&one_node)
            }
        });

        let data = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_app();
        let (state, (runtime, stopped, resume)) = stalling_state(data.path(), None);
        let profile = import_url(&state, &url_for(feed)).await.unwrap();
        // 旧模式是系统代理：断开走代理那条路（数据目录里没有租约，直接成功），
        // 然后卡在 `runtime.stop()` 上——那就是「断开还没完成」的那几秒。
        state
            .store
            .modify(&profile.id, |item| {
                item.connect_mode = ConnectMode::SystemProxy;
                true
            })
            .unwrap();
        state
            .connection
            .force_connected_for_tests(&profile.id, ConnectMode::SystemProxy);
        runtime.park_on_stop.store(true, Ordering::SeqCst);
        app.manage(state);

        let handle = app.handle().clone();
        let switching = {
            let handle = handle.clone();
            let id = profile.id.clone();
            tokio::spawn(async move {
                profile_set_connect_mode(handle.clone(), handle.state::<AppState>(), id, ConnectMode::Tun)
                    .await
            })
        };
        stopped
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("断开应当走到 runtime.stop()");

        swap.store(true, Ordering::SeqCst);
        let refreshed = refresh(handle.state::<AppState>().inner(), &profile.id)
            .await
            .unwrap();
        assert_eq!(refreshed.node_count, 2, "刷新本身应当落到 2 个节点");
        resume.send(()).unwrap();

        let snapshot = switching.await.unwrap().unwrap();
        assert!(
            matches!(
                snapshot.state,
                crate::connection::ConnectionState::Failed { .. }
            ),
            "重连失败要如实报成失败快照：{:?}",
            snapshot.state
        );
        let stored = handle
            .state::<AppState>()
            .store
            .get(&profile.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.connect_mode,
            ConnectMode::SystemProxy,
            "重连失败要把接管方式放回去"
        );
        assert_eq!(
            stored.node_count, 2,
            "回滚把刷新刚落盘的 node_count 整条盖回去了"
        );
    }

    #[tokio::test]
    async fn detail_lists_nodes_without_their_credentials() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        let detail = detail(&state, &profile.id).unwrap();
        assert_eq!(detail.nodes.len(), 1);
        assert_eq!(detail.nodes[0].tag, "node-a");
        let json = serde_json::to_string(&detail).unwrap();
        assert!(!json.contains("server_port"));
    }

    fn profile_dirs(data: &std::path::Path) -> Vec<std::path::PathBuf> {
        match std::fs::read_dir(data.join("profiles")) {
            Ok(reader) => reader.filter_map(|entry| entry.ok()).map(|entry| entry.path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 名称不合格必须在装配与校验之前就拒绝——否则会留下一个没人认领的预览文件。
    #[tokio::test]
    async fn a_too_long_file_name_leaves_nothing_behind() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = source_dir
            .path()
            .join(format!("{}.json", "x".repeat(61)));
        std::fs::write(&source, sample_config().to_string()).unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let error = import_file(&state, &source.to_string_lossy())
            .await
            .unwrap_err();
        assert!(error.message.contains("名称最多"), "{}", error.message);
        assert!(state.store.list().unwrap().is_empty());
        assert!(profile_dirs(data.path()).is_empty(), "不该留下配置目录");
    }

    /// 密钥写不进去时不能留下任何东西：目录、预览、元数据都不该出现。
    #[tokio::test]
    async fn a_failed_secret_write_leaves_no_profile() {
        struct FailingStore;
        impl crate::secrets::SecretStore for FailingStore {
            fn get(&self, _account: &str) -> Result<Option<String>, String> {
                Err("boom".to_string())
            }
            fn set(&self, _account: &str, _value: &str) -> Result<(), String> {
                Err("boom".to_string())
            }
            fn delete(&self, _account: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let http = crate::fetch::client().unwrap();
        let session = Arc::new(veyl_tun::session::TunSession::new(veyl_tun::privilege::select()));
        let helper = Arc::new(veyl_tun::helper_update::HelperUpdater::new(session.backend()));
        let state = AppState {
            data_dir: data.path().to_path_buf(),
            sing_box: std::path::PathBuf::from("/nonexistent/sing-box"),
            store: Store::new(data.path()).unwrap(),
            secrets: Arc::new(FailingStore),
            connection: Arc::new(crate::connection::ConnectionManager::for_tests(
                session,
                http.clone(),
            )),
            helper,
            http,
            settings: crate::app_settings::SettingsStore::load(data.path()),
            sync_lock: tokio::sync::Mutex::new(()),
            shutdown_started: std::sync::atomic::AtomicBool::new(false),
        };

        let error = import_url(&state, &url_for(addr)).await.unwrap_err();
        assert!(error.message.contains("保存订阅链接失败"), "{}", error.message);
        assert!(state.store.list().unwrap().is_empty());
        assert!(profile_dirs(data.path()).is_empty(), "不该留下配置目录");
        assert!(
            !data.path().join("staging").exists()
                || std::fs::read_dir(data.path().join("staging")).unwrap().next().is_none(),
            "不该留下临时配置",
        );
    }

    #[cfg(unix)]
    fn install_failing_kernel(data: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        let bin = data.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = bin.join("sing-box");
        std::fs::write(&path, "#!/bin/sh\necho 'FATAL bad config' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// 刷新时新配置被内核拒绝：旧配置与旧预览都要原样保留。
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_kernel_check_keeps_the_previous_preview() {
        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        let runtime = state.store.runtime_path(&profile.id).unwrap();
        let before = std::fs::read_to_string(&runtime).unwrap();

        install_failing_kernel(data.path());
        let after = refresh(&state, &profile.id).await.unwrap();
        assert_eq!(after.sync_state, SyncState::Failed);
        assert!(after.sync_error.unwrap().contains("内核不认"));

        assert!(runtime.exists(), "刷新失败不该删掉上一次的预览");
        assert_eq!(std::fs::read_to_string(&runtime).unwrap(), before);
        assert!(state.store.read_raw(&profile.id).unwrap().is_some());
    }

    /// 在任意路径放一个假内核：生产安装里它在 `.app` 的 `Resources/runtime/`。
    #[cfg(unix)]
    fn install_kernel_at(path: &std::path::Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// 生产安装只有随包内核：导入时必须真的跑 `sing-box check`，
    /// 不能因为 `data_dir/bin` 不存在就退化成「未校验」。
    #[cfg(unix)]
    #[tokio::test]
    async fn import_checks_with_the_bundled_kernel() {
        let data = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let kernel = bundle.path().join("runtime").join("sing-box");
        install_kernel_at(&kernel, "exit 0");
        let mut state = AppState::for_tests(data.path().to_path_buf());
        state.sing_box = kernel;

        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        assert_eq!(profile.kernel_check, KernelCheck::Passed);
    }

    /// 随包内核拒绝的配置必须当场被拒，而不是拖到连接时才失败。
    #[cfg(unix)]
    #[tokio::test]
    async fn import_is_rejected_when_the_bundled_kernel_rejects_the_config() {
        let data = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let kernel = bundle.path().join("runtime").join("sing-box");
        install_kernel_at(&kernel, "echo 'FATAL bad config' >&2; exit 1");
        let mut state = AppState::for_tests(data.path().to_path_buf());
        state.sing_box = kernel;

        let body = sample_config().to_string();
        let addr = serve(move |_| ok_json(&body));
        let error = import_url(&state, &url_for(addr)).await.unwrap_err();
        assert_eq!(error.code, "KERNEL_CHECK_FAILED");
        assert!(error.reason.contains("bad config"), "{}", error.reason);
        assert!(state.store.list().unwrap().is_empty(), "被拒的配置不能落盘");
    }

    /// 升级后旧配置不该一直停在「未做内核校验」：启动补检通过就写回 passed。
    #[cfg(unix)]
    #[tokio::test]
    async fn startup_recheck_upgrades_profiles_imported_without_a_kernel() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let mut state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();
        assert_eq!(profile.kernel_check, KernelCheck::Unavailable);

        let bundle = tempfile::tempdir().unwrap();
        let kernel = bundle.path().join("runtime").join("sing-box");
        install_kernel_at(&kernel, "exit 0");
        state.sing_box = kernel;

        assert!(recheck_unchecked_profiles(&state).await);
        let stored = state.store.get(&profile.id).unwrap().unwrap();
        assert_eq!(stored.kernel_check, KernelCheck::Passed);
        assert!(
            !recheck_unchecked_profiles(&state).await,
            "已通过的不该重复写回"
        );
    }

    #[tokio::test]
    async fn a_file_import_keeps_its_original_name_for_display() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = source_dir.path().join("my-config.json");
        std::fs::write(&source, sample_config().to_string()).unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());

        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();
        assert_eq!(profile.name, "my-config");
        let detail = detail(&state, &profile.id).unwrap();
        assert_eq!(detail.source_label, "my-config.json", "展示的应是原文件名");
    }

    #[tokio::test]
    async fn a_corrupt_stored_config_is_an_error_not_zero_nodes() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        state.store.write_raw(&profile.id, "{broken").unwrap();
        let error = detail(&state, &profile.id).unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
        assert!(error.message.contains("读不出来"), "{}", error.message);
    }

    /// 打开详情页时恢复上次记住的节点；tag 已不存在时不显示幽灵节点。
    #[tokio::test]
    async fn detail_restores_the_remembered_node_and_drops_stale_tags() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        state
            .store
            .modify(&profile.id, |item| {
                item.current_node = Some("node-a".into());
                true
            })
            .unwrap();
        let detail_view = detail(&state, &profile.id).unwrap();
        assert_eq!(detail_view.selected_node.as_deref(), Some("node-a"));
        assert_eq!(state.connection.selected_node().as_deref(), Some("node-a"));

        state
            .store
            .modify(&profile.id, |item| {
                item.current_node = Some("gone".into());
                true
            })
            .unwrap();
        let detail_view = detail(&state, &profile.id).unwrap();
        // 记住的 tag 已失效：回退到配置默认节点（selector.default），而不是留空——
        // 界面高亮要与内核实际会用的节点一致。
        assert_eq!(detail_view.selected_node.as_deref(), Some("node-a"));
        assert_eq!(
            state.connection.selected_node().as_deref(),
            Some("node-a"),
            "失效的 tag 不能继续显示，但要回退到配置默认节点"
        );
    }

    /// 新导入、从未连接过的配置也要有选中节点：回退到配置默认，界面不空着。
    #[tokio::test]
    async fn detail_selects_the_config_default_before_any_connect() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        let detail_view = detail(&state, &profile.id).unwrap();
        assert_eq!(detail_view.selected_node.as_deref(), Some("node-a"));
        assert_eq!(state.connection.selected_node().as_deref(), Some("node-a"));
        // 回退值只用于高亮，不写「记住的节点」。
        assert_eq!(
            state
                .store
                .get(&profile.id)
                .unwrap()
                .unwrap()
                .current_node,
            None
        );
    }

    /// 未连接时点节点只记内存；命令层必须把选择写回对应的配置。
    #[tokio::test]
    async fn switching_a_node_remembers_it_on_the_profile() {
        let data = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_config(source_dir.path());
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_file(&state, &source.to_string_lossy()).await.unwrap();

        let snapshot = switch_node_for(&state, "node-a", &profile.id).await.unwrap();
        assert_eq!(snapshot.selected_node.as_deref(), Some("node-a"));
        assert_eq!(
            state
                .store
                .get(&profile.id)
                .unwrap()
                .unwrap()
                .current_node
                .as_deref(),
            Some("node-a")
        );

        let error = switch_node_for(&state, "missing", &profile.id)
            .await
            .unwrap_err();
        assert_eq!(error.code, "NODE_NOT_FOUND");
    }

    #[test]
    fn sync_errors_are_truncated_before_they_reach_the_ui() {
        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let mut profile = Profile {
            id: "p1".into(),
            name: "x".into(),
            source: ProfileSource::Subscription {
                host: "vpn.example.com".into(),
            },
            node_count: 1,
            last_synced_at: None,
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at: 0,
            kernel_check: KernelCheck::Passed,
            connect_mode: crate::models::ConnectMode::Tun,
            traffic_scope: crate::models::TrafficScope::Smart,
            current_node: None,
        };
        state.store.upsert(&profile).unwrap();

        let long = "错".repeat(500);
        let updated = mark_sync(&state, profile.clone(), SyncState::Failed, Some(long)).unwrap();
        let text = updated.sync_error.unwrap();
        assert!(text.chars().count() <= MAX_SYNC_ERROR_CHARS + 1, "{}", text.chars().count());
        assert!(text.ends_with('…'));

        profile.sync_error = None;
        let short = mark_sync(&state, profile, SyncState::Failed, Some("短".into())).unwrap();
        assert_eq!(short.sync_error.as_deref(), Some("短"));
    }

    /// 刷新到零节点：旧预览必须消失，不能和「0 个节点」并存。
    #[tokio::test]
    async fn refreshing_to_zero_nodes_drops_the_stale_preview() {
        let good = sample_config().to_string();
        let empty = serde_json::json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "route": {"final": "direct"}
        })
        .to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            let count = hits_clone.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                ok_json(&good)
            } else {
                ok_json(&empty)
            }
        });

        let data = tempfile::tempdir().unwrap();
        let state = AppState::for_tests(data.path().to_path_buf());
        let profile = import_url(&state, &url_for(addr)).await.unwrap();
        let runtime = state.store.runtime_path(&profile.id).unwrap();
        assert!(runtime.exists());

        let after = refresh(&state, &profile.id).await.unwrap();
        assert_eq!(after.node_count, 0);
        assert!(!runtime.exists(), "零节点不能留着上一次的预览");
    }
}

// ---------------------------------------------------------------------------
// 连接
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn connect(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<ConnectionSnapshot> {
    connect_profile(state.inner(), &id).await
}

/// 连当前选中的配置。菜单栏「连接」与主界面命令共用这一条路径。
pub async fn connect_active(state: &AppState) -> AppResult<ConnectionSnapshot> {
    let id = state.store.active_id()?.ok_or_else(|| {
        AppError::not_found("还没有选中配置").with_hint("打开主界面，选一套配置再连接。")
    })?;
    connect_profile(state, &id).await
}

pub async fn connect_profile(
    app_state: &AppState,
    id: &str,
) -> AppResult<ConnectionSnapshot> {
    let profile = app_state
        .store
        .get(id)?
        .ok_or_else(|| AppError::not_found("这套配置已经不存在了").with_hint("刷新列表。"))?;
    let raw = app_state.store.read_raw(id)?.ok_or_else(|| {
        AppError::new("CONFIG_MISSING", "找不到这套配置的内容")
            .with_hint("重新导入一次。")
    })?;
    prepare_selected_node_for_connect(app_state, id, &profile, &raw);
    match app_state.connection.connect(&profile, &raw).await {
        Ok(snapshot) => {
            if matches!(snapshot.state, ConnectionState::Connected { .. }) {
                remember_node(&app_state.store, id, snapshot.selected_node.as_deref());
            }
            Ok(snapshot)
        }
        Err(error) => {
            // 连接失败已经作为 `Failed` 状态发布给界面（含 reason / hint）；
            // 再抛一次错会让界面把同一段文案显示两遍。真正的命令层错误
            // （配置被删、上一次还没结束）才往上抛。
            let snapshot = app_state.connection.snapshot();
            if matches!(snapshot.state, crate::connection::ConnectionState::Failed { .. }) {
                Ok(snapshot)
            } else {
                Err(error)
            }
        }
    }
}

#[tauri::command]
pub async fn disconnect(state: State<'_, AppState>) -> AppResult<ConnectionSnapshot> {
    state.inner().connection.disconnect().await
}

/// 连接状态快照。先做一次轻量对账：以服务端快照为准修正本地缓存——
/// 隧道被外部停掉时翻回未连接，启动/IPC 抖动后内核其实在跑时接手为已连接。
/// 前端在「界面认为连着」或「最近有失败」时轮询这条命令（见 `App.tsx`）。
#[tauri::command]
pub async fn connection_status(state: State<'_, AppState>) -> AppResult<ConnectionSnapshot> {
    let store = state.inner().store.clone();
    let connection = Arc::clone(&state.inner().connection);
    // `reconcile` 会阻塞在特权探测上（上限 10 秒）；「当前选中配置」的文件
    // 读取也一起挪进阻塞线程，不给异步工作线程添 IO。
    let _ = tauri::async_runtime::spawn_blocking(move || {
        connection.reconcile(active_profile_raw(&store))
    })
    .await;
    Ok(state.inner().connection.snapshot())
}

/// 当前选中配置的 (id, 原始 JSON)：对账接手隧道时用来补连接上下文。
pub(crate) fn active_profile_raw(store: &Store) -> Option<(String, String)> {
    let id = store.active_id().ok().flatten()?;
    let raw = store.read_raw(&id).ok().flatten()?;
    Some((id, raw))
}

#[tauri::command]
pub async fn switch_node(
    state: State<'_, AppState>,
    tag: String,
    id: String,
) -> AppResult<ConnectionSnapshot> {
    switch_node_for(state.inner(), &tag, &id).await
}

/// 切节点并把实际选中的节点写回配置。未连接时用界面传入的 `id`；已连接时
/// 以真正连着的那套配置为准（界面可能正停在另一套配置的详情页，节点操作
/// 仍然作用在活的隧道上）。
pub async fn switch_node_for(
    state: &AppState,
    tag: &str,
    id: &str,
) -> AppResult<ConnectionSnapshot> {
    let target_id = match &state.connection.snapshot().state {
        ConnectionState::Connected { config_id, .. }
        | ConnectionState::Connecting { config_id } => config_id.clone(),
        _ => id.to_string(),
    };

    // 先按目标配置校验：未连接时管理器不会问内核，写进一个不存在的 tag
    // 会让界面和配置都停在幽灵节点上。
    let exists = state
        .store
        .read_raw(&target_id)?
        .map(|raw| config_node_tags(&raw).iter().any(|node| node == tag))
        .unwrap_or(false);
    if !exists {
        return Err(AppError::new("NODE_NOT_FOUND", "这套配置里没有这个节点")
            .with_hint("刷新配置后重新选择。"));
    }

    let snapshot = state.connection.switch_node(tag).await?;
    remember_node(&state.store, &target_id, snapshot.selected_node.as_deref());
    Ok(snapshot)
}
