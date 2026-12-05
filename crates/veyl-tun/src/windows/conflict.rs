//! 同机两个产品的 TUN 冲突裁决（Windows）。
//!
//! 背景（2026-12 真机）：veyl 与 veyl-cli 的 TUN 同时承载默认路由时，两个内核
//! 本身都健康，但系统整体断网——双黑洞。产品决议：**任何时刻最多一条隧道生效，
//! 后连者胜**。先启动者的服务会在下一次 `status` / 停止路径中看到自己的
//! sing-box 已被外部终止（既有的子进程退出检查负责清状态），客户端表现为
//! 隧道断开。
//!
//! 判定是纯函数（[`decide`]），操作系统的查询与终止在 `server` 里做。
//!
//! **为什么这里的名字是跨产品硬编码**：本 crate 的 Identity 只描述「自己」，
//! 拿不到对方产品的身份（两个 APP 各自注入、互不读取）。对方产品的适配器名与
//! 服务镜像名是两个产品固定的发布契约，改动必须同时改这里与两个 APP 的身份
//! （有单测钉住）。不要把它改成从 Identity 推导：那会在对方改名时失去冲突
//! 检测，重新变成双隧道。

/// veyl-cli 的 Wintun 连接名（`client/pc/src-tauri/src/tun_identity.rs`）。
pub const CLI_ADAPTER_NAME: &str = "veyl-cli-tun";
/// veyl（主应用）的 Wintun 连接名（`src-tauri/src/tun_identity.rs`）。
pub const APP_ADAPTER_NAME: &str = "veyl-tun";
/// veyl-cli 的服务镜像名（SCM 服务的可执行文件）。
pub const CLI_SERVICE_IMAGE: &str = "veyl-cli-service.exe";
/// veyl（主应用）的服务镜像名。
pub const APP_SERVICE_IMAGE: &str = "veyl-service.exe";
/// 两个产品共同的 sing-box 子进程镜像名。
pub const KERNEL_IMAGE: &str = "sing-box.exe";

/// TUN 产品。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Veyl,
    VeylCli,
}

impl Product {
    /// 从本产品自己的适配器名（Identity 注入）识别产品；不认识返回 None。
    pub fn from_adapter_name(name: &str) -> Option<Self> {
        match name {
            APP_ADAPTER_NAME => Some(Product::Veyl),
            CLI_ADAPTER_NAME => Some(Product::VeylCli),
            _ => None,
        }
    }

    pub fn adapter_name(self) -> &'static str {
        match self {
            Product::Veyl => APP_ADAPTER_NAME,
            Product::VeylCli => CLI_ADAPTER_NAME,
        }
    }

    pub fn service_image(self) -> &'static str {
        match self {
            Product::Veyl => APP_SERVICE_IMAGE,
            Product::VeylCli => CLI_SERVICE_IMAGE,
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

/// 冲突裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// 没有冲突（对方隧道不在，或自己的适配器名不属于任何已知产品）。
    NoConflict,
    /// 对方隧道在跑：后连者生效，接管（停对方内核 + 删对方适配器）。
    TakeOver(Product),
}

/// 纯判定：`own_adapter_name` 是本产品 Identity 里的适配器名，
/// `present` 用于在**对方**适配器名上查询隧道是否在跑（真实实现是
/// `wintun::adapter_present`，测试传闭包）。
///
/// 自己的名字不属于任何已知产品（测试身份、或被改坏的身份）时不参与裁决：
/// 认不出对方的名字就无从检测冲突，保持现有流程，不做猜测。
pub fn decide(own_adapter_name: &str, present: impl FnOnce(&str) -> bool) -> Decision {
    let Some(own) = Product::from_adapter_name(own_adapter_name) else {
        return Decision::NoConflict;
    };
    let other = own.counterpart();
    if present(other.adapter_name()) {
        Decision::TakeOver(other)
    } else {
        Decision::NoConflict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_other_tunnel_is_taken_over_from_both_sides() {
        // 后连者生效，是对称规则：cli 遇到 veyl、veyl 遇到 cli，都接管。
        assert_eq!(
            decide(CLI_ADAPTER_NAME, |name| {
                assert_eq!(name, APP_ADAPTER_NAME, "检测的是对方产品的适配器名");
                true
            }),
            Decision::TakeOver(Product::Veyl)
        );
        assert_eq!(
            decide(APP_ADAPTER_NAME, |name| {
                assert_eq!(name, CLI_ADAPTER_NAME, "检测的是对方产品的适配器名");
                true
            }),
            Decision::TakeOver(Product::VeylCli)
        );
    }

    #[test]
    fn no_conflict_means_the_start_proceeds_unchanged() {
        assert_eq!(decide(CLI_ADAPTER_NAME, |_| false), Decision::NoConflict);
        assert_eq!(decide(APP_ADAPTER_NAME, |_| false), Decision::NoConflict);
    }

    #[test]
    fn an_unknown_identity_never_arbitrates() {
        // 测试身份（`veyl-tun-test`）或将来某次改名的身份：认不出是谁，
        // 不做冲突检测——不能靠猜对方的名字去杀进程。
        assert_eq!(decide("veyl-tun-test", |_| true), Decision::NoConflict);
        assert_eq!(decide("", |_| true), Decision::NoConflict);
    }

    /// 两个产品的适配器名 / 服务镜像名是跨产品硬编码：这里钉死取值，
    /// 任何一侧改名都必须同时改这份模块与 APP 的身份（否则冲突检测失效）。
    #[test]
    fn the_cross_product_names_are_stable_and_distinct() {
        assert_eq!(Product::Veyl.adapter_name(), "veyl-tun");
        assert_eq!(Product::VeylCli.adapter_name(), "veyl-cli-tun");
        assert_eq!(Product::Veyl.service_image(), "veyl-service.exe");
        assert_eq!(Product::VeylCli.service_image(), "veyl-cli-service.exe");
        assert_ne!(
            APP_ADAPTER_NAME, CLI_ADAPTER_NAME,
            "两个产品的适配器名相同就永远检测不到对方"
        );
        assert_ne!(APP_SERVICE_IMAGE, CLI_SERVICE_IMAGE);
    }
}
