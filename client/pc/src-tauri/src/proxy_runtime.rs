//! system proxy 模式的运行时：以当前用户身份跑随包 sing-box，只监听 mixed 入站。
//!
//! 与 TUN 模式的区别：不经过特权 helper、不建 utun、不改路由；混合代理端口由
//! [`crate::proxy_ports`] 在 17890–17899 里挑，系统代理由 [`crate::proxy`] 设置。

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 起一个代理运行时后得到的连接信息。
#[derive(Debug, Clone)]
pub struct StartedProxy {
    pub pid: u32,
    pub clash_addr: String,
    pub clash_secret: String,
    pub mixed_port: u16,
}

/// 连接层只依赖这组动作：真实实现是 [`ProxyRuntime`]，测试用假实现。
pub trait RuntimeProcess: Send + Sync {
    fn start(
        &self,
        profile_id: &str,
        config: &Value,
        clash_port: u16,
        clash_secret: &str,
        mixed_port: u16,
    ) -> Result<StartedProxy, String>;
    fn stop(&self) -> Result<(), String>;
    fn is_alive(&self) -> bool;
    fn clash_api(&self) -> Option<(String, String)>;
    /// 启动时清理上次崩溃留下的进程（读元数据，确认命令行确实是我们的）。
    fn cleanup_stale(&self);
}

/// `<data_dir>/proxy-runtime.json`：崩溃后靠它找到并停掉孤儿进程。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeMeta {
    pid: u32,
    clash_port: u16,
    mixed_port: u16,
    config_id: String,
    config_path: String,
    exe: String,
    /// 进程创建时间（Windows 用）。Windows 拿不到别的进程的命令行，只能靠
    /// 「pid + 启动时间 + 镜像路径」三重核对，否则 pid 复用时可能误杀别人的进程。
    /// 老版本写的元数据没有这个字段，缺省为 None：那种情况一律不杀。
    #[serde(default)]
    creation: Option<u64>,
}

pub struct ProxyRuntime {
    binary: PathBuf,
    data_dir: PathBuf,
    child: Mutex<Option<Child>>,
    running: Mutex<Option<RuntimeMeta>>,
    /// Clash secret 只留在内存：元数据落盘，不额外多存一份。
    secret: Mutex<Option<String>>,
}

impl ProxyRuntime {
    pub fn new(binary: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            binary,
            data_dir,
            child: Mutex::new(None),
            running: Mutex::new(None),
            secret: Mutex::new(None),
        }
    }

    fn meta_path(&self) -> PathBuf {
        self.data_dir.join("proxy-runtime.json")
    }

    fn proxy_dir(&self) -> PathBuf {
        self.data_dir.join("proxy")
    }

    fn log_path(&self) -> PathBuf {
        self.data_dir.join("logs").join("sing-box-proxy.log")
    }

    fn config_path(&self, profile_id: &str) -> PathBuf {
        self.proxy_dir().join(format!("{profile_id}.json"))
    }
}

impl RuntimeProcess for ProxyRuntime {
    fn start(
        &self,
        profile_id: &str,
        config: &Value,
        clash_port: u16,
        clash_secret: &str,
        mixed_port: u16,
    ) -> Result<StartedProxy, String> {
        if self.is_alive() {
            return Err("代理运行时已经在跑".into());
        }
        crate::fsutil::ensure_private_dir(&self.proxy_dir())
            .map_err(|error| format!("创建代理配置目录失败：{error}"))?;
        let config_path = self.config_path(profile_id);
        // 配置里有节点凭据：0600 原子写。
        crate::fsutil::write_json(&config_path, config)
            .map_err(|error| format!("写代理配置失败：{error}"))?;
        // 从这里到 spawn 成功之间任何一步失败，都要把刚写下的这份配置删掉，
        // 别让节点凭据留在盘上。
        let remove_config = || {
            let _ = crate::fsutil::remove_file_if_exists(&config_path);
        };

        if let Some(log_dir) = self.log_path().parent() {
            let _ = std::fs::create_dir_all(log_dir);
        }
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
            .map_err(|error| {
                remove_config();
                format!("打开代理日志失败：{error}")
            })?;
        let log_err = log.try_clone().map_err(|error| {
            remove_config();
            format!("复制代理日志句柄失败：{error}")
        })?;

        let mut command = Command::new(&self.binary);
        command
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        // 代理运行时以当前用户身份在会话里跑：不传 CREATE_NO_WINDOW 时每次
        // 启动都会弹一个控制台窗口（Tauri 是 windows 子系统进程，拉起控制台
        // 程序必须显式隐藏；服务里那份 spawn 已经传了同样的标志）。
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(veyl_tun::windows::CREATE_NO_WINDOW);
        }
        let child = command.spawn().map_err(|error| {
            remove_config();
            format!(
                "启动随包内核失败（{}）：{error}",
                self.binary.display()
            )
        })?;
        // 应用退出兜底：挂进 KillOnJobClose 的作业对象——应用正常退出、崩溃、
        // 被任务管理器强杀，内核都由系统一并带走。失败就杀掉内核（fail-closed）：
        // 不留下没有 OS 兜底的常驻进程；元数据清扫与看门狗仍保留作纵深防御。
        #[cfg(windows)]
        let child = attach_kill_on_close_job(child, &self.binary).map_err(|error| {
            remove_config();
            error
        })?;
        let pid = child.id();

        let meta = RuntimeMeta {
            pid,
            clash_port,
            mixed_port,
            config_id: profile_id.to_string(),
            config_path: config_path.to_string_lossy().into_owned(),
            exe: self.binary.to_string_lossy().into_owned(),
            creation: process_creation(pid),
        };
        // 元数据写在进程起来之后：崩溃留下的孤儿在下一次启动能按它清理。
        let _ = crate::fsutil::write_json(&self.meta_path(), &meta);
        *self.running.lock().unwrap() = Some(meta);
        *self.secret.lock().unwrap() = Some(clash_secret.to_string());
        *self.child.lock().unwrap() = Some(child);

        Ok(StartedProxy {
            pid,
            clash_addr: format!("127.0.0.1:{clash_port}"),
            clash_secret: clash_secret.to_string(),
            mixed_port,
        })
    }

    fn stop(&self) -> Result<(), String> {
        let child = self.child.lock().unwrap().take();
        let meta = self.running.lock().unwrap().take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Ok(None) => {
                        // 万一是忽略 SIGTERM 的状态，补一刀。
                        #[cfg(unix)]
                        unsafe {
                            libc::kill(child.id() as i32, libc::SIGKILL);
                        }
                        let _ = child.wait();
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        *self.running.lock().unwrap() = None;
        *self.secret.lock().unwrap() = None;
        let _ = crate::fsutil::remove_file_if_exists(&self.meta_path());
        // 代理配置文件里有节点凭据：断开就删掉，别一直留在盘上。
        if let Some(meta) = meta {
            let _ = crate::fsutil::remove_file_if_exists(Path::new(&meta.config_path));
        }
        Ok(())
    }

    fn is_alive(&self) -> bool {
        let mut slot = self.child.lock().unwrap();
        let Some(child) = slot.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                *slot = None;
                false
            }
        }
    }

    fn clash_api(&self) -> Option<(String, String)> {
        let running = self.running.lock().unwrap().clone()?;
        let secret = self.secret.lock().unwrap().clone()?;
        Some((format!("127.0.0.1:{}", running.clash_port), secret))
    }

    fn cleanup_stale(&self) {
        let Ok(Some(meta)) = crate::fsutil::read_json::<RuntimeMeta>(&self.meta_path()) else {
            return;
        };
        // 配置里有节点 server 与密码：认不认得那个进程，都先把文件删掉。
        // 少删一次，凭据就永久留在盘上了（macOS 上本来就会删）。
        let _ = crate::fsutil::remove_file_if_exists(Path::new(&meta.config_path));
        let _ = crate::fsutil::remove_file_if_exists(&self.meta_path());
        if !pid_matches(&meta) {
            return;
        }
        log::warn!("清理上次遗留的代理运行时 pid={}", meta.pid);
        terminate_process(&meta);
    }
}

impl ProxyRuntime {
    pub fn binary(&self) -> &Path {
        &self.binary
    }
}

/// 把刚拉起的代理内核挂进 KillOnJobClose 的作业对象。
///
/// 失败分两种：进程已经退出（spawn→assign 之间自己退了，没有孤儿）就原样交回
/// 调用方，走既有的「启动后立刻退出」诊断；还活着就杀掉内核并报错（fail-closed），
/// 不留下一个没有 OS 级兜底的常驻进程。
#[cfg(windows)]
fn attach_kill_on_close_job(mut child: Child, binary: &Path) -> Result<Child, String> {
    match veyl_tun::windows::job::assign_to_global(child.id()) {
        Ok(()) => Ok(child),
        Err(error) => {
            // 进程已退出但仍被 Child 句柄持有的时候，实测 Assign 会返回
            // ERROR_ACCESS_DENIED：这没有孤儿，不能当成挂 job 失败。
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Ok(child);
            }
            let _ = child.kill();
            let _ = child.wait();
            Err(format!(
                "无法保证代理内核随应用退出（已停止内核 {}）：{error}",
                binary.display()
            ))
        }
    }
}

/// 起进程时记下创建时间：Windows 靠它 + pid + 镜像路径三重核对，避免 pid 复用时误杀。
fn process_creation(pid: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        veyl_tun::windows::process::creation_time(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        None
    }
}

/// 停掉确认是我们起的那个进程；认不出来就什么都不做。
fn terminate_process(meta: &RuntimeMeta) {
    #[cfg(unix)]
    unsafe {
        libc::kill(meta.pid as i32, libc::SIGTERM);
    }
    #[cfg(windows)]
    {
        use veyl_tun::windows::process::{terminate_if_ours, ProcessRecord, TerminateOutcome};
        let Some(creation) = meta.creation else {
            return;
        };
        let record = ProcessRecord {
            pid: meta.pid,
            creation,
            image: meta.exe.clone(),
        };
        match terminate_if_ours(&record, Duration::from_secs(5)) {
            TerminateOutcome::Killed | TerminateOutcome::Gone => {}
            other => log::warn!("没停掉遗留的代理内核 pid={}：{other:?}", meta.pid),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = meta;
    }
}

/// 进程还活着，并且命令行确实指向我们的二进制与配置文件。
fn pid_matches(meta: &RuntimeMeta) -> bool {
    #[cfg(unix)]
    {
        // kill(pid, 0) 只探测存在性；命令行用 ps 再确认一次，避免 pid 复用误杀。
        let exists = unsafe { libc::kill(meta.pid as i32, 0) } == 0;
        if !exists {
            return false;
        }
        let output = Command::new("/bin/ps")
            .args(["-p", &meta.pid.to_string(), "-o", "command="])
            .output();
        match output {
            Ok(output) => {
                let command = String::from_utf8_lossy(&output.stdout);
                command.contains(&meta.exe) && command.contains(&meta.config_path)
            }
            Err(_) => false,
        }
    }
    #[cfg(windows)]
    {
        use veyl_tun::windows::process::{matches, ProcessRecord};
        let Some(creation) = meta.creation else {
            return false;
        };
        matches(&ProcessRecord {
            pid: meta.pid,
            creation,
            image: meta.exe.clone(),
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = meta;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_runtime() -> (tempfile::TempDir, ProxyRuntime) {
        let dir = tempfile::tempdir().unwrap();
        // 故意挑一个不认识 `run -c` 的可执行文件：起来后立刻退出，用来验证
        // 「进程起来又退了」。Unix 用 `/bin/sleep`；Windows 用 `cmd.exe`
        // （它会把 `run` 当成一条命令执行，找不到就立刻失败退出）。
        #[cfg(windows)]
        let binary = PathBuf::from(
            std::env::var_os("COMSPEC")
                .unwrap_or_else(|| "C:\\Windows\\System32\\cmd.exe".into()),
        );
        #[cfg(not(windows))]
        let binary = PathBuf::from("/bin/sleep");
        let runtime = ProxyRuntime::new(binary, dir.path().to_path_buf());
        (dir, runtime)
    }

    /// 启动参数 `run -c <config>` 不会被这个可执行文件理解，进程会立刻退出。
    #[test]
    fn a_process_that_exits_is_not_alive() {
        let (_dir, runtime) = temp_runtime();
        let started = runtime
            .start("p1", &serde_json::json!({"outbounds": []}), 19090, "s", 17890)
            .unwrap();
        assert!(started.pid > 0);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!runtime.is_alive());
        runtime.stop().unwrap();
    }

    /// spawn→assign 竞态：进程在挂 job 前自己退出时，Assign 会失败
    /// （ERROR_ACCESS_DENIED）。没有孤儿，必须原样交回调用方走「启动后立刻
    /// 退出」的诊断，而不是报挂 job 失败。先等进程真正退出再调用，不赌时序。
    #[cfg(windows)]
    #[test]
    fn a_child_that_exited_before_attach_is_handed_back() {
        let binary = PathBuf::from(
            std::env::var_os("COMSPEC")
                .unwrap_or_else(|| "C:\\Windows\\System32\\cmd.exe".into()),
        );
        let mut child = Command::new(&binary)
            .args(["/C", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match child.try_wait().unwrap() {
                Some(_) => break,
                None if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                None => panic!("子进程没有在 10 秒内退出"),
            }
        }
        let child = attach_kill_on_close_job(child, &binary)
            .expect("已退出的进程没有孤儿，必须交回调用方");
        drop(child);
    }

    #[test]
    fn cleanup_only_touches_our_own_process() {
        let (_dir, runtime) = temp_runtime();
        // 元数据指向一个不存在的进程：只清文件，不杀别人。
        let meta = RuntimeMeta {
            pid: 999_999,
            clash_port: 1,
            mixed_port: 2,
            config_id: "p1".into(),
            config_path: "/nonexistent".into(),
            exe: "/nonexistent".into(),
            creation: None,
        };
        crate::fsutil::write_json(&runtime.meta_path(), &meta).unwrap();
        runtime.cleanup_stale();
        assert!(!runtime.meta_path().exists());
    }

    /// 认不出那个进程也要删掉含凭据的配置：少删一次就是凭据永久留在盘上。
    #[test]
    fn a_stale_config_with_credentials_is_removed_even_without_a_matching_process() {
        let (dir, runtime) = temp_runtime();
        let config = dir.path().join("proxy").join("p1.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, r#"{"outbounds":[{"password":"s3cret"}]}"#).unwrap();
        let meta = RuntimeMeta {
            pid: 999_999,
            clash_port: 1,
            mixed_port: 2,
            config_id: "p1".into(),
            config_path: config.to_string_lossy().into_owned(),
            exe: "/nonexistent".into(),
            creation: None,
        };
        crate::fsutil::write_json(&runtime.meta_path(), &meta).unwrap();

        runtime.cleanup_stale();

        assert!(!config.exists(), "含节点凭据的配置必须被删掉");
        assert!(!runtime.meta_path().exists());
    }
}
