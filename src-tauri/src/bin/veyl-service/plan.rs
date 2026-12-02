//! `--install` / `--uninstall` 的纯逻辑：参数、路径、幂等与回滚决策。
//!
//! 不碰任何 Windows API，macOS 上也能编译与测试；真正的 SCM 调用在
//! `install.rs`（`cfg(windows)`）。

use std::path::{Component, Path, PathBuf};

pub const EXIT_OK: i32 = 0;
pub const EXIT_NOT_ELEVATED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_FAILED: i32 = 3;
/// 卸载：服务已删掉，但数据目录/二进制清理失败（安装器据此给不同提示）。
pub const EXIT_DATA_FAILED: i32 = 4;
/// 另一个安装/卸载正在进行（跨进程命名互斥没取到）。
pub const EXIT_BUSY: i32 = 5;

/// 目录名与 `veyl_tun::identity::install_dir_name()` 一致；这里不依赖它，
/// 纯逻辑模块要在 macOS 上独立编译。
const INSTALL_DIR_NAME: &str = "Veyl";
const SERVICE_EXE_NAME: &str = "veyl-service.exe";
const CLIENT_EXE_NAME: &str = "veyl.exe";
const CLIENT_PIN_FILE_NAME: &str = "client.sha256";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `start = false` 对应 `--no-start`（开发脚本的 `-NoStart`）。
    Install { start: bool },
    /// `already_elevated` 是自提权重启时带上的隐藏参数：再次未被提权就失败，
    /// 不再递归拉起自己。
    Uninstall { already_elevated: bool },
}

/// 解析完整的参数列表（含子命令本身）。
pub fn parse_command(args: &[String]) -> Result<Command, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Err("缺少子命令".into());
    };
    let rest = &args[1..];
    match first {
        "--install" => match rest {
            [] => Ok(Command::Install { start: true }),
            [flag] if flag == "--no-start" => Ok(Command::Install { start: false }),
            [other] => Err(format!("--install 不支持参数 {other}")),
            _ => Err("--install 参数过多".into()),
        },
        "--uninstall" => match rest {
            [] => Ok(Command::Uninstall {
                already_elevated: false,
            }),
            [flag] if flag == "--elevated" => Ok(Command::Uninstall {
                already_elevated: true,
            }),
            [other] => Err(format!("--uninstall 不支持参数 {other}")),
            _ => Err("--uninstall 参数过多".into()),
        },
        other => Err(format!("未知子命令：{other}")),
    }
}

pub fn install_target(program_files: &Path) -> PathBuf {
    program_files.join(INSTALL_DIR_NAME).join(SERVICE_EXE_NAME)
}

pub fn install_dir(program_files: &Path) -> PathBuf {
    program_files.join(INSTALL_DIR_NAME)
}

/// 随包运行时文件名：`--install` 把它们从 App 目录的 `resources/runtime`
/// 复制到安装目录的 `runtime`。安装阶段不做哈希校验——TUN 启动时
/// （`runtime::resolve` 只在 `start` 请求里调用）会按编译进二进制的哈希核对，
/// 对不上就失败关闭。
pub const RUNTIME_FILES: [&str; 2] = ["sing-box.exe", "wintun.dll"];

/// `--install` 的运行时来源：sidecar 旁边的 `resources/runtime`。
/// NSIS 把 `resources/` 与 `veyl-service.exe` 装进同一个 App 目录；
/// `target/debug` 的开发安装没有这个目录（debug 构建跳过，release 视为包装残缺）。
pub fn runtime_source_dir(source_sidecar: &Path) -> PathBuf {
    source_sidecar
        .parent()
        .unwrap_or(Path::new(""))
        .join("resources")
        .join("runtime")
}

/// 运行时安装目标：sidecar 所在目录下的 `runtime`（即 `%ProgramFiles%\Veyl\runtime`）。
/// 服务 `runtime::resolve` 只从安装目录的 `runtime` 读运行时。
pub fn runtime_target_dir(target_sidecar: &Path) -> PathBuf {
    target_sidecar
        .parent()
        .unwrap_or(Path::new(""))
        .join("runtime")
}

/// 随包规则归档所在目录：sidecar 旁边的 `resources/rules`（与运行时同源，
/// NSIS 把 `resources/` 与 `veyl-service.exe` 装进同一个 App 目录）。
pub fn rules_source_dir(source_sidecar: &Path) -> PathBuf {
    source_sidecar
        .parent()
        .unwrap_or(Path::new(""))
        .join("resources")
        .join("rules")
}

/// 选出随包规则归档：`veyl-rules-*.tar.zst` 里按文件名最新的一份。
///
/// 无归档（例如 `target/debug` 的开发安装）返回 `None`；debug/release 的
/// 差异处理在 install.rs（debug 跳过，release 失败关闭）。
pub fn bundled_rules_archive(source_sidecar: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(rules_source_dir(source_sidecar)).ok()?;
    let mut archives: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .map(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with("veyl-rules-") && name.ends_with(".tar.zst")
                    })
                    .unwrap_or(false)
        })
        .collect();
    archives.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    archives.pop()
}

/// 归档文件名里的版本段（`veyl-rules-<version>.tar.zst`），用于安装日志。
pub fn rules_archive_version(archive: &Path) -> Option<String> {
    let name = archive.file_name()?.to_str()?;
    let version = name.strip_prefix("veyl-rules-")?.strip_suffix(".tar.zst")?;
    (!version.is_empty()).then(|| version.to_string())
}

/// 服务端规则集目录：`<Veyl 数据目录>/rules`。
/// 服务端 `rule_index()` 非递归读取 `*.srs`，文件名 stem 即配置里的 `rule_set` tag。
pub fn rules_target_dir(data_root: &Path) -> PathBuf {
    data_root.join("rules")
}

/// 安装期间的规则 staging 根目录：位于数据目录内（继承受保护 DACL），
/// 解压与平铺都在其下，成败都会整体清理。
pub fn rules_staging_dir(data_root: &Path, pid: u32) -> PathBuf {
    data_root.join(format!("rules.staging-{pid}"))
}

/// 规则 id → 平铺文件名 `<id>.srs`。
///
/// id 会直接成为文件名：拒绝空串、`/`、`\`、`..`、`.`、盘符/ADS 的 `:`，
/// 以及其它任何非普通路径成分（绝对路径、前缀）。另外拒绝尾点/尾空格
/// （Win32 会静默去掉它们）与 Windows 保留设备名（`CON.srs` 也会被解析成
/// 设备）；随包 manifest 没有这类 id，属防御纵深。
pub fn rule_file_name(id: &str) -> Option<String> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains(':') {
        return None;
    }
    if id.ends_with('.') || id.ends_with(' ') || is_reserved_device_name(id) {
        return None;
    }
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Some(format!("{id}.srs")),
        _ => None,
    }
}

/// Windows 保留设备名（大小写不敏感）。Win32 只看第一个点之前的部分，
/// 所以 `CON.txt` 同样命中；比较前去掉尾部空格（Win32 会忽略它们）。
fn is_reserved_device_name(id: &str) -> bool {
    let base = id.split('.').next().unwrap_or(id).trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (bytes.starts_with(b"COM") || bytes.starts_with(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

/// `program_data` 是 **ProgramData 根目录**，返回值才是 Veyl 数据目录。
/// 全仓只允许经由这里得到数据目录，避免把已经含 `Veyl` 的路径再拼一次。
pub fn data_dir(program_data: &Path) -> PathBuf {
    program_data.join(INSTALL_DIR_NAME)
}

/// 安装器来源：sidecar 同目录的 `veyl.exe`（被钉住的客户端镜像）。
pub fn client_exe_beside(sidecar: &Path) -> PathBuf {
    sidecar
        .parent()
        .unwrap_or(Path::new(""))
        .join(CLIENT_EXE_NAME)
}

/// 客户端哈希钉住文件：`<Veyl 数据目录>/state/client.sha256`。
/// 目录由 `ensure_data_layout` 创建：Users 只读，只有 SYSTEM/Administrators 能写。
pub fn client_pin_path(data_root: &Path) -> PathBuf {
    data_root.join("state").join(CLIENT_PIN_FILE_NAME)
}

/// 钉住文件的规范内容：单行 `v1 <64 位小写 hex>` + 换行；非法哈希返回 `None`。
pub fn format_client_pin(hash_hex: &str) -> Option<String> {
    if hash_hex.len() != 64 || !hash_hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("v1 {}\n", hash_hex.to_ascii_lowercase()))
}

/// 严格解析钉住文件：只接受单行 `v1 <64 位 hex>`（可带一个结尾换行），
/// 大小写均可、返回小写 hex；缺失前缀 / 长度不符 / 非 hex / 多余行 → `None`。
///
/// 生产安装流程只写不读；服务端 `peer::check_client_hash` 与 App 的 stale
/// 判定各有一份读取实现（分属不同 crate）。这里保留一份并配单测，锁定格式契约。
#[cfg(test)]
pub fn parse_client_pin(text: &str) -> Option<String> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.contains('\n') || line.contains('\r') {
        return None;
    }
    let hash = line.strip_prefix("v1 ")?;
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(hash.to_ascii_lowercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceState {
    pub installed: bool,
    pub running: bool,
}

// 生产安装流程在 install.rs 里内联了相同的判断；这两个只被本文件的单测使用。
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPlan {
    /// 没有同名服务：新建。
    Create,
    /// 已有服务：先停、换二进制、再启动。
    Replace,
}

#[cfg(test)]
pub fn plan_install(state: ServiceState) -> InstallPlan {
    if state.installed {
        InstallPlan::Replace
    } else {
        InstallPlan::Create
    }
}

/// 安装成功后的启动决策：`--install`（不带 `--no-start`）必须让服务最终在运行，
/// 不论它原本是否存在、是否停着——否则界面按退出码判成功、后台却仍不可用，
/// 会反复重试。原本是否运行只影响**失败回滚**，不影响成功路径。
pub fn starts_after_install(start_requested: bool, _state_before: ServiceState) -> bool {
    start_requested
}

/// 失败时的回滚范围：别把用户原本就有的东西删掉。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rollback {
    /// 删掉本次复制进去的二进制（复制前它不存在）。
    pub remove_binary: bool,
    /// 删掉本次注册的服务。
    pub delete_service: bool,
}

pub fn rollback(target_existed: bool, created_service: bool) -> Rollback {
    Rollback {
        remove_binary: !target_existed,
        delete_service: created_service,
    }
}

/// `MoveFileExW(REPLACE_EXISTING)` 的重试判定：服务进程还没完全退出时，
/// 内核仍引用旧映像，替换会短暂返回「拒绝访问」(5) 或「共享冲突」(32)。
/// 只有这两个错误值得退避重试；其余错误重试也不会变。
pub fn replace_retryable(code: u32) -> bool {
    matches!(code, 5 | 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn install_and_uninstall_parse_cleanly() {
        assert_eq!(
            parse_command(&args(&["--install"])),
            Ok(Command::Install { start: true })
        );
        assert_eq!(
            parse_command(&args(&["--install", "--no-start"])),
            Ok(Command::Install { start: false })
        );
        assert_eq!(
            parse_command(&args(&["--uninstall"])),
            Ok(Command::Uninstall {
                already_elevated: false
            })
        );
        assert_eq!(
            parse_command(&args(&["--uninstall", "--elevated"])),
            Ok(Command::Uninstall {
                already_elevated: true
            })
        );
    }

    #[test]
    fn extra_or_unknown_arguments_are_usage_errors() {
        for bad in [
            args(&[]),
            args(&["--install", "--force"]),
            args(&["--install", "--no-start", "x"]),
            args(&["--uninstall", "now"]),
            args(&["--repair"]),
        ] {
            assert!(parse_command(&bad).is_err(), "{bad:?} 应被拒绝");
        }
    }

    /// 按组件断言：`PathBuf` 的分隔符跟平台走，拼出来的完整字符串只在 Windows 上一致。
    #[test]
    fn paths_are_fixed_under_program_files_and_program_data() {
        let files = Path::new(r"C:\Program Files");
        let data = Path::new(r"C:\ProgramData");

        fn file_name(path: &Path) -> Option<&str> {
            path.file_name().and_then(|name| name.to_str())
        }

        let target = install_target(files);
        assert_eq!(file_name(&target), Some("veyl-service.exe"));
        let install = target.parent().expect("目标必须有父目录");
        assert_eq!(file_name(install), Some("Veyl"));
        assert_eq!(install.parent(), Some(files));

        let install = install_dir(files);
        assert_eq!(file_name(&install), Some("Veyl"));
        assert_eq!(install.parent(), Some(files));

        let data_dir = data_dir(data);
        assert_eq!(file_name(&data_dir), Some("Veyl"));
        assert_eq!(data_dir.parent(), Some(data));
        // 根目录下只多一层 Veyl：传进来的必须是 ProgramData 根，不能是 Veyl 目录本身。
        let veyl_components = data_dir
            .components()
            .filter(|part| part.as_os_str() == "Veyl")
            .count();
        assert_eq!(veyl_components, 1, "{}", data_dir.display());
    }

    /// 客户端哈希钉住值放在数据目录的 `state` 下；客户端镜像与 sidecar 同目录。
    #[test]
    fn client_pin_and_client_exe_live_where_the_installer_expects() {
        let data = Path::new("C:").join("ProgramData").join("Veyl");
        let pin = client_pin_path(&data);
        assert_eq!(pin, data.join("state").join("client.sha256"));
        assert_eq!(pin.parent(), Some(data.join("state").as_path()));

        let app = Path::new("C:").join("Users").join("Some User").join("Veyl");
        let sidecar = app.join("veyl-service.exe");
        assert_eq!(client_exe_beside(&sidecar), app.join("veyl.exe"));
    }

    /// 格式契约：`v1 <64 位小写 hex>` + 换行；大小写输入都归一为小写。
    #[test]
    fn client_pin_format_round_trips_and_normalizes_case() {
        let hash = "ab".repeat(32);
        let text = format_client_pin(&hash).expect("合法哈希");
        assert_eq!(text, format!("v1 {hash}\n"));
        assert_eq!(parse_client_pin(&text).as_deref(), Some(hash.as_str()));

        let upper = hash.to_uppercase();
        assert_eq!(format_client_pin(&upper).unwrap(), format!("v1 {hash}\n"));
        assert_eq!(
            parse_client_pin(&format!("v1 {upper}\n")).as_deref(),
            Some(hash.as_str())
        );
        // 没有结尾换行也接受（writer 总会写，读取端不必卡死）。
        assert_eq!(
            parse_client_pin(&format!("v1 {hash}")).as_deref(),
            Some(hash.as_str())
        );
    }

    /// 非法哈希不能生成钉住内容；严格解析拒绝所有偏离格式的文本。
    #[test]
    fn malformed_client_pins_are_refused() {
        let hash = "ab".repeat(32);
        for bad in [
            String::new(),
            "ab".repeat(31),
            "ab".repeat(33),
            "zz".repeat(32),
            format!("{hash}\n"),
        ] {
            assert_eq!(format_client_pin(&bad), None, "{bad:?} 必须被拒绝");
        }
        for bad in [
            String::new(),
            hash.clone(),
            format!("v2 {hash}\n"),
            format!("v1{}\n", hash),
            format!("v1  {hash}\n"),
            format!("v1 {}\n", "ab".repeat(31)),
            format!("v1 {}\n", "ab".repeat(33)),
            format!("v1 {}\n", "zz".repeat(32)),
            format!("v1 {hash}\nv1 {hash}\n"),
            format!("v1 {hash}\r\n"),
            format!("v1 {hash} \n"),
            format!(" v1 {hash}\n"),
        ] {
            assert_eq!(parse_client_pin(&bad), None, "{bad:?} 必须被拒绝");
        }
    }

    /// 运行时目录按 sidecar 位置推导；用多组件路径构造，任何平台语义一致。
    #[test]
    fn runtime_dirs_are_derived_from_the_sidecar_location() {
        // 安装目录带空格（Program Files 的真实形态）。
        let install = Path::new("C:").join("Program Files").join("Veyl");
        let sidecar = install.join("veyl-service.exe");
        assert_eq!(
            runtime_source_dir(&sidecar),
            install.join("resources").join("runtime")
        );
        assert_eq!(runtime_target_dir(&sidecar), install.join("runtime"));

        // 应用目录同样按 sidecar 位置推导，与应用装在哪个盘/目录无关。
        let app = Path::new("C:")
            .join("Users")
            .join("Some User")
            .join("AppData")
            .join("Local")
            .join("Veyl");
        let sidecar = app.join("veyl-service.exe");
        assert_eq!(
            runtime_source_dir(&sidecar),
            app.join("resources").join("runtime")
        );
        assert_eq!(runtime_target_dir(&sidecar), app.join("runtime"));

        // 开发安装：sidecar 在 target/debug 下；来源目录不存在时由 install.rs
        // 处理（debug 构建跳过，release 按安装失败回滚）。
        let dev = Path::new("target").join("debug").join("veyl-service.exe");
        assert_eq!(
            runtime_source_dir(&dev),
            Path::new("target")
                .join("debug")
                .join("resources")
                .join("runtime")
        );
        assert_eq!(
            runtime_target_dir(&dev),
            Path::new("target").join("debug").join("runtime")
        );
    }

    #[cfg(windows)]
    #[test]
    fn runtime_file_list_covers_what_the_service_expects() {
        use veyl_tun::windows::runtime::{SING_BOX, WINTUN};

        assert_eq!(RUNTIME_FILES, [SING_BOX, WINTUN]);
    }

    /// `C:\` 这类没有父目录的输入退化为相对名；调用方只拿它做存在性判断。
    #[cfg(windows)]
    #[test]
    fn runtime_dirs_fall_back_to_relative_names_without_a_parent() {
        let root = Path::new("C:\\");
        assert_eq!(root.parent(), None);
        assert_eq!(
            runtime_source_dir(root),
            Path::new("resources").join("runtime")
        );
        assert_eq!(runtime_target_dir(root), Path::new("runtime"));
    }

    /// 规则归档按 sidecar 位置推导；多版本时取文件名最新的一份。
    #[test]
    fn bundled_rules_archive_prefers_the_newest_file() {
        let root =
            std::env::temp_dir().join(format!("veyl-rules-plan-{:016x}", rand::random::<u64>()));
        let sidecar = root.join("veyl-service.exe");
        let rules = rules_source_dir(&sidecar);
        std::fs::create_dir_all(&rules).unwrap();
        assert_eq!(bundled_rules_archive(&sidecar), None, "无归档必须返回 None");

        for name in [
            "veyl-rules-2026-01-01.1.tar.zst",
            "veyl-rules-2026-11-20.1.tar.zst",
            "veyl-rules-2026-02-01.1.tar.zst",
            "SOURCE.txt",
            "veyl-rules-2026-12-01.1.tar.gz",
        ] {
            std::fs::write(rules.join(name), b"x").unwrap();
        }
        assert_eq!(
            bundled_rules_archive(&sidecar),
            Some(rules.join("veyl-rules-2026-11-20.1.tar.zst"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rules_paths_are_derived_from_the_sidecar_and_data_root() {
        let install = Path::new("C:").join("Program Files").join("Veyl");
        let sidecar = install.join("veyl-service.exe");
        assert_eq!(
            rules_source_dir(&sidecar),
            install.join("resources").join("rules")
        );

        let data = Path::new("C:").join("ProgramData").join("Veyl");
        assert_eq!(rules_target_dir(&data), data.join("rules"));
        for pid in [0u32, 4242] {
            let staging = rules_staging_dir(&data, pid);
            assert_eq!(staging, data.join(format!("rules.staging-{pid}")));
            assert_eq!(
                staging.parent(),
                Some(data.as_path()),
                "staging 必须位于数据目录内"
            );
        }
    }

    #[test]
    fn rule_ids_map_to_flat_srs_file_names() {
        assert_eq!(
            rule_file_name("geosite-cn"),
            Some("geosite-cn.srs".to_string())
        );
        assert_eq!(
            rule_file_name("geoip_cn.2"),
            Some("geoip_cn.2.srs".to_string())
        );
        for bad in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "/etc/passwd",
            "C:",
            "C:\\x",
            "a:b",
            // 尾点/尾空格会被 Win32 静默去掉，可能与别的 id 撞名。
            "cn.",
            "cn ",
            // 保留设备名（大小写不敏感，带扩展名也算）。
            "con",
            "CON",
            "Prn",
            "aux",
            "nul",
            "com1",
            "COM9",
            "lpt1",
            "LPT9",
            "con.txt",
        ] {
            assert_eq!(rule_file_name(bad), None, "{bad:?} 必须被拒绝");
        }
        // 只是以保留前缀开头的普通名字仍然合法。
        for good in ["console", "com0", "com10", "lpt0", "geosite-cn"] {
            assert!(
                rule_file_name(good).is_some(),
                "{good:?} 不应被当成保留设备名"
            );
        }
    }

    #[test]
    fn archive_version_comes_from_the_file_name() {
        let archive = Path::new("rules").join("veyl-rules-2026-11-20.1.tar.zst");
        assert_eq!(
            rules_archive_version(&archive).as_deref(),
            Some("2026-11-20.1")
        );
        assert_eq!(
            rules_archive_version(Path::new("veyl-rules-.tar.zst")),
            None
        );
        assert_eq!(rules_archive_version(Path::new("rules.tar.zst")), None);
    }

    #[test]
    fn install_is_idempotent_when_the_service_exists() {
        assert_eq!(
            plan_install(ServiceState {
                installed: false,
                running: false
            }),
            InstallPlan::Create
        );
        assert_eq!(
            plan_install(ServiceState {
                installed: true,
                running: true
            }),
            InstallPlan::Replace
        );
        assert_eq!(
            plan_install(ServiceState {
                installed: true,
                running: false
            }),
            InstallPlan::Replace
        );
    }

    #[test]
    fn install_starts_even_when_the_service_was_stopped() {
        let stopped = ServiceState {
            installed: true,
            running: false,
        };
        assert!(starts_after_install(true, stopped), "原本停着也要启动");
        assert!(starts_after_install(
            true,
            ServiceState {
                installed: false,
                running: false
            }
        ));
        assert!(
            !starts_after_install(
                false,
                ServiceState {
                    installed: true,
                    running: true
                }
            ),
            "--no-start 不启动"
        );
    }

    #[test]
    fn rollback_only_removes_what_this_run_created() {
        let fresh = rollback(false, true);
        assert!(fresh.remove_binary && fresh.delete_service);

        let upgrade = rollback(true, false);
        assert!(!upgrade.remove_binary && !upgrade.delete_service);

        let fresh_without_service = rollback(false, false);
        assert!(fresh_without_service.remove_binary);
        assert!(!fresh_without_service.delete_service);

        let existing_service_kept = rollback(true, true);
        assert!(!existing_service_kept.remove_binary);
        assert!(existing_service_kept.delete_service);
    }

    #[test]
    fn replace_retries_only_access_denied_and_sharing_violation() {
        for code in [5u32, 32] {
            assert!(replace_retryable(code), "Win32 {code} 应可重试");
        }
        for code in [0u32, 2, 3, 6, 87, 123] {
            assert!(!replace_retryable(code), "Win32 {code} 不应重试");
        }
    }

    #[test]
    fn exit_codes_are_distinct() {
        let codes = [
            EXIT_OK,
            EXIT_NOT_ELEVATED,
            EXIT_USAGE,
            EXIT_FAILED,
            EXIT_DATA_FAILED,
            EXIT_BUSY,
        ];
        for (index, code) in codes.iter().enumerate() {
            assert!(!codes[..index].contains(code), "退出码重复：{code}");
        }
    }
}
