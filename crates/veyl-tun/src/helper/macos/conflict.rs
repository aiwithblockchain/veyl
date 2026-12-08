//! 同机两个产品的 TUN 冲突裁决（macOS，契约 `tun-backend.md` §2.3）。
//!
//! 背景（2026-12-08 真机）：veyl 的 TUN 连接中再让 veyl-cli 连 TUN，两条隧道
//! 同时承载默认路由（utun4 172.19.0.1 / utun5 172.20.0.1，路由表被瓜分），
//! 主 App 毫无感知。与 Windows 同一产品决议：**任何时刻最多一条隧道，后连者
//! 生效**。后启动的 helper 在 spawn 自己的内核之前停掉对方的 sing-box；对方
//! helper 走既有的「子进程退出」清理并还原系统 DNS，客户端凭 5 秒状态对账
//! 回到未连接。
//!
//! **为什么这里跨产品硬编码信任根与镜像名**：`Identity` 只描述「自己」，拿不到
//! 对方的身份。两个产品的信任根与 helper 镜像名是固定的发布契约，改名必须
//! 同时改这里与对方 App 的身份（有单测钉住）。
//!
//! 判定是纯函数（[`select_kernels`]），进程枚举与终止在 [`take_over`] 里做。

use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::trust;

/// 主应用（veyl）的信任根：`identity.trust_root`。
pub const APP_TRUST_ROOT: &str = "/Library/Application Support/Veyl";
/// veyl-cli 的信任根：`client/pc/src-tauri/src/tun_identity.rs`。
pub const CLI_TRUST_ROOT: &str = "/Library/Application Support/veyl-cli";
/// 主应用的 helper 镜像名。
pub const APP_HELPER_IMAGE: &str = "veyl-helper";
/// veyl-cli 的 helper 镜像名。
pub const CLI_HELPER_IMAGE: &str = "veyl-cli-helper";

/// 停对方内核的退出等待上限（契约 §2.3，与 Windows 同值）。
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// TUN 产品。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Veyl,
    VeylCli,
}

impl Product {
    /// 从本产品自己的信任根识别产品；不认识返回 `None`（测试身份、改坏的身份）。
    pub fn from_trust_root(root: &str) -> Option<Self> {
        match root {
            APP_TRUST_ROOT => Some(Product::Veyl),
            CLI_TRUST_ROOT => Some(Product::VeylCli),
            _ => None,
        }
    }

    pub fn trust_root(self) -> &'static str {
        match self {
            Product::Veyl => APP_TRUST_ROOT,
            Product::VeylCli => CLI_TRUST_ROOT,
        }
    }

    pub fn helper_image(self) -> &'static str {
        match self {
            Product::Veyl => APP_HELPER_IMAGE,
            Product::VeylCli => CLI_HELPER_IMAGE,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Product::Veyl => "Veyl",
            Product::VeylCli => "veyl-cli",
        }
    }

    pub fn counterpart(self) -> Self {
        match self {
            Product::Veyl => Product::VeylCli,
            Product::VeylCli => Product::Veyl,
        }
    }
}

/// 本次启动对应的「对方」产品；认不出自己的身份时不做裁决。
pub fn counterpart_of(own_trust_root: &str) -> Option<Product> {
    Product::from_trust_root(own_trust_root).map(Product::counterpart)
}

/// 枚举到的一个进程：pid、父 pid、可执行文件、父进程可执行文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub exe: PathBuf,
    pub parent_exe: Option<PathBuf>,
}

/// 该路径是不是某个产品运行时目录里的 sing-box：`<root>/runtime/<完整哈希>/sing-box`。
///
/// 结构逐级核对：只认我们自己 staged 出来的形态。任何目录层级、名字或哈希
/// 对不上都不算——不能凭「名字里有 sing-box」就去杀。
fn is_kernel_path(root: &str, exe: &Path) -> bool {
    let Ok(relative) = exe.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<Component> = relative.components().collect();
    if parts.len() != 3 {
        return false;
    }
    fn name<'a>(component: &'a Component<'a>) -> Option<&'a str> {
        match component {
            Component::Normal(value) => value.to_str(),
            _ => None,
        }
    }
    name(&parts[0]) == Some("runtime")
        && name(&parts[1]).is_some_and(trust::is_full_sha256)
        && name(&parts[2]) == Some("sing-box")
}

/// 纯判定：`info` 是否对方产品的内核。
///
/// 两个条件缺一不可：可执行文件是对方 staged 的 sing-box，父进程镜像是对方
/// helper。只凭路径会在对方 helper 崩溃后误杀孤儿（那是对方的恢复目标），
/// 只凭父进程会在同进程组里误杀别的子进程。
fn kernel_of(other: Product, info: &ProcInfo) -> bool {
    if !is_kernel_path(other.trust_root(), &info.exe) {
        return false;
    }
    info.parent_exe
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        == Some(other.helper_image())
}

/// 纯选择：对方当前在跑的内核（pid + 可执行文件，用于终止后再核对）。
pub fn select_kernels(other: Product, procs: &[ProcInfo]) -> Vec<(u32, PathBuf)> {
    procs
        .iter()
        .filter(|info| kernel_of(other, info))
        .map(|info| (info.pid, info.exe.clone()))
        .collect()
}

/// `ps -axo pid=,ppid=` 的输出解析。坏行跳过，不让一行噪音挡住整次裁决。
fn parse_ps_pairs(text: &str) -> Vec<(u32, u32)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let ppid = fields.next()?.parse().ok()?;
            Some((pid, ppid))
        })
        .collect()
}

fn process_table() -> Result<Vec<(u32, u32)>, String> {
    let output = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-axo", "pid=,ppid="])
        .output()
        .map_err(|error| format!("枚举进程失败：{error}"))?;
    if !output.status.success() {
        return Err("枚举进程失败：ps 退出状态非零".into());
    }
    Ok(parse_ps_pairs(&String::from_utf8_lossy(&output.stdout)))
}

/// 内核是否仍在运行。
///
/// 僵尸不算：它已经不持有任何网络状态，父进程只是还没来得及收尸——把僵尸当
/// 失败会让「后连者」在本该成功的时序里起不来。所以除了存活，还要复核可执行
/// 文件没变（防 pid 复用），并排除 `Z` 状态。
fn still_running(pid: u32, exe: &Path) -> bool {
    if !super::process_alive(pid) {
        return false;
    }
    match super::process_exe(pid) {
        Some(current) if current == exe => {}
        _ => return false,
    }
    !is_zombie(pid)
}

fn is_zombie(pid: u32) -> bool {
    let Ok(output) = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim_start()
        .starts_with('Z')
}

/// 接管对方的隧道：找到对方内核 → SIGTERM → 等退出 ≤5 秒。
///
/// 返回 `Ok(Some(对方))` 表示确实停掉了对方的内核；`Ok(None)` 表示没有冲突，
/// 或本产品身份不认识（不做裁决）。任何一步失败都返回原因，由调用方按启动失败
/// 处理——宁可起不来，也不双隧道共存。
///
/// 调用方负责时机：`sing-box check` 与启动预算检查都通过之后、spawn 之前。
/// 接管发生在预算检查之后，不会让预算检查失败；最坏 25+5 秒才 spawn，仍远低于
/// 90 秒回复上限。
pub(super) fn take_over() -> Result<Option<Product>, String> {
    let Some(other) = counterpart_of(crate::identity::trust_root()) else {
        return Ok(None);
    };

    let mut procs = Vec::new();
    for (pid, ppid) in process_table()? {
        let Some(exe) = super::process_exe(pid) else {
            continue;
        };
        procs.push(ProcInfo {
            pid,
            ppid,
            exe,
            parent_exe: super::process_exe(ppid),
        });
    }
    // 判定只走 `select_kernels`：枚举与判定分开，逻辑只有一份。
    let kernels = select_kernels(other, &procs);
    if kernels.is_empty() {
        return Ok(None);
    }

    // 枚举与 kill 之间有一个窗口：pid 可能被复用。与 `still_running` 同口径，
    // 发信号前逐个复核可执行文件没变，不一致就跳过——不杀不是对方内核的进程。
    let mut signalled = Vec::new();
    for (pid, exe) in &kernels {
        if super::process_exe(*pid).as_deref() != Some(exe.as_path()) {
            continue;
        }
        // SAFETY: 只发 SIGTERM，没有内存访问。
        unsafe { libc::kill(*pid as libc::pid_t, libc::SIGTERM) };
        signalled.push((*pid, exe.clone()));
    }
    if signalled.is_empty() {
        return Ok(None);
    }

    let deadline = Instant::now() + STOP_TIMEOUT;
    loop {
        if signalled.iter().all(|(pid, exe)| !still_running(*pid, exe)) {
            return Ok(Some(other));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} 的隧道内核没有在 {} 秒内退出",
                other.display_name(),
                STOP_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel(root: &str, digest: &str) -> PathBuf {
        PathBuf::from(root)
            .join("runtime")
            .join(digest)
            .join("sing-box")
    }

    fn helper(product: Product) -> PathBuf {
        PathBuf::from(product.trust_root())
            .join("Contents")
            .join("MacOS")
            .join(product.helper_image())
    }

    fn proc(pid: u32, exe: PathBuf, parent: PathBuf) -> ProcInfo {
        ProcInfo {
            pid,
            ppid: 1,
            exe,
            parent_exe: Some(parent),
        }
    }

    #[test]
    fn each_product_selects_the_counterpart_from_its_own_trust_root() {
        assert_eq!(counterpart_of(APP_TRUST_ROOT), Some(Product::VeylCli));
        assert_eq!(counterpart_of(CLI_TRUST_ROOT), Some(Product::Veyl));
    }

    #[test]
    fn an_unknown_identity_never_arbitrates() {
        // 测试身份或将来某次改名的身份：认不出是谁，不做冲突检测。
        assert_eq!(counterpart_of("veyl-tun-test"), None);
        assert_eq!(counterpart_of(""), None);
    }

    /// 信任根与 helper 镜像是跨产品硬编码：改任何一侧都必须同时改这里与
    /// 对方 App 的 identity，否则冲突检测静默失效、重新变成双隧道。
    #[test]
    fn the_cross_product_names_are_stable_and_distinct() {
        assert_eq!(APP_TRUST_ROOT, "/Library/Application Support/Veyl");
        assert_eq!(CLI_TRUST_ROOT, "/Library/Application Support/veyl-cli");
        assert_eq!(APP_HELPER_IMAGE, "veyl-helper");
        assert_eq!(CLI_HELPER_IMAGE, "veyl-cli-helper");
        assert_ne!(APP_TRUST_ROOT, CLI_TRUST_ROOT);
        assert_ne!(APP_HELPER_IMAGE, CLI_HELPER_IMAGE);
    }

    #[test]
    fn kernels_under_the_other_root_with_the_other_helper_parent_are_selected() {
        let digest = "a".repeat(64);
        let procs = vec![
            // 对方内核：路径与父镜像都对。
            proc(
                38113,
                kernel(CLI_TRUST_ROOT, &digest),
                helper(Product::VeylCli),
            ),
            // 自己的内核：不能动（本侧替换语义已处理）。
            proc(
                31365,
                kernel(APP_TRUST_ROOT, &digest),
                helper(Product::Veyl),
            ),
        ];
        // 参数是「要停的那一方」：Veyl 启动时选 CLI 的内核，反之亦然。
        assert_eq!(
            select_kernels(Product::VeylCli, &procs),
            vec![(38113, kernel(CLI_TRUST_ROOT, &digest))]
        );
        assert_eq!(
            select_kernels(Product::Veyl, &procs),
            vec![(31365, kernel(APP_TRUST_ROOT, &digest))]
        );
    }

    #[test]
    fn a_kernel_whose_parent_is_not_the_other_helper_is_left_alone() {
        let digest = "b".repeat(64);
        let cases = vec![
            // 父进程不认识（孤儿被 launchd 收养、或别人的 sing-box）。
            proc(
                1,
                kernel(CLI_TRUST_ROOT, &digest),
                PathBuf::from("/sbin/launchd"),
            ),
            // 父进程是另一方的 helper（不该出现，但不能凭路径杀）。
            proc(2, kernel(CLI_TRUST_ROOT, &digest), helper(Product::Veyl)),
            // 拿不到父进程信息。
            ProcInfo {
                pid: 3,
                ppid: 1,
                exe: kernel(CLI_TRUST_ROOT, &digest),
                parent_exe: None,
            },
        ];
        assert!(select_kernels(Product::VeylCli, &cases).is_empty());
    }

    #[test]
    fn paths_that_only_resemble_a_kernel_are_not_selected() {
        let digest = "c".repeat(64);
        let lookalikes = vec![
            // 哈希目录名不是完整 sha256。
            PathBuf::from(CLI_TRUST_ROOT)
                .join("runtime")
                .join("not-a-digest")
                .join("sing-box"),
            // 多一级 / 少一级目录。
            PathBuf::from(CLI_TRUST_ROOT)
                .join("runtime")
                .join(&digest)
                .join("bin")
                .join("sing-box"),
            PathBuf::from(CLI_TRUST_ROOT)
                .join("runtime")
                .join("sing-box"),
            // 名字只是像（不是我们 staged 的那个文件名）。
            PathBuf::from(CLI_TRUST_ROOT)
                .join("runtime")
                .join(&digest)
                .join("sing-box-old"),
            // 完全在信任根之外。
            PathBuf::from("/tmp/runtime").join(&digest).join("sing-box"),
        ];
        let procs: Vec<ProcInfo> = lookalikes
            .into_iter()
            .enumerate()
            .map(|(index, exe)| proc(index as u32 + 10, exe, helper(Product::VeylCli)))
            .collect();
        assert!(select_kernels(Product::VeylCli, &procs).is_empty());
    }

    #[test]
    fn the_process_table_parser_skips_noise() {
        let text = "  31365   1\n  38113 31365\n\ngarbage\n42\n";
        assert_eq!(parse_ps_pairs(text), vec![(31365, 1), (38113, 31365)]);
    }
}
