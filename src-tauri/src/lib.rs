//! Veyl host library.
//!
//! 模块由 PM 统一接线；此文件只声明模块与 Tauri 启动入口。

pub mod agent;
pub mod catalog;
pub mod claurst_session;
pub mod community_nodes;
pub mod config;
pub mod control_plane;
pub mod i18n;
pub mod lifecycle;
pub mod llm;
pub mod logging;
pub mod log_paths;
pub mod veyl_paths;
pub mod net_reset;
pub mod netcfg;
pub mod nodes;
pub mod probe;
pub mod proxy;
pub mod public_http;
pub mod reports;
pub mod runtime;
pub mod rules;
pub mod secrets;
pub mod seed;
pub mod store;
pub mod subscriptions;
pub mod tools;
pub mod trial;
pub mod tun;
pub mod update;
mod tun_identity;

#[cfg(test)]
mod test_support;

// 看门狗二进制用 `#[path]` 引入 `proxy/{lease,recovery,guard}.rs`，这些模块里
// 写的是 `crate::lease` / `crate::recovery`（bin 里它们就在 crate 根）。
// 这里在 lib 根上也给同样的路径，两边共用同一份源码而不是各写一份。
#[cfg(target_os = "macos")]
pub use proxy::{lease, macos_wire, recovery};

use std::sync::Arc;

use tauri::Manager;

use crate::proxy::{ProxyController, SqliteBackupStore};
use crate::runtime::{RuntimeConfig, RuntimeManager};
use crate::store::Store;
use crate::tools::VpnToolServices;
use crate::tools::services::WiredServices;

const DEFAULT_CATALOG_URL: &str = "http://127.0.0.1:18090/v1";

fn catalog_base_url(store: &Store) -> String {
    // 只有 debug 构建认这个环境变量：它的用途是本地假服务，release 里没有生产用途，
    // 放行等于让启动环境覆盖配置值。真正可持久化的覆盖走下面的 settings。
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("VEYL_CATALOG_URL") {
        if !url.trim().is_empty() {
            return url;
        }
    }
    let conn = store.conn();
    crate::store::settings::get(&conn, "catalog_base_url")
        .ok()
        .flatten()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CATALOG_URL.to_string())
}

/// 公开节点上次检查时间（Unix 毫秒）。读不到或格式不对时按「没有记录」处理。
///
/// 缓存的键与结构由 `community_nodes` 拥有（`{ checked_at }`），这里只读一行设置，
/// 不重复实现它的缓存逻辑。
fn community_checked_at(store: &Store) -> Option<i64> {
    let raw = {
        let conn = store.conn();
        crate::store::settings::get(&conn, crate::community_nodes::CACHE_SETTINGS_KEY)
            .ok()
            .flatten()
    };
    let Some(raw) = raw else {
        return None;
    };
    let parsed: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            log::debug!("公开节点缓存元数据不是合法 JSON，按没有记录处理：{error}");
            return None;
        }
    };
    parsed.get("checked_at").and_then(serde_json::Value::as_i64)
}

pub fn run() {
    // 身份最先注入：后面任何一步都可能碰到 TUN 层，未注入会直接 panic。
    crate::tun_identity::install();
    let data_dir = crate::runtime::default_app_data_dir();
    // 空目录首次启动：`~/.veyl` 0700、helper-logs 0755。失败留给后面的读写去报。
    if let Err(error) = crate::runtime::prepare_app_data_dir(&data_dir) {
        eprintln!("veyl: 准备数据目录失败：{error}");
    }
    // 日志最先初始化：后面每一步失败都要能落盘。
    let log_file = crate::logging::init(&data_dir);
    // 提示词与内容文档：system / kickoff 随包，内容文档释放到数据目录，供 AI 按路径去读。
    crate::claurst_session::prompts::install(&data_dir);
    // panic 只记日志、不还原：hook 运行时可能握着配置库/数据库锁，
    // 在里面 exec networksetup 的风险大于收益；进程随后死亡，看门狗接管。
    {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log::error!("panic: {info}");
            default_hook(info);
        }));
    }
    // 本地加密凭据文件；不访问系统钥匙串。
    crate::secrets::install(&data_dir);

    let store = match Store::open(crate::store::default_db_path(&data_dir)) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            log::error!("本地数据库打开失败，改用内存库：{error}");
            Arc::new(Store::open_in_memory().expect("内存数据库也打不开"))
        }
    };

    crate::store::install_global(Arc::clone(&store));

    let manager = RuntimeManager::new(RuntimeConfig::new(&data_dir));
    let proxy = {
        let controller =
            ProxyController::new(Box::new(SqliteBackupStore::new(Arc::clone(&store))));
        // 租约与看门狗是 macOS 的实现（Windows 版另立项，见设计稿 §7.6）。
        #[cfg(target_os = "macos")]
        let controller = controller
            .with_lease(data_dir.clone())
            .with_guard();
        Arc::new(controller)
    };

    // 运行时进入 Failed（重启失败、重试耗尽）时撤销系统代理。
    // 运行时不直接持有代理：分层靠这个钩子，由宿主接线。disable 是幂等的。
    let failure_proxy = Arc::clone(&proxy);
    manager.set_terminal_failure_hook(Arc::new(move || {
        if let Err(error) = failure_proxy.disable() {
            log::warn!("运行时失败后解除系统代理失败：{error}");
        }
    }));

    // 异常退出后的恢复动作不能在这里做：第二实例会先跑完这些步骤才被单实例插件发现，
    // 从而撤掉第一实例的代理、杀掉它的 sing-box。它们统一放进 `.setup()`，见下方。
    let config_dir = data_dir.join("config");

    let catalog = Arc::new(crate::catalog::CatalogClient::new(catalog_base_url(&store)));
    let wired = Arc::new(WiredServices::new(
        Arc::clone(&store),
        Arc::clone(&manager),
        Arc::clone(&proxy),
        catalog,
        &data_dir,
    ));
    wired.install_tun_observer();
    // 后台检查 helper 是否还是包里的那份；不阻塞启动、不弹窗。
    wired.spawn_helper_updater();
    // 启动清理只跑事务；断连放到后台任务，不能拖住启动。
    let trial_wired = Arc::clone(&wired);

    // 退出与托盘共用的句柄。运行时、代理与配置目录都从这里取。
    // TUN 的 sing-box 由 helper 持有，退出时必须单独停（见 lifecycle）。
    let lifecycle_parts = lifecycle::Parts {
        proxy,
        manager,
        config_dir: config_dir.clone(),
        tun: wired.tun_session(),
    };
    // SIGTERM / SIGINT / SIGHUP：信号处理器只写 self-pipe，清理线程按启动恢复
    // 同一套判定还原一次，硬超时 2 秒后退出。覆盖 kill、开发期重启、部分更新器。
    lifecycle::install_signal_cleanup(Arc::clone(&lifecycle_parts.proxy));
    let tray_parts = lifecycle_parts.clone();
    let exit_parts = lifecycle_parts.clone();
    let recovery_parts = lifecycle_parts.clone();
    let menu_parts = lifecycle_parts.clone();
    // 自动升级安装完成后要走同一套退出清理（撤代理、停运行时）再重启。
    let update_parts = lifecycle_parts.clone();

    let services: Arc<dyn VpnToolServices> = wired;
    // 审计表：旧版把工具参数原样落库，NodeImport 的 password 因此留了明文副本。
    // 启动时按工具 schema 幂等打码一次；只动敏感字段的值，地址端口等保持原样。
    {
        let audit_tools = crate::tools::vpn_tools(Arc::clone(&services));
        let conn = store.conn();
        match crate::store::tool_calls::redact_history(&conn, |name| {
            crate::tools::schema_of(&audit_tools, name)
        }) {
            Ok(0) => {}
            Ok(count) => log::info!("审计参数打码：清理历史行 {count} 条"),
            Err(error) => log::warn!("审计参数打码失败：{error}"),
        }
    }
    let state = Arc::new(agent::AppState::new(services));
    let setup_state = Arc::clone(&state);
    // 工具路径没有 AppState 句柄，热更新凭据靠这个弱引用。
    agent::install_app_state(&state);

    // ---- 启动序列：一行一条，故障时能直接看出「应用此刻认为自己处于什么状态」 ----
    log::info!("启动 data_dir={}", short_path(&data_dir));
    // 只打一行：环境与最终 base_url，便于排查连到了哪个 Worker；没有 secret。
    let resolved_control_plane = crate::control_plane::env::current();
    log::info!(
        "控制面：{:?}（{}）",
        resolved_control_plane.env,
        resolved_control_plane.base_url
    );
    log::info!(
        "启动 日志={}",
        log_file
            .as_ref()
            .map(|path| short_path(path))
            .unwrap_or_else(|| "未启用".into())
    );
    log::info!("启动 数据库={}", short_path(&crate::store::default_db_path(&data_dir)));
    // 运库先从随包资源就绪（本地拷贝，不联网）。第一次启动就把版本与来源写进
    // 日志，出问题时不必再猜「到底用的是哪份」。
    let startup_installer = crate::runtime::Installer::new(&data_dir);
    startup_installer.cleanup_staging();
    match tauri::async_runtime::block_on(startup_installer.select_runtime()) {
        Ok(runtime) => log::info!(
            "启动 运行时={}（{}） · {}",
            runtime.version,
            runtime.source_label(),
            short_path(&runtime.binary)
        ),
        Err(error) => log::warn!("启动 运行时不可用：{error}"),
    }
    log::info!(
        "启动 种子节点={}",
        crate::seed::load_nodes(&store).map(|nodes| nodes.len()).unwrap_or(0)
    );
    log::info!(
        "启动 AI provider={:?} 可用={}",
        crate::llm::active_id(&store),
        crate::llm::has_any_usable(&store)
    );
    log::info!(
        "启动 TUN helper={}",
        crate::tun::privilege::select().status().as_str()
    );

    let setup_store = Arc::clone(&store);
    let rules_data_dir = data_dir.clone();
    let update_data_dir = data_dir.clone();

    let app = tauri::Builder::default()
        // 单实例必须是第一个插件：它的 setup 在 Builder::build 阶段执行，
        // 检测到第二实例会立刻 process::exit(0)，早于下面的用户 setup。
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            lifecycle::show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // 应用自动升级：插件只负责清单解析、下载与安装，检查时机由 update 模块控制。
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Arc::clone(&state))
        .setup(move |app| {            // 旧 Key 迁移只补元数据，幂等；放在 setup 里，第二实例不会执行。
            crate::llm::ensure_migrated(&setup_store);
            crate::agent::refresh_credentials();

            // 自建应用菜单：Cmd+Q 必须由我们接管。
            // macOS 默认 Quit 走 NSApp terminate，会绕过 ExitRequested。
            if let Err(error) = install_app_menu(app.handle()) {
                log::error!("应用菜单创建失败，Cmd+Q 仍由 ExitRequested 兜底：{error}");
            }
            // 菜单事件必须在 setup 里注册（对齐 TweetPilot 的写法）。
            app.on_menu_event(move |app, event| {
                if event.id().as_ref() == "app-quit" {
                    log::info!("菜单退出被拦截");
                    lifecycle::on_menu_quit(app, menu_parts.clone());
                }
            });

            // 恢复动作只能放在这里：第二实例在插件 setup 就退出了，
            // 不会撤掉第一实例的代理、杀它的 sing-box、删它的配置。
            // 顺序（设计 §4.1）：拿锁 → 读看门狗报告 → 租约优先 / 表兜底。
            let recovery_report = match recovery_parts.proxy.recover_on_startup() {
                Ok(report) => report,
                Err(error) => {
                    log::error!("系统代理恢复失败：{error}");
                    None
                }
            };
            if let Some(report) = &recovery_report {
                log::warn!(
                    "系统代理恢复：{:?} · 端点 {} · 当前 {:?}",
                    report.status,
                    report.endpoint,
                    report.current
                );
            }
            setup_state.set_proxy_recovery(recovery_report);

            match tauri::async_runtime::block_on(recovery_parts.manager.reclaim_stale()) {
                Ok(Some(pid)) => log::warn!("启动时回收了遗留的 sing-box pid={pid}"),
                Ok(None) => {}
                Err(error) => log::warn!("回收遗留 sing-box 失败：{error}"),
            }

            let swept =
                crate::config::remove_all_profile_configs(&recovery_parts.config_dir);
            if swept > 0 {
                log::warn!("启动时清理了 {swept} 个遗留的明文配置文件");
            }

            // 工具事件（tool-call-start 等）需要全局句柄。
            agent::app_handle::set(app.handle().clone());

            // 自动升级：先处理上一进程留下的待安装标记（命中就直接安装并重启），
            // 没有标记则 10 秒后静默检查一次；两者都不阻塞启动。
            let updates =
                crate::update::UpdateManager::new(app.handle().clone(), update_data_dir, update_parts);
            app.manage(Arc::clone(&updates));
            crate::update::spawn_startup(&updates);

            // 运行时把状态迁移与健康检查发进内部 broadcast，前端订阅的是 Tauri 事件。
            // 这里只做序列化转发：不查状态、不加锁，否则会与状态迁移脱节。
            let mut runtime_events = recovery_parts.manager.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match runtime_events.recv().await {
                        Ok(event) => {
                            match crate::runtime::runtime_event_to_emit(&event) {
                                Some((name, payload)) => agent::app_handle::emit(name, payload),
                                None => log::warn!("运行时事件序列化失败：{event:?}"),
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            log::warn!("运行时事件转发落后 {skipped} 条，继续");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // 免费节点试用：启动只同步跑到期事务，保证 UI 首次读 trial_status 时
            // `expired` 已经是「节点已移除之后」的状态；断连与事件交给后台，
            // 不阻塞主线程等 `runtime_stop`（commands.md §7.19）。
            let expired = match trial_wired.expire_trial_store() {
                Ok(expired) => expired,
                Err(error) => {
                    log::warn!("启动时检查试用到期失败：{error}");
                    None
                }
            };
            if let Some(expired) = expired {
                tauri::async_runtime::spawn(async move {
                    trial_wired.finish_trial_expiry(expired).await;
                });
            }
            // 第三个触发时机：每 5 分钟一次（另外两处是启动与连接成功）。
            let trial_periodic = Arc::clone(&setup_state.services);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(5 * 60)).await;
                    if let Err(error) = trial_periodic.check_trial_expiry().await {
                        log::warn!("定时检查试用到期失败：{error}");
                    }
                }
            });

            // 规则数据：随包归档 → app_data/rules/<version>/。失败不阻塞启动，
            // 生成分流配置时再报 RULES_NOT_READY。
            let resource_dir = app.path().resource_dir().ok();
            match crate::rules::install_bundled(
                &setup_store,
                &rules_data_dir,
                resource_dir.as_deref(),
            ) {
                Ok(rules) => log::info!(
                    "规则数据就绪：{} · {} 个规则集",
                    rules.manifest.version,
                    rules.manifest.items.len()
                ),
                Err(error) => log::warn!("规则数据未就绪：{error}"),
            }

            // 节点刷新：启动时各做一次检查（有缓存时等 5 分钟），之后按设置里的
            // 「节点刷新」间隔跑。种子受试用闸门约束；公开节点受同意状态约束。
            // 「手动」档只保留启动检查，但循环仍每分钟醒来一次，让设置改动下一轮生效。
            let refresh_store = Arc::clone(&setup_store);
            let refresh_manager = Arc::clone(&recovery_parts.manager);
            tauri::async_runtime::spawn(async move {
                // 判「内容能不能用」，不是「行在不在」：
                // `secrets.enc` 丢过之后元数据还在，只看行会误判成「有缓存」，
                // 于是白等 5 分钟才去修。和 `seed::refresh` 里那三处是同一个判据。
                let has_cache = crate::seed::load_nodes(&refresh_store).is_some();
                if has_cache {
                    tokio::time::sleep(std::time::Duration::from_secs(5 * 60)).await;
                }
                let mut first = true;
                let mut last_seed = std::time::Instant::now();
                let mut last_community_attempt = std::time::Instant::now();
                let mut seed_expired_logged = false;
                let mut last_community_consented: Option<bool> = None;
                loop {
                    let minutes = crate::agent::commands::sync_interval_minutes(&refresh_store);
                    let cadence = if minutes == 0 {
                        crate::seed::REFRESH_INTERVAL
                    } else {
                        std::time::Duration::from_secs(u64::from(minutes) * 60)
                    };
                    let running = matches!(
                        refresh_manager.status().await.state,
                        crate::runtime::RuntimeState::Running
                            | crate::runtime::RuntimeState::Degraded
                    );

                    // 种子：启动必查一次；之后只在设置了间隔时按时刷新。
                    let seed_due = first || (minutes > 0 && last_seed.elapsed() >= cadence);
                    // 公开节点：按最近一次成功检查的时间判「过期」，不做「每次启动都拉」。
                    // 手动档只保留启动时的一次检查；非手动档还要满足「距上次尝试 >= 间隔」，
                    // 否则失败时 checked_at 不推进，会每分钟重试一次。
                    let community_consented =
                        crate::community_nodes::consent(&refresh_store.conn());
                    let community_stale = match community_checked_at(&refresh_store) {
                        Some(checked_at) => {
                            crate::store::now_ms().saturating_sub(checked_at)
                                >= cadence.as_millis() as i64
                        }
                        None => true,
                    };
                    let community_due = community_stale
                        && if minutes == 0 {
                            first
                        } else {
                            first || last_community_attempt.elapsed() >= cadence
                        };
                    log::debug!(
                        "节点刷新本轮：interval_minutes={minutes} seed_due={seed_due} community_due={community_due} community_consented={community_consented}"
                    );
                    if last_community_consented == Some(true) && !community_consented {
                        log::info!("公开节点刷新暂停：用户已撤销同意");
                    }
                    last_community_consented = Some(community_consented);

                    if seed_due {
                        match crate::seed::refresh_with_interval(
                            &refresh_store,
                            running,
                            false,
                            cadence,
                        )
                        .await
                        {
                            crate::seed::RefreshOutcome::Offline { cached, error, .. } => {
                                seed_expired_logged = false;
                                log::warn!("默认节点刷新失败（cached={cached}）：{error}")
                            }
                            // 到期只停更新，不永久退出循环：本地重置试用后无需重启即可恢复。
                            crate::seed::RefreshOutcome::TrialExpired => {
                                if !seed_expired_logged {
                                    log::info!("试用已过期，种子刷新暂停");
                                    seed_expired_logged = true;
                                }
                            }
                            crate::seed::RefreshOutcome::Updated {
                                node_count,
                                added,
                                removed,
                                ..
                            } => {
                                seed_expired_logged = false;
                                log::info!(
                                    "默认节点刷新：state=updated node_count={node_count} added={added:?} removed={removed:?}"
                                );
                            }
                            crate::seed::RefreshOutcome::Unchanged { node_count } => {
                                seed_expired_logged = false;
                                log::debug!(
                                    "默认节点刷新：state=unchanged node_count={node_count}"
                                );
                            }
                        }
                        last_seed = std::time::Instant::now();
                    }

                    // 公开节点：同意过才刷新；撤销后这里自然停。
                    if community_consented && community_due {
                        let outcome = crate::community_nodes::refresh(&refresh_store).await;
                        last_community_attempt = std::time::Instant::now();
                        match &outcome {
                            crate::community_nodes::Outcome::Updated {
                                node_count,
                                added,
                                removed,
                                ..
                            } => log::info!(
                                "公开节点刷新：state=updated node_count={node_count} added={added} removed={removed}"
                            ),
                            crate::community_nodes::Outcome::Unchanged { node_count } => log::debug!(
                                "公开节点刷新：state=unchanged node_count={node_count}"
                            ),
                            crate::community_nodes::Outcome::Offline {
                                cached,
                                error,
                                reason,
                            } => log::warn!(
                                "公开节点刷新失败（cached={cached}）：reason={} error={error}",
                                reason.as_str()
                            ),
                            crate::community_nodes::Outcome::NotConsented => {
                                log::debug!("公开节点刷新跳过：state=not_consented")
                            }
                        }
                    }

                    // 订阅：与种子/公开节点不同，0 档**完全不自动刷新**（只手动）。
                    // 每个到期订阅独立任务：并发起跑、独立失败，一个慢的订阅不拖住
                    // 其他订阅，也不拖住本循环。刷新内部的 10 秒 HTTP 超时与 per-id
                    // in-flight 闸门负责限流；手动刷新占着闸门时这里拿到
                    // CONFLICT/refresh_in_progress，按「跳过」处理。
                    let now = crate::store::now_ms();
                    for id in crate::subscriptions::due_subscription_ids(
                        &refresh_store,
                        now,
                        minutes,
                    ) {
                        let store = Arc::clone(&refresh_store);
                        tauri::async_runtime::spawn(async move {
                            match crate::subscriptions::is_enabled(&store, &id) {
                                Ok(true) => {}
                                Ok(false) => {
                                    log::debug!("订阅定时刷新跳过：id={id} reason=disabled");
                                    return;
                                }
                                // 读库失败 ≠ 停用：单独 warn。
                                Err(error) => {
                                    log::warn!(
                                        "订阅定时刷新跳过：id={id} reason=read_failed code={}",
                                        error.code
                                    );
                                    return;
                                }
                            }
                            match crate::subscriptions::refresh_scheduled(&store, &id).await {
                                Ok(value) => {
                                    let state = value["state"].as_str().unwrap_or("unknown");
                                    match state {
                                        "updated" => log::info!(
                                            "订阅定时刷新：id={id} state=updated node_count={} added={} removed={}",
                                            value["node_count"],
                                            value["added"],
                                            value["removed"]
                                        ),
                                        "unchanged" => log::debug!(
                                            "订阅定时刷新：id={id} state=unchanged"
                                        ),
                                        _ => log::warn!(
                                            "订阅定时刷新：id={id} state={state} reason={}",
                                            value["reason"].as_str().unwrap_or("-")
                                        ),
                                    }
                                }
                                // 手动刷新正在跑：定时这次跳过，不记失败。
                                Err(error)
                                    if error
                                        .details
                                        .get("reason")
                                        .and_then(|reason| reason.as_str())
                                        == Some("refresh_in_progress") =>
                                {
                                    log::debug!(
                                        "订阅定时刷新跳过：id={id} reason=refresh_in_progress"
                                    );
                                }
                                // 只带 id 与 code/reason：订阅 URL 绝不进日志。
                                Err(error) => {
                                    let reason = error
                                        .details
                                        .get("reason")
                                        .and_then(|reason| reason.as_str())
                                        .unwrap_or("-");
                                    log::warn!(
                                        "订阅定时刷新失败：id={id} code={} reason={reason}",
                                        error.code
                                    );
                                }
                            }
                        });
                    }

                    first = false;
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
            });

            // 托盘失败不能阻止应用启动。
            if let Err(error) = lifecycle::setup_tray(app.handle(), tray_parts.clone()) {
                log::error!("托盘创建失败，应用继续运行：{error}");
            }
            // TUN 的数据面探测：代理模式由 manager 的 supervise 循环负责，
            // TUN 的 sing-box 不归 manager 管，需要独立的一条。
            lifecycle::spawn_tun_data_plane_loop(tray_parts.tun.clone());
            Ok(())
        })
        // 红灯 / Cmd+W：只隐藏，不退出、不提示。只对主窗口生效。
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                lifecycle::hide_main_window(window.app_handle());
            }
        })
        .invoke_handler({
            // 在**唯一的分发点**统一记录：前端点了什么命令、带了什么参数、多久返回。
            // 39 个命令逐个加日志既容易漏，也会让每个函数都变长。
            // debug 构建额外注册 tun_probe；release 的 handler 列表里没有它。
            // 两份列表必须保持一致（只差 tun_probe）；契约检查器按字面量核对注册。
            #[cfg(debug_assertions)]
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                agent::commands::ai_send_message,
                agent::commands::ai_cancel,
                agent::commands::runtime_status,
                agent::commands::quit_decision,
                agent::commands::trial_status,
                agent::commands::proxy_port_get,
                agent::commands::proxy_port_set,
                agent::commands::app_language_get,
                agent::commands::app_language_set,
                agent::commands::proxy_recovery_report,
                agent::commands::my_server_catalog,
                agent::commands::my_server_list,
                agent::commands::my_server_get,
                agent::commands::my_server_events,
                agent::commands::my_server_create,
                agent::commands::my_server_checkout,
                agent::commands::my_server_cancel_order,
                agent::commands::my_server_destroy,
                agent::commands::my_server_rebuild,
                agent::commands::my_server_credentials,
                agent::commands::my_server_sync,
                agent::commands::server_sync_interval_get,
                agent::commands::server_sync_interval_set,
                agent::commands::community_nodes_status,
                agent::commands::community_nodes_consent_set,
                agent::commands::community_nodes_revoke,
                agent::commands::community_nodes_refresh,
                agent::commands::node_rotate_credentials,
                agent::commands::node_upgrade_singbox,
                probe::node_probe_reachability,
                agent::commands::node_forget,
                agent::commands::node_remove,
                agent::commands::mobile_export_get,
                agent::commands::mobile_export_rotate,
                agent::commands::mobile_clients_qr,
                agent::commands::mobile_export_save_file,
                agent::commands::my_server_register_device,
                agent::commands::my_server_identity,
                agent::commands::my_server_login_start,
                agent::commands::my_server_login_verify,
                agent::commands::my_server_account,
                agent::commands::my_server_logout,
                agent::commands::my_servers_forget_owned,
                agent::commands::my_server_order_get,
                agent::commands::my_server_rename,
                agent::commands::my_server_wallet,
                agent::commands::my_server_billing_ledger,
                agent::commands::my_server_topup,
                agent::commands::subscription_list,
                agent::commands::subscription_get,
                agent::commands::subscription_create,
                agent::commands::subscription_update,
                agent::commands::subscription_set_enabled,
                agent::commands::subscription_refresh,
                agent::commands::subscription_delete,
                agent::commands::runtime_start,
                agent::commands::runtime_stop,
                agent::commands::core_info,
                agent::commands::core_check_updates,
                agent::commands::core_upgrade,
                agent::commands::core_cancel_upgrade,
                agent::commands::core_rollback,
                agent::commands::tun_helper_info,
                agent::commands::tun_helper_restart,
                agent::commands::config_list,
                agent::commands::config_detail,
                agent::commands::config_create,
                agent::commands::config_update,
                agent::commands::config_delete,
                agent::commands::config_activate,
                agent::commands::config_set_mode,
                agent::commands::node_import_url,
                agent::commands::node_import_text,
                agent::commands::node_import_file,
                agent::commands::issue_report_preference,
                agent::commands::issue_report_reveal,
                agent::commands::issue_report_mail,
                agent::commands::node_create,
                agent::commands::node_update,
                agent::commands::node_attach,
                agent::commands::node_switch,
                agent::commands::node_probe,
                agent::commands::node_probe_all,
                agent::commands::node_probe_cancel,
                agent::commands::node_probe_snapshot,
                agent::commands::route_get,
                agent::commands::route_set_mode,
                agent::commands::route_targets_set,
                agent::commands::default_profile_status,
                agent::commands::default_profile_refresh,
                agent::commands::rules_status,
                agent::commands::category_list,
                agent::commands::system_region,
                agent::commands::net_repair,
                agent::commands::network_force_reset,
                agent::commands::open_log_dir,
                agent::commands::ui_log,
                update::commands::app_update_status,
                update::commands::app_update_check,
                update::commands::app_update_install,
                claurst_session::ai_session_kickoff,
                agent::commands::open_external,
                agent::commands::tun_helper_open_settings,
                agent::commands::tun_helper_uninstall,
                agent::commands::chat_history,
                agent::commands::chat_delete,
                agent::commands::reply_user_question,
                agent::commands::list_pending_questions,
                agent::commands::deepseek_save_key,
                agent::commands::deepseek_key_status,
                agent::commands::deepseek_clear_key,
                agent::commands::llm_provider_list,
                agent::commands::llm_provider_save,
                agent::commands::llm_provider_delete,
                agent::commands::llm_provider_activate,
                agent::commands::llm_provider_test,
                agent::commands::rename_session,
                agent::commands::tun_probe,
            ];
            #[cfg(not(debug_assertions))]
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                agent::commands::ai_send_message,
                agent::commands::ai_cancel,
                agent::commands::runtime_status,
                agent::commands::quit_decision,
                agent::commands::trial_status,
                agent::commands::proxy_port_get,
                agent::commands::proxy_port_set,
                agent::commands::app_language_get,
                agent::commands::app_language_set,
                agent::commands::proxy_recovery_report,
                agent::commands::my_server_catalog,
                agent::commands::my_server_list,
                agent::commands::my_server_get,
                agent::commands::my_server_events,
                agent::commands::my_server_create,
                agent::commands::my_server_checkout,
                agent::commands::my_server_cancel_order,
                agent::commands::my_server_destroy,
                agent::commands::my_server_rebuild,
                agent::commands::my_server_credentials,
                agent::commands::my_server_sync,
                agent::commands::server_sync_interval_get,
                agent::commands::server_sync_interval_set,
                agent::commands::community_nodes_status,
                agent::commands::community_nodes_consent_set,
                agent::commands::community_nodes_revoke,
                agent::commands::community_nodes_refresh,
                agent::commands::node_rotate_credentials,
                agent::commands::node_upgrade_singbox,
                probe::node_probe_reachability,
                agent::commands::node_forget,
                agent::commands::node_remove,
                agent::commands::mobile_export_get,
                agent::commands::mobile_export_rotate,
                agent::commands::mobile_clients_qr,
                agent::commands::mobile_export_save_file,
                agent::commands::my_server_register_device,
                agent::commands::my_server_identity,
                agent::commands::my_server_login_start,
                agent::commands::my_server_login_verify,
                agent::commands::my_server_account,
                agent::commands::my_server_logout,
                agent::commands::my_servers_forget_owned,
                agent::commands::my_server_order_get,
                agent::commands::my_server_rename,
                agent::commands::my_server_wallet,
                agent::commands::my_server_billing_ledger,
                agent::commands::my_server_topup,
                agent::commands::subscription_list,
                agent::commands::subscription_get,
                agent::commands::subscription_create,
                agent::commands::subscription_update,
                agent::commands::subscription_set_enabled,
                agent::commands::subscription_refresh,
                agent::commands::subscription_delete,
                agent::commands::runtime_start,
                agent::commands::runtime_stop,
                agent::commands::core_info,
                agent::commands::core_check_updates,
                agent::commands::core_upgrade,
                agent::commands::core_cancel_upgrade,
                agent::commands::core_rollback,
                agent::commands::tun_helper_info,
                agent::commands::tun_helper_restart,
                agent::commands::config_list,
                agent::commands::config_detail,
                agent::commands::config_create,
                agent::commands::config_update,
                agent::commands::config_delete,
                agent::commands::config_activate,
                agent::commands::config_set_mode,
                agent::commands::node_import_url,
                agent::commands::node_import_text,
                agent::commands::node_import_file,
                agent::commands::issue_report_preference,
                agent::commands::issue_report_reveal,
                agent::commands::issue_report_mail,
                agent::commands::node_create,
                agent::commands::node_update,
                agent::commands::node_attach,
                agent::commands::node_switch,
                agent::commands::node_probe,
                agent::commands::node_probe_all,
                agent::commands::node_probe_cancel,
                agent::commands::node_probe_snapshot,
                agent::commands::route_get,
                agent::commands::route_set_mode,
                agent::commands::route_targets_set,
                agent::commands::default_profile_status,
                agent::commands::default_profile_refresh,
                agent::commands::rules_status,
                agent::commands::category_list,
                agent::commands::system_region,
                agent::commands::net_repair,
                agent::commands::network_force_reset,
                agent::commands::open_log_dir,
                agent::commands::ui_log,
                update::commands::app_update_status,
                update::commands::app_update_check,
                update::commands::app_update_install,
                claurst_session::ai_session_kickoff,
                agent::commands::open_external,
                agent::commands::tun_helper_open_settings,
                agent::commands::tun_helper_uninstall,
                agent::commands::chat_history,
                agent::commands::chat_delete,
                agent::commands::reply_user_question,
                agent::commands::list_pending_questions,
                agent::commands::deepseek_save_key,
                agent::commands::deepseek_key_status,
                agent::commands::deepseek_clear_key,
                agent::commands::llm_provider_list,
                agent::commands::llm_provider_save,
                agent::commands::llm_provider_delete,
                agent::commands::llm_provider_activate,
                agent::commands::llm_provider_test,
                agent::commands::rename_session,
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                // 界面调过任意命令，说明前端已经能收事件；退出确认据此选择应用内弹窗。
                crate::lifecycle::note_frontend_alive();
                let command = invoke.message.command().to_string();
                let args = describe_invoke_args(invoke.message.payload());
                let started = std::time::Instant::now();
                let handled = handler(invoke);
                let elapsed = started.elapsed().as_millis();
                if handled {
                    // runtime_status 是前端每 10 秒一次的轮询，降到 trace 免得刷满；
                    // 其它命令保持 debug。
                    if command == "runtime_status" {
                        log::trace!("命令 {command} {elapsed}ms args={args}");
                    } else {
                        log::debug!("命令 {command} {elapsed}ms args={args}");
                    }
                } else {
                    log::warn!("命令 {command} 没有对应的处理函数");
                }
                handled
            }
        })
        .build(tauri::generate_context!())
        .expect("Veyl 启动失败");

    app.run(move |handle, event| {
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
            // 实测 Cmd+Q 也可能带 Some(0)，不能用 code 区分来源。
            // 只认自己的 QUITTING：app.exit(0) 前已置位，二次触发时放行。
            if !lifecycle::should_intercept_exit(lifecycle::is_quitting(), code) {
                return;
            }
            api.prevent_exit();
            lifecycle::on_exit_requested(handle, exit_parts.clone());
        }
    });
}

/// 日志里只留路径最后两段：本地日志没必要写全路径。
fn short_path(path: &std::path::Path) -> String {
    let parts: Vec<_> = path
        .components()
        .rev()
        .take(2)
        .map(|part| part.as_os_str().to_string_lossy().to_string())
        .collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

/// 把命令参数渲染成一行：**先脱敏再序列化**，敏感字段永远是 `***`。
fn describe_invoke_args(body: &tauri::ipc::InvokeBody) -> String {
    match body {
        tauri::ipc::InvokeBody::Json(value) => crate::logging::redact_json(value).to_string(),
        tauri::ipc::InvokeBody::Raw(bytes) => format!("<raw {} 字节>", bytes.len()),
    }
}

/// 自建应用菜单：接管 Cmd+Q，并保留常用编辑/窗口快捷键。
/// 结构对齐 TweetPilot 的 main.rs（File / Edit / View / Window / Help）。
fn install_app_menu(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};

    let quit = MenuItemBuilder::with_id("app-quit", "退出 Veyl")
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;

    let file_menu = SubmenuBuilder::new(app, "文件")
        .close_window()
        .separator()
        .item(&quit)
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, "编辑")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    let view_menu = SubmenuBuilder::new(app, "显示").build()?;

    let window_menu = SubmenuBuilder::new(app, "窗口")
        .minimize()
        .maximize()
        .build()?;

    let help_menu = SubmenuBuilder::new(app, "帮助").build()?;

    let menu = MenuBuilder::new(app)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&view_menu)
        .item(&window_menu)
        .item(&help_menu)
        .build()?;
    app.set_menu(menu)?;
    Ok(())
}
