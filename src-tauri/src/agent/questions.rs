//! AskUserQuestion 的一等通道：Claurst 的 `UserQuestionEvent` → Tauri 事件 → 回答回传。
//!
//! 语义（契约 2.16.0）：普通提问接受任何非空文本，空字符串表示跳过；
//! 升级确认卡（`core_upgrade_confirm`）是装包授权，仍必须逐字等于 options 之一。
//! 15 分钟未答由 Host 自动回空串；请求结束 / 取消 / 会话删除时清理，避免 oneshot 永远挂着。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use claurst_tools::UserQuestionEvent;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use super::app_handle;
use crate::claurst_session::events::{now, EV_ASK_USER_QUESTION};

/// 等用户回答的时限。
///
/// 首启那两个问题是产品主流程，5 分钟不够——用户去倒杯水回来就没了。
/// 但也不能永不超时：这一轮对话会一直挂着等一个 oneshot。
/// 15 分钟是「人可能离开」与「别把会话挂死」之间的折中。
/// 超时之后问题不会恢复——重启后的会话没有历史，答案传不回模型；
/// 那时的正确路径是重新发一条消息让 AI 再问一遍。
const ANSWER_TIMEOUT_MS: i64 = 15 * 60 * 1000;

fn not_pending() -> (String, String) {
    ("question_not_pending".into(), "问题不存在或已回答".into())
}

struct PendingQuestion {
    session_id: String,
    request_id: String,
    question: String,
    options: Vec<String>,
    created_at: i64,
    reply: Option<oneshot::Sender<String>>,
    /// UI 用来渲染专用卡片（当前只有 `core_upgrade_confirm`）。
    kind: Option<String>,
    details: Option<Value>,
    default_index: Option<u32>,
    /// 升级确认绑定：同意一次只对这一个版本 + 产物哈希有效。
    target_version: Option<String>,
    artifact_sha256: Option<String>,
}

/// 带专用卡片信息的提问（目前只有 AI 代劳升级）。
pub struct QuestionExtras {
    pub kind: &'static str,
    pub details: Value,
    pub default_index: u32,
    pub target_version: Option<String>,
    pub artifact_sha256: Option<String>,
}

fn pending() -> &'static Mutex<HashMap<String, PendingQuestion>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingQuestion>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 已被取消的请求。取消可能早于提问登记：登记阶段据此直接回空串，
/// 不再留下一张无人可答的卡片。请求收尾时清掉。
fn cancelled_requests() -> &'static Mutex<HashSet<String>> {
    static CANCELLED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    CANCELLED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 提问卡片上的固定入口回传的原文。中文界面逐字发这一句；与前端 `EXPLAIN_ANSWER` 一致。
pub const EXPLAIN_ANSWER: &str = "解释这个设置的含义";

/// 英文界面的同一句固定入口。批次 2 起前端按界面语言回传，Host 两边都认。
pub const EXPLAIN_ANSWER_EN: &str = "Explain what this setting means";

/// 是不是「解释这个设置的含义」。**两种语言的原文都算**，前后空白不算内容。
pub fn is_explain_answer(answer: &str) -> bool {
    let trimmed = answer.trim();
    trimmed == EXPLAIN_ANSWER || trimmed == EXPLAIN_ANSWER_EN
}

/// 节点来源那一问的规范选项。**只认这一串，逐字相等**。
///
/// 曾经用「答案包含『默认节点』」判断，模型问「不使用默认节点」、用户选了它，
/// 也会被记成同意——门槛形同虚设。问题里没给这个规范选项的，一律不算。
const SEED_OPTION: &str = "Veyl 免费节点（仅供试用）";

/// 这次回答算不算「同意用默认节点」：问题确实给了规范选项，且用户选的正是它。
fn grants_seed_consent(options: &[String], answer: &str) -> bool {
    options.iter().any(|option| option == SEED_OPTION) && answer.trim() == SEED_OPTION
}

/// 用户已明确选择默认节点的记录，键是 (session_id, request_id)。
///
/// 只为一件事存在：挡住绕开提示词、直接 `ConfigCreate(source:"seed")` 的路径。
/// 请求结束就清掉——下一个请求要重新问，用户没答过就不能用我们的服务器。
fn seed_consents() -> &'static Mutex<HashSet<(String, String)>> {
    static CONSENTS: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    CONSENTS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_seed_consent(session_id: &str, request_id: &str) {
    seed_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((session_id.to_string(), request_id.to_string()));
}

/// 用户点了「解释这个设置的含义」、还没做真实选择的记录，键是 (session_id, request_id)。
///
/// 确认卡（创建 / 取消）上也有这个入口；模型若把解释当成「创建」，用户点一次解释
/// 就会多出一套配置。这里保存「解释过、还没选」的状态，由 `ConfigCreate` 拒绝建配置。
/// 同一请求里任何其它回答都视为真实选择并清掉；请求结束一并清理，不跨请求泄漏。
fn explain_pendings() -> &'static Mutex<HashSet<(String, String)>> {
    static PENDINGS: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    PENDINGS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_explain_pending(session_id: &str, request_id: &str, pending: bool) {
    let key = (session_id.to_string(), request_id.to_string());
    let mut guard = explain_pendings()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if pending {
        guard.insert(key);
    } else {
        guard.remove(&key);
    }
}

/// 本请求里用户是否刚点过「解释这个设置的含义」、还没做真实选择。
pub fn explain_pending(session_id: &str, request_id: &str) -> bool {
    explain_pendings()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&(session_id.to_string(), request_id.to_string()))
}

/// 本请求里用户是否明确选过「Veyl 免费节点（仅供试用）」。
pub fn seed_consent_granted(session_id: &str, request_id: &str) -> bool {
    seed_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&(session_id.to_string(), request_id.to_string()))
}

/// 升级确认的一次性同意：`(session_id, request_id, target_version, artifact_sha256)`。
///
/// 换版本或换产物必须重新确认——模型不能拿上一次的同意去装另一个包。
fn upgrade_consents() -> &'static Mutex<HashSet<(String, String, String, String)>> {
    static CONSENTS: OnceLock<Mutex<HashSet<(String, String, String, String)>>> = OnceLock::new();
    CONSENTS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_upgrade_consent(session_id: &str, request_id: &str, target: &str, sha: &str) {
    upgrade_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((
            session_id.to_string(),
            request_id.to_string(),
            target.to_string(),
            sha.to_ascii_lowercase(),
        ));
}

pub fn upgrade_consent_granted(
    session_id: &str,
    request_id: &str,
    target: &str,
    sha: &str,
) -> bool {
    upgrade_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&(
            session_id.to_string(),
            request_id.to_string(),
            target.to_string(),
            sha.to_ascii_lowercase(),
        ))
}

/// 取走并删除一次性同意。建任务时只消费一次，第二次升级必须重新确认。
pub fn consume_upgrade_consent(
    session_id: &str,
    request_id: &str,
    target: &str,
    sha: &str,
) -> bool {
    upgrade_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&(
            session_id.to_string(),
            request_id.to_string(),
            target.to_string(),
            sha.to_ascii_lowercase(),
        ))
}

/// 确认卡的卡片类型：只认 options 里的原文，不接受自由文本。
const CONFIRM_CARD_KINDS: [&str; 4] = [
    "core_upgrade_confirm",
    "config_set_mode_confirm",
    "issue_submit_confirm",
    "node_rotate_confirm",
];
const SWITCH_OPTION: &str = "切换";

/// 接管方式确认的一次性同意：`(session_id, request_id, config_id, mode)`。
/// 换配置或换方式必须重新确认。
fn mode_consents() -> &'static Mutex<HashSet<(String, String, String, String)>> {
    static CONSENTS: OnceLock<Mutex<HashSet<(String, String, String, String)>>> = OnceLock::new();
    CONSENTS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_mode_consent(session_id: &str, request_id: &str, config_id: &str, mode: &str) {
    mode_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((
            session_id.to_string(),
            request_id.to_string(),
            config_id.to_string(),
            mode.to_string(),
        ));
}

/// 取走并删除一次性同意：同一次同意不能用在第二次切换上。
pub fn consume_mode_consent(
    session_id: &str,
    request_id: &str,
    config_id: &str,
    mode: &str,
) -> bool {
    mode_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&(
            session_id.to_string(),
            request_id.to_string(),
            config_id.to_string(),
            mode.to_string(),
        ))
}

/// 收到 Claurst 的提问：登记 pending、发事件、启动超时。
pub fn register(session_id: &str, request_id: &str, event: UserQuestionEvent) {
    register_with(session_id, request_id, event, None);
}

/// 同 `register`，但可以带专用卡片（kind/details/默认焦点）与升级绑定信息。
pub fn register_with(
    session_id: &str,
    request_id: &str,
    event: UserQuestionEvent,
    extras: Option<QuestionExtras>,
) {
    let options = event.options.clone().unwrap_or_default();
    if options.is_empty() {
        // 正常路径由 AskUserQuestionGuard 拦成 INVALID_ARGUMENT；这里只做防御，不发事件。
        log::warn!("AskUserQuestion 收到空 options，按跳过处理");
        let _ = event.reply_tx.send(String::new());
        return;
    }

    let question_id = format!("q_{}_{:08x}", now_ms(), rand::random::<u32>());
    let created_at = now_ms();
    let expires_at = created_at + ANSWER_TIMEOUT_MS;

    let (kind, details, default_index, target_version, artifact_sha256) = match extras {
        Some(extras) => (
            Some(extras.kind.to_string()),
            Some(extras.details),
            Some(extras.default_index),
            extras.target_version,
            extras.artifact_sha256,
        ),
        None => (None, None, None, None, None),
    };

    {
        let mut guard = pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(
            question_id.clone(),
            PendingQuestion {
                session_id: session_id.to_string(),
                request_id: request_id.to_string(),
                question: event.question.clone(),
                options: options.clone(),
                created_at,
                reply: Some(event.reply_tx),
                kind: kind.clone(),
                details: details.clone(),
                default_index,
                target_version,
                artifact_sha256,
            },
        );
    }

    // 取消可能早于这次登记：先入表再查，取消那边要么扫到这一条、要么我们先看到标记，
    // 两个方向都能作废，不会留下没人能答的 pending。
    let cancelled = cancelled_requests()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(request_id);
    if cancelled {
        settle(&question_id, String::new());
        return;
    }

    let mut payload = json!({
        "contract_version": crate::runtime::EVENT_CONTRACT_VERSION,
        "session_id": session_id,
        "request_id": request_id,
        "question_id": question_id,
        "question": event.question,
        "options": options,
        "created_at": created_at,
        "expires_at": expires_at,
        "emitted_at": now(),
    });
    if let Some(kind) = &kind {
        payload["kind"] = json!(kind);
    }
    if let Some(details) = details {
        payload["details"] = details;
    }
    if let Some(index) = default_index {
        payload["default_index"] = json!(index);
    }
    app_handle::emit(EV_ASK_USER_QUESTION, payload);

    let timeout_id = question_id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(ANSWER_TIMEOUT_MS as u64)).await;
        if settle(&timeout_id, String::new()) {
            log::info!("用户问题 {timeout_id} 超时，自动跳过");
        }
    });
}

/// 取出并移除一个 pending，向等待方发送答案（空串 = 跳过）。
fn take(question_id: &str) -> Option<PendingQuestion> {
    pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(question_id)
}

fn settle(question_id: &str, answer: String) -> bool {
    let Some(mut question) = take(question_id) else {
        return false;
    };
    if let Some(tx) = question.reply.take() {
        let _ = tx.send(answer);
    }
    true
}

/// UI 回答。普通提问接受任何非空文本，空串 = 跳过；
/// `core_upgrade_confirm` 只认 options 里的原文。
///
/// **只认内存里的 pending。** 进程重启后 pending 就没了——这是刻意的：
/// 恢复出来的问题即使能显示，答案也传不回模型（那一轮对话已经结束，
/// oneshot 与消息历史都不在了）。重启后的正确路径是重新发一条消息，
/// 让 AI 重新问一遍。
pub fn reply(session_id: &str, question_id: &str, answer: &str) -> Result<(), (String, String)> {
    let matched = {
        let guard = pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(question_id) {
            None => None,
            Some(question) if question.session_id != session_id => {
                return Err(not_pending());
            }
            Some(question) => Some((
                question.options.clone(),
                question.request_id.clone(),
                question.kind.clone(),
                question.target_version.clone(),
                question.artifact_sha256.clone(),
            )),
        }
    };

    let Some((options, request_id, kind, target_version, artifact_sha256)) = matched else {
        return Err(not_pending());
    };
    // 装包授权 / 断线切换 / 公开上报不能靠打字确认：卡片上的选项才是唯一的「同意」。
    let confirm_card = kind
        .as_deref()
        .is_some_and(|kind| CONFIRM_CARD_KINDS.contains(&kind));
    let skipping = answer.trim().is_empty();
    if confirm_card && !skipping && !options.iter().any(|option| option == answer) {
        return Err((
            "answer_not_in_options".into(),
            "确认卡只能逐字选择给定选项".into(),
        ));
    }
    let answer = if skipping {
        String::new()
    } else {
        answer.to_string()
    };

    // 先认领、再记账、最后送通道。
    //
    // take 是原子的：并发的第二个回答在这里拿到 None，什么都还没记，直接报不存在。
    // 反过来（先记账、settle 失败再回滚）会让第二个回答把第一个刚记的同意删掉。
    let Some(mut question) = take(question_id) else {
        return Err(not_pending());
    };
    // 记账在送通道之前：模型收到答案就会继续跑，可能立刻调 ConfigCreate。
    // 「解释这个设置的含义」不是选择；空回答（跳过 / 超时兜底）也不算做了选择，
    // 保持原状，否则模型可以把跳过当成默认值去建配置。
    let trimmed = answer.trim();
    if is_explain_answer(trimmed) {
        record_explain_pending(session_id, &request_id, true);
    } else if !trimmed.is_empty() {
        record_explain_pending(session_id, &request_id, false);
    }
    let granted = grants_seed_consent(&options, &answer);
    if granted {
        record_seed_consent(session_id, &request_id);
    }
    // 升级确认只认逐字「升级」，并且绑定本次的目标版本与产物哈希。
    let upgrade_granted =
        confirm_card && answer == "升级" && target_version.is_some() && artifact_sha256.is_some();
    if let (true, Some(target), Some(sha)) = (upgrade_granted, &target_version, &artifact_sha256) {
        record_upgrade_consent(session_id, &request_id, target, sha);
    }
    // 接管方式确认只认逐字「切换」，绑定本次的配置与目标方式。
    if kind.as_deref() == Some("config_set_mode_confirm") && answer == SWITCH_OPTION {
        if let Some(details) = question.details.as_ref() {
            if let (Some(config_id), Some(mode)) = (
                details.get("config_id").and_then(Value::as_str),
                details.get("mode").and_then(Value::as_str),
            ) {
                record_mode_consent(session_id, &request_id, config_id, mode);
            }
        }
    }
    if let Some(tx) = question.reply.take() {
        let _ = tx.send(answer.clone());
    }
    if !answer.is_empty() {
        record_user_answer(session_id, &answer);
    }
    Ok(())
}

/// 回答落库，只作聊天历史。
///
/// 答案已经通过工具结果送回模型，写库是给重启后的聊天记录用的，不会再喂一遍。
/// 在成功认领这条问题之后写：认领失败说明它已被别处处理（超时 / 取消 / 请求结束），
/// 那条答案根本没送到模型，不该出现在历史里。
fn record_user_answer(session_id: &str, answer: &str) {
    let Some(store) = crate::store::global() else {
        return;
    };
    let conn = store.conn();
    if let Err(error) = crate::store::chat::append_message(
        &conn,
        &crate::store::chat::new_message_id(),
        session_id,
        "user",
        answer,
        None,
    ) {
        log::warn!("AskUserQuestion 的回答没写进聊天历史：{error}");
    }
}

/// 当前 session 未回答的问题（同一进程内重连用）。
///
/// 只读内存：跨进程不做恢复，理由见 [`reply`]。
pub fn list_pending(session_id: &str) -> Value {
    let guard = pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut entries: Vec<(&String, &PendingQuestion)> = guard
        .iter()
        .filter(|(_, question)| question.session_id == session_id)
        .collect();
    entries.sort_by_key(|(_, question)| question.created_at);
    let items: Vec<Value> = entries
        .into_iter()
        .map(|(question_id, question)| {
            json!({
                "question_id": question_id,
                "session_id": question.session_id,
                "request_id": question.request_id,
                "question": question.question,
                "options": question.options,
                "created_at": question.created_at,
                "expires_at": question.created_at + ANSWER_TIMEOUT_MS,
                "kind": question.kind,
                "details": question.details,
                "default_index": question.default_index,
            })
        })
        .collect();
    json!({ "questions": items })
}

/// 请求被取消：**立刻**作废该请求下未回答的问题，并把请求标记成「已取消」。
///
/// 不能等请求收尾再作废：非 Anthropic provider 的工具执行不与取消令牌竞速，
/// 问题还挂在 oneshot 上时这一轮永远走不到收尾，`ai-request-end` 也就永远不来
/// （契约 `events.md` §4.8.4）。作废动作是「回空字符串再移除」，工具侧按
/// 「用户跳过」正常返回，循环下一轮就能看到取消。
///
/// 幂等：与 [`reply`] 争同一张 pending 表，谁先认领谁生效，另一个什么都不做。
/// 取消后登记的问题由 [`register_with`] 直接回空串，不产生事件。
pub fn cancel_request(request_id: &str) {
    cancelled_requests()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(request_id.to_string());
    let ids: Vec<String> = {
        let guard = pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .filter(|(_, question)| question.request_id == request_id)
            .map(|(id, _)| id.clone())
            .collect()
    };
    for id in ids {
        settle(&id, String::new());
    }
    clear_request_markers(request_id);
}

/// 清掉某个请求的一次性同意与解释标记。
///
/// 只按 `request_id` 过滤：它不是会话内的序号，而是全局唯一的
/// （`req_<纳秒>_<序号>`），所以不用再带 `session_id`。
fn clear_request_markers(request_id: &str) {
    seed_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(_, request)| request.as_str() != request_id);
    upgrade_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(_, request, _, _)| request.as_str() != request_id);
    mode_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(_, request, _, _)| request.as_str() != request_id);
    explain_pendings()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(_, request)| request.as_str() != request_id);
}

/// 请求结束 / 取消：把该请求下未答的问题作废。
pub fn cleanup_request(session_id: &str, request_id: &str) {
    let ids: Vec<String> = {
        let guard = pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .filter(|(_, question)| {
                question.session_id == session_id && question.request_id == request_id
            })
            .map(|(id, _)| id.clone())
            .collect()
    };
    for id in ids {
        settle(&id, String::new());
    }
    clear_request_markers(request_id);
    cancelled_requests()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(request_id);
}

/// 会话删除：作废该会话所有未答问题。
pub fn cleanup_session(session_id: &str) {
    let ids: Vec<String> = {
        let guard = pending()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .filter(|(_, question)| question.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect()
    };
    for id in ids {
        settle(&id, String::new());
    }
    seed_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(session, _)| session.as_str() != session_id);
    upgrade_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(session, _, _, _)| session.as_str() != session_id);
    mode_consents()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(session, _, _, _)| session.as_str() != session_id);
    explain_pendings()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(session, _)| session.as_str() != session_id);
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    use tokio::sync::oneshot;

    fn event(question: &str, options: &[&str]) -> (UserQuestionEvent, oneshot::Receiver<String>) {
        let (tx, rx) = oneshot::channel();
        (
            UserQuestionEvent {
                question: question.to_string(),
                options: Some(options.iter().map(|option| option.to_string()).collect()),
                reply_tx: tx,
            },
            rx,
        )
    }

    #[tokio::test]
    async fn a_live_question_is_listed_and_its_answer_reaches_the_tool() {
        let (event, rx) = event(
            "你主要想用它做什么？",
            &["仅使用网页浏览网站", "APP 也需要使用 VPN"],
        );
        register("ses_live", "req_live", event);

        let listed = list_pending("ses_live");
        let items = listed["questions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["question"], "你主要想用它做什么？");
        let question_id = items[0]["question_id"].as_str().unwrap().to_string();

        reply("ses_live", &question_id, "APP 也需要使用 VPN").unwrap();
        assert_eq!(rx.await.unwrap(), "APP 也需要使用 VPN");
        assert!(list_pending("ses_live")["questions"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    /// 进程重启后内存是空的：`list_pending` 必须返回空数组。
    ///
    /// 这是**现在的正确行为**——跨进程不恢复，重启后由「重新发一条消息」
    /// 让 AI 重新提问。从数据库翻旧问题没有意义：答案传不回模型。
    #[tokio::test]
    async fn pending_questions_do_not_survive_a_restart() {
        assert!(list_pending("ses_after_restart")["questions"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(reply("ses_after_restart", "q_whatever", "A").is_err());
    }

    /// 全进程的库（正式启动时由 `lib.rs` 装）。
    ///
    /// `install_global` 先到先得：别的测试模块可能已经装过自己的内存库，
    /// 那就用它的——`reply` 落库写的是 `global()`，读必须读同一个。
    fn test_store() -> std::sync::Arc<crate::store::Store> {
        static STORE: OnceLock<std::sync::Arc<crate::store::Store>> = OnceLock::new();
        crate::store::install_global(
            STORE
                .get_or_init(|| {
                    std::sync::Arc::new(
                        crate::store::Store::open_in_memory().expect("内存库打不开"),
                    )
                })
                .clone(),
        );
        crate::store::global().expect("全局库已装").clone()
    }

    /// 一条 `role = "user"` 的回答记录（没有就别返回空）。
    fn answer_rows(session_id: &str) -> Vec<crate::store::chat::ChatMessage> {
        let store = test_store();
        let conn = store.conn();
        crate::store::chat::messages(&conn, session_id)
            .expect("读聊天记录")
            .into_iter()
            .filter(|message| message.role == "user")
            .collect()
    }

    /// 普通提问是自由文本：用户想补充说明时不该被选项卡住。
    #[tokio::test]
    async fn a_free_text_answer_is_accepted_and_reaches_the_tool() {
        test_store();
        let (event, rx) = event("你主要想用它做什么？", &["仅浏览网页", "APP 也要用"]);
        register("ses_free", "req_free", event);
        let id = list_pending("ses_free")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_free", &id, "上班要查资料，手机上也要刷视频").unwrap();
        assert_eq!(rx.await.unwrap(), "上班要查资料，手机上也要刷视频");
        assert!(
            list_pending("ses_free")["questions"]
                .as_array()
                .unwrap()
                .is_empty(),
            "回答之后问题必须消失"
        );

        let rows = answer_rows("ses_free");
        assert_eq!(rows.len(), 1, "回答落库恰好一条：{rows:?}");
        assert_eq!(rows[0].content, "上班要查资料，手机上也要刷视频");
        assert!(rows[0].tool.is_none());
        cleanup_request("ses_free", "req_free");
    }

    /// 装包授权不能靠自由文本：卡片上的选项才是唯一的「同意」。
    #[tokio::test]
    async fn the_upgrade_card_still_rejects_free_text() {
        test_store();
        let (event, _rx) = event("是否升级？", &["升级", "取消"]);
        register_with(
            "ses_up_free",
            "req_up_free",
            event,
            Some(QuestionExtras {
                kind: "core_upgrade_confirm",
                details: json!({}),
                default_index: 1,
                target_version: Some("1.15.0".into()),
                artifact_sha256: Some("ab".into()),
            }),
        );
        let id = list_pending("ses_up_free")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        let error = reply("ses_up_free", &id, "那就升吧").unwrap_err();
        assert_eq!(error.0, "answer_not_in_options");
        assert_eq!(
            list_pending("ses_up_free")["questions"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "被拒绝的回答不能让问题消失"
        );
        assert!(
            answer_rows("ses_up_free").is_empty(),
            "没送出去的答案不能落库"
        );
        cleanup_request("ses_up_free", "req_up_free");
    }

    /// 轮换密码确认卡同样只认逐字选项。
    #[tokio::test]
    async fn the_node_rotate_card_still_rejects_free_text() {
        test_store();
        let (event, _rx) = event("要更换连接密码吗？", &["更换", "取消"]);
        register_with(
            "ses_rot_free",
            "req_rot_free",
            event,
            Some(QuestionExtras {
                kind: "node_rotate_confirm",
                details: json!({}),
                default_index: 1,
                target_version: None,
                artifact_sha256: None,
            }),
        );
        let id = list_pending("ses_rot_free")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        let error = reply("ses_rot_free", &id, "换吧").unwrap_err();
        assert_eq!(error.0, "answer_not_in_options");
        cleanup_request("ses_rot_free", "req_rot_free");
    }

    /// 自由作答不授予默认节点同意：同意必须逐字选中规范选项。
    #[tokio::test]
    async fn free_text_does_not_grant_seed_consent() {
        let (event, _rx) = event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
        register("ses_seed_free", "req_seed_free", event);
        let id = list_pending("ses_seed_free")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_seed_free", &id, "先用你们的试试").unwrap();
        assert!(!seed_consent_granted("ses_seed_free", "req_seed_free"));
        cleanup_request("ses_seed_free", "req_seed_free");
    }

    /// 卡片上的「解释这个设置的含义」也是自由文本，不是同意。
    ///
    /// 固定入口的答案必须逐字等于规范项才算同意；同一请求里紧接着选中规范项时，
    /// 同意要正常记下来——证明前一条只是没被误记，不是把同意吞掉了。
    #[tokio::test]
    async fn explain_answer_does_not_grant_seed_consent() {
        let options = ["Veyl 免费节点（仅供试用）", "其它节点"];

        let (first, _rx) = event("节点从哪来？", &options);
        register("ses_seed_explain", "req_seed_explain", first);
        let id = list_pending("ses_seed_explain")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_seed_explain", &id, "解释这个设置的含义").unwrap();
        assert!(
            !seed_consent_granted("ses_seed_explain", "req_seed_explain"),
            "「解释这个设置的含义」只是自由文本，不能记成同意"
        );

        let (second, _rx) = event("节点从哪来？", &options);
        register("ses_seed_explain", "req_seed_explain", second);
        let id = list_pending("ses_seed_explain")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_seed_explain", &id, "Veyl 免费节点（仅供试用）").unwrap();
        assert!(
            seed_consent_granted("ses_seed_explain", "req_seed_explain"),
            "紧接着逐字选中规范项必须记成同意"
        );
        cleanup_request("ses_seed_explain", "req_seed_explain");
    }

    /// 两条提交路径（点选项 / 输入框回车）同时回答同一条问题：只有一个能认领，
    /// 认领失败的那个不能把赢家刚记下的同意删掉。
    ///
    /// 跑多轮是为了让「输家回滚晚于赢家记账」的交错一定出现一次——单轮有概率躲过去。
    #[tokio::test]
    async fn concurrent_answers_do_not_revoke_the_consent_that_was_granted() {
        for round in 0..8 {
            let session = format!("ses_race_{round}");
            let request = format!("req_race_{round}");
            let (event, rx) = event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
            register(&session, &request, event);
            let id = list_pending(&session)["questions"][0]["question_id"]
                .as_str()
                .unwrap()
                .to_string();

            let barrier = std::sync::Barrier::new(2);
            let results: Vec<Result<(), (String, String)>> = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..2)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            reply(&session, &id, SEED_OPTION)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| handle.join().expect("线程不该 panic"))
                    .collect()
            });

            assert_eq!(
                results.iter().filter(|result| result.is_ok()).count(),
                1,
                "第 {round} 轮：只能有一个回答被接受：{results:?}"
            );
            let rejected = results
                .iter()
                .find_map(|result| result.as_ref().err())
                .expect("另一个必须被拒");
            assert_eq!(rejected.0, "question_not_pending");
            assert!(
                seed_consent_granted(&session, &request),
                "第 {round} 轮：赢家记下的同意不能被输家的回滚删掉"
            );
            assert_eq!(rx.await.unwrap(), SEED_OPTION);
            cleanup_request(&session, &request);
        }
    }

    /// 跳过（空串）不落库：历史里只该有用户真说过的话。
    #[tokio::test]
    async fn skipping_a_question_is_not_written_to_history() {
        test_store();
        let (event, _rx) = event("选一个", &["A", "B"]);
        register("ses_skip_store", "req_skip_store", event);
        let id = list_pending("ses_skip_store")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_skip_store", &id, "").unwrap();
        assert!(answer_rows("ses_skip_store").is_empty());
        cleanup_request("ses_skip_store", "req_skip_store");
    }

    /// 选了「Veyl 免费节点（仅供试用）」才留下同意记录，且只对当前请求有效。
    #[tokio::test]
    async fn choosing_the_default_nodes_grants_consent_until_the_request_ends() {
        let (event, _rx) = event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
        register("ses_seed", "req_seed", event);
        let id = list_pending("ses_seed")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert!(!seed_consent_granted("ses_seed", "req_seed"));
        reply("ses_seed", &id, "Veyl 免费节点（仅供试用）").unwrap();
        assert!(seed_consent_granted("ses_seed", "req_seed"));
        assert!(
            !seed_consent_granted("ses_seed", "req_other"),
            "同意只属于当前请求"
        );

        cleanup_request("ses_seed", "req_seed");
        assert!(
            !seed_consent_granted("ses_seed", "req_seed"),
            "请求结束后必须清掉：下一次要重新问"
        );
    }

    #[tokio::test]
    async fn choosing_own_nodes_does_not_grant_consent() {
        let (event, _rx) = event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
        register("ses_own", "req_own", event);
        let id = list_pending("ses_own")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_own", &id, "其它节点").unwrap();
        assert!(!seed_consent_granted("ses_own", "req_own"));
        cleanup_request("ses_own", "req_own");
    }

    /// 解释入口的回传不是选择：先记「等解释后选择」，真实回答再清掉。
    ///
    /// `request_id` 在生产里全局唯一（`req_<纳秒>_<序号>`），`clear_request_markers`
    /// 也只按它过滤——各用例必须用互不相同的 `request_id`。跨会话共用同一个
    /// 会让一个用例的 `cleanup_request` 清掉另一个用例刚记下的标记。
    #[tokio::test]
    async fn explaining_a_setting_marks_a_pending_explanation() {
        let (event, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain", "req_explain_once", event);
        let id = list_pending("ses_explain")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert!(!explain_pending("ses_explain", "req_explain_once"));
        reply("ses_explain", &id, EXPLAIN_ANSWER).unwrap();
        assert!(explain_pending("ses_explain", "req_explain_once"));
        assert!(
            !explain_pending("ses_explain", "req_other"),
            "只属于当前请求"
        );

        cleanup_request("ses_explain", "req_explain_once");
    }

    /// 中英两种解释原文都触发解释语义，都不算真实选择、也不构成节点同意。
    #[tokio::test]
    async fn both_language_explain_answers_mark_a_pending_explanation() {
        for (session, answer) in [
            ("ses_explain_zh", EXPLAIN_ANSWER),
            ("ses_explain_en", EXPLAIN_ANSWER_EN),
            ("ses_explain_en_spaced", "  Explain what this setting means  "),
        ] {
            // 每轮自己的 request_id：与其它用例共用会在并发跑时被对方的 cleanup 清掉。
            let request = format!("req_{session}");
            let (event, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
            register(session, &request, event);
            let id = list_pending(session)["questions"][0]["question_id"]
                .as_str()
                .unwrap()
                .to_string();

            assert!(!explain_pending(session, &request));
            reply(session, &id, answer).unwrap();
            assert!(
                explain_pending(session, &request),
                "{answer:?} 应触发解释语义"
            );
            assert!(
                !seed_consent_granted(session, &request),
                "解释不是节点来源同意"
            );

            cleanup_request(session, &request);
        }
    }

    #[test]
    fn explain_answer_matching_is_exact_apart_from_surrounding_space() {
        assert!(is_explain_answer(EXPLAIN_ANSWER));
        assert!(is_explain_answer(EXPLAIN_ANSWER_EN));
        assert!(is_explain_answer("  解释这个设置的含义  "));
        assert!(!is_explain_answer("解释一下这个设置"));
        assert!(!is_explain_answer("Explain this setting"));
        assert!(!is_explain_answer(""));
    }

    #[tokio::test]
    async fn a_real_answer_clears_the_pending_explanation() {
        let (question, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain_done", "req_explain_done", question);
        let id = list_pending("ses_explain_done")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_explain_done", &id, EXPLAIN_ANSWER).unwrap();
        assert!(explain_pending("ses_explain_done", "req_explain_done"));

        let (question, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain_done", "req_explain_done", question);
        let id = list_pending("ses_explain_done")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_explain_done", &id, "TUN 模式").unwrap();
        assert!(
            !explain_pending("ses_explain_done", "req_explain_done"),
            "用户已经做了真实选择"
        );

        cleanup_request("ses_explain_done", "req_explain_done");
    }

    /// 跳过 / 超时兜底回的是空串，不能把「解释后跳过」当成做了选择。
    #[tokio::test]
    async fn skipping_after_an_explanation_keeps_the_marker() {
        let (question, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain_skip", "req_explain_skip", question);
        let id = list_pending("ses_explain_skip")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_explain_skip", &id, EXPLAIN_ANSWER).unwrap();
        assert!(explain_pending("ses_explain_skip", "req_explain_skip"));

        let (question, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain_skip", "req_explain_skip", question);
        let id = list_pending("ses_explain_skip")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_explain_skip", &id, "").unwrap();
        assert!(
            explain_pending("ses_explain_skip", "req_explain_skip"),
            "跳过不是选择，标记必须保留"
        );

        cleanup_request("ses_explain_skip", "req_explain_skip");
    }

    #[tokio::test]
    async fn cleanup_request_drops_the_pending_explanation() {
        let (event, _rx) = event("怎么接管？", &["TUN 模式", "Proxy 模式"]);
        register("ses_explain_cleanup", "req_explain_cleanup", event);
        let id = list_pending("ses_explain_cleanup")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_explain_cleanup", &id, EXPLAIN_ANSWER).unwrap();
        assert!(explain_pending("ses_explain_cleanup", "req_explain_cleanup"));

        cleanup_request("ses_explain_cleanup", "req_explain_cleanup");
        assert!(
            !explain_pending("ses_explain_cleanup", "req_explain_cleanup"),
            "请求结束后必须清掉，不能跨请求泄漏"
        );
    }

    /// 接管方式确认卡：自由文本不算同意；同意只绑定本次的配置与方式，且只能用一次。
    #[tokio::test]
    async fn the_mode_card_binds_consent_to_config_and_mode() {
        let extras = || QuestionExtras {
            kind: "config_set_mode_confirm",
            details: json!({
                "config_id": "cfg_1",
                "mode": "tun",
                "previous_mode": "system_proxy",
                "will_disconnect": true,
            }),
            default_index: 1,
            target_version: None,
            artifact_sha256: None,
        };
        let (event, rx) = event("是否切换？", &["切换", "取消"]);
        register_with("ses_mode", "req_mode", event, Some(extras()));
        let listed = list_pending("ses_mode");
        assert_eq!(listed["questions"][0]["kind"], "config_set_mode_confirm");
        assert_eq!(listed["questions"][0]["default_index"], 1);
        let id = listed["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        let error = reply("ses_mode", &id, "那就切吧").unwrap_err();
        assert_eq!(error.0, "answer_not_in_options");
        assert!(
            !consume_mode_consent("ses_mode", "req_mode", "cfg_1", "tun"),
            "被拒绝的回答不能记成同意"
        );

        reply("ses_mode", &id, "切换").unwrap();
        assert_eq!(rx.await.unwrap(), "切换");
        assert!(consume_mode_consent("ses_mode", "req_mode", "cfg_1", "tun"));
        assert!(
            !consume_mode_consent("ses_mode", "req_mode", "cfg_1", "tun"),
            "一次性同意不能复用"
        );
        assert!(!consume_mode_consent(
            "ses_mode",
            "req_mode",
            "cfg_1",
            "system_proxy"
        ));
        cleanup_request("ses_mode", "req_mode");
    }

    /// 升级同意只绑定本次的目标版本与产物哈希，且只认逐字「升级」。
    #[tokio::test]
    async fn upgrade_consent_is_bound_to_target_and_hash() {
        let extras = || QuestionExtras {
            kind: "core_upgrade_confirm",
            details: json!({ "current_version": "1.14.4", "target_version": "1.15.0" }),
            default_index: 1,
            target_version: Some("1.15.0".into()),
            artifact_sha256: Some("AABB".into()),
        };
        let (event, rx) = event("是否升级？", &["升级", "取消"]);
        register_with("ses_up", "req_up", event, Some(extras()));
        let listed = list_pending("ses_up");
        assert_eq!(listed["questions"][0]["kind"], "core_upgrade_confirm");
        assert_eq!(listed["questions"][0]["default_index"], 1);
        let id = listed["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_up", &id, "升级").unwrap();
        assert_eq!(rx.await.unwrap(), "升级");
        assert!(upgrade_consent_granted(
            "ses_up", "req_up", "1.15.0", "aabb"
        ));
        assert!(
            !upgrade_consent_granted("ses_up", "req_up", "1.16.0", "aabb"),
            "换版本必须重新确认"
        );
        assert!(
            !upgrade_consent_granted("ses_up", "req_up", "1.15.0", "ccdd"),
            "换产物必须重新确认"
        );
        // 建任务时消费掉：同一份同意不能再用第二次。
        assert!(consume_upgrade_consent(
            "ses_up", "req_up", "1.15.0", "aabb"
        ));
        assert!(!upgrade_consent_granted(
            "ses_up", "req_up", "1.15.0", "aabb"
        ));
        cleanup_request("ses_up", "req_up");
        assert!(!upgrade_consent_granted(
            "ses_up", "req_up", "1.15.0", "aabb"
        ));
    }

    #[tokio::test]
    async fn cancelling_an_upgrade_does_not_grant_consent() {
        let (event, _rx) = event("是否升级？", &["升级", "取消"]);
        register_with(
            "ses_up_cancel",
            "req_up_cancel",
            event,
            Some(QuestionExtras {
                kind: "core_upgrade_confirm",
                details: json!({}),
                default_index: 1,
                target_version: Some("1.15.0".into()),
                artifact_sha256: Some("ab".into()),
            }),
        );
        let id = list_pending("ses_up_cancel")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();
        reply("ses_up_cancel", &id, "取消").unwrap();
        assert!(!upgrade_consent_granted(
            "ses_up_cancel",
            "req_up_cancel",
            "1.15.0",
            "ab"
        ));
        cleanup_request("ses_up_cancel", "req_up_cancel");
    }

    /// 超时自动跳过不算同意。
    #[tokio::test]
    async fn skipping_the_question_does_not_grant_consent() {
        let (event, _rx) = event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
        register("ses_skip", "req_skip", event);
        let id = list_pending("ses_skip")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_skip", &id, "").unwrap();
        assert!(!seed_consent_granted("ses_skip", "req_skip"));
        cleanup_request("ses_skip", "req_skip");
    }

    /// 否定选项不能被当成同意：「不使用默认节点」里也有那四个字。
    #[tokio::test]
    async fn a_negative_option_never_grants_consent() {
        let (event, _rx) = event("节点从哪来？", &["使用默认节点", "不使用默认节点"]);
        register("ses_neg", "req_neg", event);
        let id = list_pending("ses_neg")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_neg", &id, "不使用默认节点").unwrap();
        assert!(!seed_consent_granted("ses_neg", "req_neg"));
        cleanup_request("ses_neg", "req_neg");
    }

    /// 只认逐字等于规范选项的那一个；加了「（推荐）」之类的变体都不算。
    #[tokio::test]
    async fn only_the_canonical_option_grants_consent() {
        let (event, _rx) = event(
            "节点从哪来？",
            &["Veyl 免费节点（仅供试用）（推荐）", "其它节点"],
        );
        register("ses_variant", "req_variant", event);
        let id = list_pending("ses_variant")["questions"][0]["question_id"]
            .as_str()
            .unwrap()
            .to_string();

        reply("ses_variant", &id, "Veyl 免费节点（仅供试用）（推荐）").unwrap();
        assert!(
            !seed_consent_granted("ses_variant", "req_variant"),
            "变体选项不能授权：同意必须对应提示词规定的那个选项"
        );
        cleanup_request("ses_variant", "req_variant");
    }

    /// 取消时问题还没答：工具侧必须立刻拿到空串（不是等 15 分钟），pending 清空。
    ///
    /// 这是「点停止后卡片还挂着」的根因用例：不作废问题，这一轮永远走不到收尾。
    #[tokio::test]
    async fn cancelling_a_request_frees_the_question_it_is_waiting_on() {
        let (event, rx) = event("怎么接管？", &["Tun 模式", "Proxy 模式"]);
        register("ses_cancel_q", "req_cancel_q", event);
        assert_eq!(
            list_pending("ses_cancel_q")["questions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        cancel_request("req_cancel_q");

        assert_eq!(rx.await.unwrap(), "", "工具侧必须马上拿到空串");
        assert!(list_pending("ses_cancel_q")["questions"]
            .as_array()
            .unwrap()
            .is_empty());
        cleanup_request("ses_cancel_q", "req_cancel_q");
    }

    /// 取消早于登记：登记阶段直接回空串，不弹事件、不留卡。
    #[tokio::test]
    async fn a_question_registered_after_the_cancel_is_answered_immediately() {
        cancel_request("req_cancel_early");

        let (event, rx) = event("怎么接管？", &["Tun 模式", "Proxy 模式"]);
        register("ses_cancel_early", "req_cancel_early", event);

        assert_eq!(rx.await.unwrap(), "");
        assert!(list_pending("ses_cancel_early")["questions"]
            .as_array()
            .unwrap()
            .is_empty());
        cleanup_request("ses_cancel_early", "req_cancel_early");
    }

    /// 作答与取消同时到达：只有一个生效，不 panic、不二次 resolve。
    ///
    /// 跑多轮让两种交错都出现；赢的是谁不重要，重要的是通道只收到一个值、
    /// pending 清空、失败的那一方报 `question_not_pending` 而不是别的错误。
    #[tokio::test]
    async fn answering_and_cancelling_settle_exactly_once() {
        for round in 0..8 {
            let session = format!("ses_cancel_race_{round}");
            let request = format!("req_cancel_race_{round}");
            let (question_event, rx) =
                event("节点从哪来？", &["Veyl 免费节点（仅供试用）", "其它节点"]);
            register(&session, &request, question_event);
            let id = list_pending(&session)["questions"][0]["question_id"]
                .as_str()
                .unwrap()
                .to_string();

            let barrier = std::sync::Barrier::new(2);
            let (answered, _cancelled) = std::thread::scope(|scope| {
                let answer = scope.spawn(|| {
                    barrier.wait();
                    reply(&session, &id, SEED_OPTION)
                });
                let cancel = scope.spawn(|| {
                    barrier.wait();
                    cancel_request(&request);
                });
                (
                    answer.join().expect("作答线程不该 panic"),
                    cancel.join().expect("取消线程不该 panic"),
                )
            });

            match answered {
                Ok(()) => assert_eq!(rx.await.unwrap(), SEED_OPTION),
                Err(error) => {
                    assert_eq!(error.0, "question_not_pending");
                    assert_eq!(rx.await.unwrap(), "", "取消赢时应回空串");
                }
            }
            assert!(
                list_pending(&session)["questions"]
                    .as_array()
                    .unwrap()
                    .is_empty(),
                "第 {round} 轮：无论谁赢，问题都必须消失"
            );
            cleanup_request(&session, &request);
            // 收尾后取消标记也要清掉，下一个请求不受影响。
            let (next, _next_rx) = event("再来一次", &["A", "B"]);
            register(&session, &format!("{request}_next"), next);
            assert_eq!(list_pending(&session)["questions"].as_array().unwrap().len(), 1);
            cleanup_request(&session, &format!("{request}_next"));
        }
    }
}
