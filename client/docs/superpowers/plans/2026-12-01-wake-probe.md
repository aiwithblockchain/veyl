# 唤醒探活与自动恢复 实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 睡眠唤醒后自动判定隧道是否可用，并自动恢复（重连内核或切换可用节点）。

**Architecture:** 新增 `wake.rs`，用墙钟跳跃检测唤醒并编排探活；探活原语与自动切换放在 `ConnectionManager`（复用 Clash 控制口），重连与错误上抛留在命令/事件层。

**Tech Stack:** Rust、Tauri 2、tokio、reqwest、serde_json。

**Spec:** `client/docs/superpowers/specs/2026-12-01-wake-probe-design.md`

## Global Constraints

- 所有改动限定在 `client/`（项目 memory 约定：越界文件先审计再问）。
- 不新增第三方依赖；`wake.rs` 只用 std、tokio、tauri。
- 不改前端组件：失败提示复用现有 `action-error` 事件与错误条。
- 日志不记节点地址或凭据（技术设计 §8 FR-11），只写事件与计数。
- 自动切换只能操作节点组 selector（`inner.selector`），不得碰流量范围选择器。
- 测试命令：`cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib`。
- 计划中的提交步骤需用户在本会话明确同意后再执行；否则以工作区改动结束。

## Review Focus

1. 系统时间被回拨或校时：不得误判为唤醒并触发探活 —— Task 1 的 `a_clock_that_goes_back_is_not_a_wake`。
2. 未连接或用户中途操作：探活不得改变状态、不得把连接“复活” —— Task 1 的 `only_connected_is_probed`、Task 3 的 `probing_outside_a_connection_does_nothing` 与切换前状态复核。
3. 内核已退出：必须先还原系统代理与 DNS 再重连，否则全机流量指向死端口 —— Task 3 的 `a_dead_kernel_reports_kernel_down` 证明信号，Task 4 固定 `disconnect → connect_active` 的顺序，手测覆盖。
4. 全部节点不可达：不得切到不可用节点、不得谎报已恢复 —— Task 3 的 `all_nodes_down_reports_it_without_switching`。
5. 自动切换的可视一致性：`selected_node` 与界面节点高亮同步，且只动节点组 selector —— Task 3 的 `a_dead_current_node_switches_to_a_reachable_one` 断言 `scope_now` 不变。

---

### Task 1: 唤醒判定纯函数与模块接入

**Files:**
- Create: `client/pc/src-tauri/src/wake.rs`
- Modify: `client/pc/src-tauri/src/lib.rs`（模块声明，第 3–27 行附近）
- Test: `client/pc/src-tauri/src/wake.rs`（同文件的 `#[cfg(test)] mod tests`）

**Interfaces:**
- Consumes: `crate::connection::ConnectionState`
- Produces:
  - `pub const TICK: Duration`（5 秒）
  - `pub const WAKE_GAP: Duration`（60 秒）
  - `pub fn wake_gap(last: SystemTime, now: SystemTime) -> Option<Duration>`
  - `pub fn should_probe(state: &ConnectionState) -> bool`

- [ ] **Step 1: 写失败的测试**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ConnectionState;
    use std::time::{Duration, SystemTime};

    fn base() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    #[test]
    fn a_minute_or_more_is_a_wake() {
        assert_eq!(
            wake_gap(base(), base() + Duration::from_secs(60)),
            Some(Duration::from_secs(60))
        );
    }

    #[test]
    fn shorter_gaps_are_not_wakes() {
        assert_eq!(wake_gap(base(), base() + Duration::from_secs(59)), None);
    }

    #[test]
    fn a_clock_that_goes_back_is_not_a_wake() {
        assert_eq!(wake_gap(base(), base() - Duration::from_secs(5)), None);
    }

    #[test]
    fn only_connected_is_probed() {
        assert!(should_probe(&ConnectionState::Connected {
            config_id: "p1".into(),
            pid: 1,
            since: String::new(),
            node: None,
        }));
        assert!(!should_probe(&ConnectionState::Idle));
        assert!(!should_probe(&ConnectionState::Connecting {
            config_id: "p1".into()
        }));
        assert!(!should_probe(&ConnectionState::Disconnecting));
        assert!(!should_probe(&ConnectionState::Failed {
            code: "X".into(),
            message: String::new(),
            reason: String::new(),
            hint: String::new(),
        }));
    }
}
```

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib wake::tests -q`
Expected: 编译失败，`wake_gap` / `should_probe` 未定义。

- [ ] **Step 3: 实现**

`wake.rs` 顶部：

```rust
//! 睡眠唤醒后的隧道自检：墙钟跳跃判定唤醒，探活与恢复见后续任务。

use std::time::{Duration, SystemTime};

use crate::connection::ConnectionState;

/// 墙钟检查的步长。
pub const TICK: Duration = Duration::from_secs(5);
/// 两次 tick 的墙钟差达到这个值，就认为期间经历了一次睡眠。
pub const WAKE_GAP: Duration = Duration::from_secs(60);

pub fn wake_gap(last: SystemTime, now: SystemTime) -> Option<Duration> {
    now.duration_since(last).ok().filter(|gap| *gap >= WAKE_GAP)
}

pub fn should_probe(state: &ConnectionState) -> bool {
    matches!(state, ConnectionState::Connected { .. })
}
```

`lib.rs` 模块列表中加入 `pub mod wake;`（按字母序放在 `pub mod tun_identity;` 之前的合适位置）。

- [ ] **Step 4: 跑测试确认通过**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib wake::tests -q`
Expected: PASS（4 个测试）。

- [ ] **Step 5: 提交（需用户同意）**

```bash
git add client/pc/src-tauri/src/wake.rs client/pc/src-tauri/src/lib.rs
git commit -m "feat(唤醒探活): 墙钟跳跃判定唤醒"
```

---

### Task 2: 探活原语与测试桩扩展

**Files:**
- Modify: `client/pc/src-tauri/src/connection.rs`
  - 常量区（第 22–25 行附近）
  - `clash_get_selector` 之后新增 `clash_selector_all`
  - `ConnectionManager` 的节点切换区（第 1095 行附近）新增只读方法
  - 测试模块的 `FakeClash`（第 1629 行起）
- Test: `client/pc/src-tauri/src/connection.rs` 的 `mod tests`

**Interfaces:**
- Consumes: `self.http`、`self.clash_api()`、`self.inner.selector`、`crate::speed::delay`
- Produces:
  - `ConnectionManager::kernel_alive(&self) -> impl Future<Output = bool>`
  - `ConnectionManager::selector_members(&self) -> impl Future<Output = Option<Vec<String>>>`
  - `ConnectionManager::probe_node_delay(&self, tag: &str) -> impl Future<Output = Result<u64, String>>`
  - `async fn clash_selector_all(http: &reqwest::Client, addr: &str, secret: &str, selector: &str) -> Option<Vec<String>>`（模块私有）

- [ ] **Step 1: 扩展 FakeClash（测试桩）**

`FakeClash` 增加字段，`fake_clash` 里初始化（沿用现有的 Arc 克隆风格，新增 `health`、`delays`、`members` 三个克隆交给监听线程）：

```rust
struct FakeClash {
    addr: SocketAddr,
    now: Arc<std::sync::Mutex<String>>,
    scope_now: Arc<std::sync::Mutex<String>>,
    scope_stuck: Arc<AtomicBool>,
    puts: Arc<AtomicUsize>,
    /// `/version` 的健康开关；测试中途可关掉，模拟内核退出。
    health: Arc<AtomicBool>,
    /// `GET /proxies/{tag}/delay` 的返回值；没有条目返回 404。
    delays: Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>,
    /// selector 的 `all` 列表。
    members: Arc<std::sync::Mutex<Vec<String>>>,
}
```

监听线程拿到的克隆（现有 `(h, n, s, stuck, p)` 元组扩成）：

```rust
let (h, n, s, stuck, p, ds, ms) = (
    healthy.clone(),
    now.clone(),
    scope_now.clone(),
    scope_stuck.clone(),
    puts.clone(),
    delays.clone(),
    members.clone(),
);
```

处理分支（放在 `GET /proxies/veyl-cli-local` 之前）：

```rust
} else if first.starts_with("GET /proxies/") && first.contains("/delay") {
    let tag = first
        .split_whitespace()
        .nth(1)
        .and_then(|path| path.strip_prefix("/proxies/"))
        .and_then(|rest| rest.strip_suffix("/delay"))
        .unwrap_or("")
        .to_string();
    let delay = ds.lock().unwrap().get(&tag).copied();
    match delay {
        Some(ms) => http_response("200 OK", &format!("{{\"delay\":{ms}}}")),
        None => http_response("404 Not Found", ""),
    }
}
```

把 `GET /proxies/proxy` 分支改为同时返回 `all`：

```rust
} else if first.starts_with("GET /proxies/proxy") {
    let all = serde_json::to_string(&*ms.lock().unwrap()).unwrap();
    http_response(
        "200 OK",
        &format!("{{\"now\":\"{}\",\"all\":{all}}}", n.lock().unwrap()),
    )
}
```

- [ ] **Step 2: 写失败的测试**

```rust
#[tokio::test]
async fn selector_members_read_the_groups_all_list() {
    let clash = fake_clash(true);
    *clash.members.lock().unwrap() = vec!["node-a".into(), "node-b".into()];
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(
        manager.selector_members().await,
        Some(vec!["node-a".to_string(), "node-b".to_string()])
    );
}

#[tokio::test]
async fn node_delay_comes_from_the_kernel() {
    let clash = fake_clash(true);
    clash.delays.lock().unwrap().insert("node-a".into(), 42);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(manager.probe_node_delay("node-a").await, Ok(42));
    assert!(manager.probe_node_delay("missing").await.is_err());
}

#[tokio::test]
async fn kernel_alive_follows_the_control_port() {
    let clash = fake_clash(true);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert!(manager.kernel_alive().await);
    clash.health.store(false, Ordering::SeqCst);
    assert!(!manager.kernel_alive().await);
}
```

- [ ] **Step 3: 跑测试确认失败**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib selector_members_read node_delay_comes kernel_alive_follows -q`
Expected: 编译失败，三个方法未定义。

- [ ] **Step 4: 实现**

```rust
pub(crate) async fn kernel_alive(&self) -> bool {
    let Some(api) = self.clash_api() else {
        return false;
    };
    clash_version(&self.http, &api.addr, &api.secret).await
}

pub(crate) async fn selector_members(&self) -> Option<Vec<String>> {
    let api = self.clash_api()?;
    let selector = self.inner.lock().unwrap().selector.clone()?;
    clash_selector_all(&self.http, &api.addr, &api.secret, &selector).await
}

pub(crate) async fn probe_node_delay(&self, tag: &str) -> Result<u64, String> {
    let api = self.clash_api().ok_or_else(|| "控制口不可用".to_string())?;
    speed::delay(&self.http, &api.addr, &api.secret, tag).await
}
```

`clash_selector_all`：`GET http://{addr}/proxies/{selector}`，bearer 认证，3 秒超时；解析 `body["all"]` 为字符串数组，任何一步失败或结果为空都返回 `None`。

- [ ] **Step 5: 跑测试确认通过**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib selector_members_read node_delay_comes kernel_alive_follows -q`
Expected: PASS（3 个测试）。再跑一次 `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib -q`，确认既有测试没有被测试桩改动破坏。

- [ ] **Step 6: 提交（需用户同意）**

```bash
git add client/pc/src-tauri/src/connection.rs
git commit -m "feat(唤醒探活): 连接管理器提供存活与节点探测原语"
```

---

### Task 3: `probe_after_wake` 编排与自动切换

**Files:**
- Modify: `client/pc/src-tauri/src/connection.rs`
  - `const READY_*` 附近加唤醒退避常量
  - `ConnectionManager` 结构体与两个构造函数（`new`、`for_tests_with`）
  - 节点切换区新增 `WakeHealth`、`probe_after_wake`、`probe_reachable`
- Test: `client/pc/src-tauri/src/connection.rs` 的 `mod tests`

**Interfaces:**
- Consumes: Task 2 的 `kernel_alive` / `selector_members` / `probe_node_delay`；既有 `switch_node` / `snapshot` / `inner.selector`
- Produces:
  - `pub(crate) enum WakeHealth { Healthy, Recovered { tag: String }, KernelDown, AllNodesDown }`
  - `pub(crate) async fn probe_after_wake(&self, fallback: &[String]) -> WakeHealth`
  - `async fn probe_reachable(&self, tags: Vec<String>) -> Vec<(String, u64)>`（模块私有）

- [ ] **Step 1: 写失败的测试**

```rust
#[tokio::test]
async fn probing_outside_a_connection_does_nothing() {
    let clash = fake_clash(true);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);

    assert_eq!(manager.probe_after_wake(&[]).await, WakeHealth::Healthy);
    assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_healthy_node_keeps_the_connection() {
    let clash = fake_clash(true);
    clash.delays.lock().unwrap().insert("悉尼".into(), 30);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(manager.probe_after_wake(&[]).await, WakeHealth::Healthy);
    assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_dead_current_node_switches_to_a_reachable_one() {
    let clash = fake_clash(true);
    *clash.members.lock().unwrap() = vec!["悉尼".into(), "node-b".into(), "node-c".into()];
    clash.delays.lock().unwrap().insert("node-b".into(), 40);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(
        manager.probe_after_wake(&[]).await,
        WakeHealth::Recovered { tag: "node-b".into() }
    );
    assert_eq!(manager.selected_node().as_deref(), Some("node-b"));
    assert_eq!(clash.now.lock().unwrap().as_str(), "node-b");
    assert_eq!(clash.scope_now.lock().unwrap().as_str(), "direct", "不能碰流量范围选择器");
}

#[tokio::test]
async fn fallback_candidates_are_used_when_the_group_is_empty() {
    let clash = fake_clash(true);
    clash.delays.lock().unwrap().insert("node-b".into(), 50);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(
        manager.probe_after_wake(&["node-b".to_string()]).await,
        WakeHealth::Recovered { tag: "node-b".into() }
    );
}

#[tokio::test]
async fn all_nodes_down_reports_it_without_switching() {
    let clash = fake_clash(true);
    *clash.members.lock().unwrap() = vec!["悉尼".into(), "node-b".into()];
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();

    assert_eq!(manager.probe_after_wake(&[]).await, WakeHealth::AllNodesDown);
    assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    assert!(matches!(
        manager.snapshot().state,
        ConnectionState::Connected { .. }
    ));
}

#[tokio::test]
async fn a_dead_kernel_reports_kernel_down() {
    let clash = fake_clash(true);
    clash.delays.lock().unwrap().insert("悉尼".into(), 30);
    let backend = FakeBackend::new(Ok(start_reply(&clash)));
    let manager = manager(backend, &clash);
    manager.connect(&profile(), &raw_config()).await.unwrap();
    clash.health.store(false, Ordering::SeqCst);

    assert_eq!(manager.probe_after_wake(&[]).await, WakeHealth::KernelDown);
}
```

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib probe_after_wake a_healthy_node a_dead_current all_nodes_down a_dead_kernel probing_outside -q`
Expected: 编译失败，`WakeHealth` 与 `probe_after_wake` 未定义。

- [ ] **Step 3: 实现**

常量与结构体：

```rust
/// 唤醒探活的尝试间隔：第一次立即，其余给网络就绪留时间。
const WAKE_BACKOFF: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(4),
    Duration::from_secs(10),
];
```

`ConnectionManager` 增加字段 `wake_backoff: Vec<Duration>`：生产构造用 `WAKE_BACKOFF.to_vec()`；`for_tests_with` 用 `vec![Duration::ZERO, Duration::from_millis(5), Duration::from_millis(10)]`。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WakeHealth {
    Healthy,
    Recovered { tag: String },
    KernelDown,
    AllNodesDown,
}
```

`probe_after_wake` 的算法（测试固定了行为，步骤按序实现）：

1. 入口快照不是 `Connected` → `Healthy`（不碰内核）。
2. `clash_api()` 为 `None` → `KernelDown`。
3. 记下 `selector`；按 `wake_backoff` 最多 3 轮：首轮立即，后续先 `sleep(间隔)`。
   每轮：`kernel_alive()` 失败则进入下一轮；成功则记 `kernel_seen = true`，取当前节点（`read_live_node`，失败时用 `selected_node()`），`probe_node_delay` 成功即返回 `Healthy`。
4. 三轮后 `kernel_seen == false` → `KernelDown`。
5. 候选 = `selector_members()`，为空则用 `fallback`；排除当前节点；为空 → `AllNodesDown`。
6. `probe_reachable(候选)`：`JoinSet` 开 4 个 worker，并发 `probe_node_delay`，只收成功结果，按延迟升序排序。
7. 逐个候选调用 `self.switch_node(&tag).await`；调用前复核状态仍是 `Connected` 且 `inner.selector` 未变，否则直接返回 `Healthy`（用户动过，放弃恢复）。第一个成功 → `Recovered { tag }`。
8. 全部失败 → `AllNodesDown`。

- [ ] **Step 4: 跑测试确认通过**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib -q`
Expected: PASS（含所有既有测试）。

- [ ] **Step 5: 提交（需用户同意）**

```bash
git add client/pc/src-tauri/src/connection.rs
git commit -m "feat(唤醒探活): 探活当前节点并在不可达时自动切换"
```

---

### Task 4: 唤醒任务接线（重连、候选兜底、错误上抛）

**Files:**
- Modify: `client/pc/src-tauri/src/wake.rs`
- Modify: `client/pc/src-tauri/src/lib.rs`（`autosync::spawn(app.handle().clone());` 之后）
- Test: `client/pc/src-tauri/src/wake.rs`

**Interfaces:**
- Consumes: Task 3 的 `WakeHealth` / `probe_after_wake`；`crate::commands::connect_active`；`crate::lifecycle::EVENT_ACTION_ERROR`；`AppState`
- Produces:
  - `pub fn spawn(app: AppHandle)`
  - `pub fn fallback_candidates(state: &AppState) -> Vec<String>`

- [ ] **Step 1: 写失败的测试**

```rust
#[test]
fn fallback_candidates_come_from_the_active_profile() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::for_tests(dir.path().to_path_buf());
    let profile = crate::models::Profile {
        id: "p1".into(),
        name: "测试配置".into(),
        source: crate::models::ProfileSource::File {
            path: "p1/raw.json".into(),
            name: "test.json".into(),
        },
        node_count: 1,
        last_synced_at: None,
        sync_state: crate::models::SyncState::Never,
        sync_error: None,
        created_at: 0,
        kernel_check: crate::models::KernelCheck::Unavailable,
        connect_mode: crate::models::ConnectMode::Tun,
        traffic_scope: crate::models::TrafficScope::Smart,
    };
    state.store.upsert(&profile).unwrap();
    state
        .store
        .write_raw(
            "p1",
            r#"{"outbounds":[{"type":"vless","tag":"node-a","server":"a.example.com","server_port":443},{"type":"selector","tag":"proxy","outbounds":["node-a"],"default":"node-a"},{"type":"direct","tag":"direct"}],"route":{"final":"proxy"}}"#,
        )
        .unwrap();
    state.store.set_active("p1").unwrap();

    assert_eq!(fallback_candidates(&state), vec!["node-a".to_string()]);
}

#[test]
fn fallback_candidates_are_empty_without_an_active_profile() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::for_tests(dir.path().to_path_buf());
    assert!(fallback_candidates(&state).is_empty());
}
```

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib fallback_candidates -q`
Expected: 编译失败，`fallback_candidates` 未定义。

- [ ] **Step 3: 实现**

```rust
pub fn fallback_candidates(state: &AppState) -> Vec<String> {
    let Some(id) = state.store.active_id().ok().flatten() else {
        return Vec::new();
    };
    let Some(raw) = state.store.read_raw(&id).ok().flatten() else {
        return Vec::new();
    };
    let Ok(config) = crate::assemble::parse(&raw) else {
        return Vec::new();
    };
    crate::assemble::nodes_of(&config)
        .into_iter()
        .map(|node| node.tag)
        .collect()
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        let mut last = SystemTime::now();
        loop {
            ticker.tick().await;
            let now = SystemTime::now();
            let woke = wake_gap(last, now).is_some();
            last = now;
            if !woke {
                continue;
            }
            let state = app.state::<AppState>();
            if state
                .shutdown_started
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            if !should_probe(&state.connection.snapshot().state) {
                continue;
            }
            on_wake(&app, &state).await;
        }
    });
}

async fn on_wake(app: &AppHandle, state: &AppState) {
    let fallback = fallback_candidates(state);
    match state.connection.probe_after_wake(&fallback).await {
        WakeHealth::Healthy => {}
        WakeHealth::Recovered { .. } => log::info!("唤醒探活：已自动切换节点"),
        WakeHealth::KernelDown => {
            log::warn!("唤醒探活：内核已退出，尝试重连");
            let _ = state.connection.disconnect().await;
            match commands::connect_active(state).await {
                Ok(snapshot)
                    if !matches!(snapshot.state, ConnectionState::Failed { .. }) =>
                {
                    log::info!("唤醒探活：已重连");
                }
                // Failed 已由连接层发布给界面。
                Ok(_) => {}
                Err(error) => report(app, &error),
            }
        }
        WakeHealth::AllNodesDown => report(
            app,
            &AppError::new("WAKE_UNREACHABLE", "唤醒后所有节点都不可用")
                .with_hint("检查网络后切换节点，或等网络恢复再重试。"),
        ),
    }
}

fn report(app: &AppHandle, error: &AppError) {
    let _ = app.emit(crate::lifecycle::EVENT_ACTION_ERROR, error.clone());
}
```

需要的新导入：`tauri::{AppHandle, Emitter, Manager}`、`crate::commands`、`crate::connection::WakeHealth`、`crate::error::AppError`、`crate::state::AppState`。

`lib.rs` 在 `autosync::spawn(app.handle().clone());` 后加：

```rust
wake::spawn(app.handle().clone());
```

- [ ] **Step 4: 跑测试确认通过**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib -q`
Expected: PASS。

- [ ] **Step 5: 提交（需用户同意）**

```bash
git add client/pc/src-tauri/src/wake.rs client/pc/src-tauri/src/lib.rs
git commit -m "feat(唤醒探活): 唤醒后自动重连或切换节点"
```

---

### Task 5: 全量验证与手测

**Files:** 无新增；验证 Task 1–4 的产物。

- [ ] **Step 1: 跑全部 Rust 测试**

Run: `cargo test --manifest-path client/pc/src-tauri/Cargo.toml --lib -q`
Expected: 全部 PASS。

- [ ] **Step 2: 编译检查**

Run: `cargo check --manifest-path client/pc/src-tauri/Cargo.toml -q`
Expected: 无警告、无错误。

- [ ] **Step 3: 真机手测（需要用户操作）**

1. `bash client/pc/scripts/dev.sh --kill-existing` 启动调试版并连接。
2. 合盖睡眠 ≥ 2 分钟后唤醒。
3. 预期：节点可用时无感知；节点不可用时 ~25 秒内在界面看到节点高亮切换，日志出现 `唤醒探活：已自动切换节点`；内核已退出时出现 `唤醒探活：已重连`。
4. 若全部不可用：界面弹出「唤醒后所有节点都不可用」错误条，连接状态保持原样。

日志位置：`~/Library/Application Support/io.github.aiwithblockchain.veyl.cli/logs/app-<日期>.log`。

- [ ] **Step 4: 更新计划勾选并汇报**

在本文档勾选已完成步骤，向用户汇报测试结果与手测结论（手测未做需明确说明）。

---

## Self-Review 记录

- 规格覆盖：唤醒判定（Task 1）、探活（Task 2）、自动切换与全不可用（Task 3）、重连与错误上抛（Task 4）、验证（Task 5）。
- 已知未自动化：内核退出后“先还原系统代理再重连”的顺序由 Task 4 的调用点固定，测试只覆盖 `KernelDown` 信号；需手测确认。
- 类型一致性：`WakeHealth`、`probe_after_wake`、`selector_members` 在任务间的签名一致。
