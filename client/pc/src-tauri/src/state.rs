//! 进程内共享状态：配置存储、密钥存储、HTTP 客户端、数据目录。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::app_settings::SettingsStore;
use crate::connection::ConnectionManager;
use crate::error::AppResult;
use crate::secrets::{self, SecretStore};
use crate::store::Store;
use veyl_tun::helper_update::HelperUpdater;

/// 内核校验用的临时目录。启动时清一次：崩溃可能在里面留下含节点密码的配置。
pub const STAGING_DIR: &str = "staging";

pub struct AppState {
    pub data_dir: PathBuf,
    /// 随包 sing-box 的路径：代理模式与未连接时的测速都用它。
    pub sing_box: PathBuf,
    pub store: Store,
    pub secrets: Arc<dyn SecretStore>,
    pub http: reqwest::Client,
    pub connection: Arc<ConnectionManager>,
    /// helper 构建检查与断开后自助升级（与主 App 同一条路径）。
    pub helper: Arc<HelperUpdater>,
    /// 应用级设置（目前只有启动时自动连接）。
    pub settings: SettingsStore,
    /// 自动同步与手动刷新串行化：同一时刻只刷新一份配置，避免两次写入交叉。
    pub sync_lock: tokio::sync::Mutex<()>,
    /// 退出流程是否已经开始：`RunEvent::ExitRequested` 会再来一次，不能重复拦。
    pub shutdown_started: AtomicBool,
}

impl AppState {
    pub fn new(data_dir: PathBuf, service: &str, sing_box: PathBuf) -> AppResult<Self> {
        let store = Store::new(&data_dir)?;
        let _ = crate::fsutil::remove_dir_if_exists(&data_dir.join(STAGING_DIR));
        let secrets = secrets::open(&data_dir, service);
        let http = crate::fetch::client()?;
        let settings = SettingsStore::load(&data_dir);
        let session = Arc::new(veyl_tun::session::TunSession::new(veyl_tun::privilege::select()));
        let helper = Arc::new(HelperUpdater::new(session.backend()));
        let runtime = Arc::new(crate::proxy_runtime::ProxyRuntime::new(
            sing_box.clone(),
            data_dir.clone(),
        ));
        // macOS 连接/断开的系统代理改走常驻 helper 的批量 `proxy_exec`：
        // 探测、一次性授权安装与 TUN 冲突判定都在控制器内部完成。
        #[cfg(target_os = "macos")]
        let proxy = Arc::new(
            crate::proxy::ProxyController::new(&proxy_data_dir(&data_dir))
                .with_helper_support(session.backend(), Arc::clone(&helper)),
        );
        #[cfg(not(target_os = "macos"))]
        let proxy = Arc::new(crate::proxy::ProxyController::new(&proxy_data_dir(&data_dir)));
        let connection = Arc::new(ConnectionManager::new(
            session,
            http.clone(),
            runtime,
            proxy,
            helper.clone(),
        ));
        // 隧道被外部停掉（双隧道接管 / helper 被杀）时，让会话发现的断开
        // 也走 `connection-changed`，否则界面会一直停在「已连接」。
        connection.install_session_observer();
        Ok(Self {
            data_dir,
            sing_box,
            store,
            secrets,
            http,
            connection,
            helper,
            settings,
            sync_lock: tokio::sync::Mutex::new(()),
            shutdown_started: AtomicBool::new(false),
        })
    }

    #[cfg(test)]
    pub fn for_tests(data_dir: PathBuf) -> Self {
        crate::tun_identity::install();
        let http = crate::fetch::client().expect("测试网络客户端可用");
        let session = Arc::new(veyl_tun::session::TunSession::new(veyl_tun::privilege::select()));
        let helper = Arc::new(HelperUpdater::new(session.backend()));
        Self {
            store: Store::new(&data_dir).expect("测试目录可写"),
            sing_box: PathBuf::from("/nonexistent/sing-box"),
            secrets: Arc::new(secrets::MemoryStore::new()),
            connection: Arc::new(ConnectionManager::for_tests(session, http.clone())),
            helper,
            http,
            settings: SettingsStore::load(&data_dir),
            sync_lock: tokio::sync::Mutex::new(()),
            data_dir,
            shutdown_started: AtomicBool::new(false),
        }
    }

    /// 测试用：换上带可替换协作对象的连接管理器。
    ///
    /// 命令里「快照 → 等待窗口 → 写回」那类路径要停下来，只能靠替身（控制口替身、
    /// `stop()` 卡住的运行时替身）；协作对象由 [`ConnectionManager::for_tests_with`]
    /// 注入，这里只负责把它接进 state。
    #[cfg(test)]
    pub fn set_connection_for_tests(&mut self, connection: Arc<ConnectionManager>) {
        self.connection = connection;
    }
}

/// 代理租约与看门狗的数据目录：`~/.veyl-cli`。
///
/// **不能用 Tauri 应用数据目录**：看门狗不链 Tauri，只认 HOME 下的这个路径。
/// Windows 上没有 `HOME`（那是 `USERPROFILE`），也没有看门狗；取不到家目录时
/// 退回应用数据目录，行为仍是对的。
pub fn proxy_data_dir(data_dir: &std::path::Path) -> PathBuf {
    home_dir()
        .unwrap_or_else(|| data_dir.to_path_buf())
        .join(crate::tun_identity::DATA_DIR_NAME)
}

fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key).map(PathBuf::from)
}
