//! veyl-cli 自己的平台常量。
//!
//! 两个 APP 可能同时接管网络，地址段不能与主客户端相同（技术设计 §2.3）：
//! 主客户端 macOS 用 `172.19.0.1/30`、Windows 用 `198.18.0.1/15`；
//! 这里错开到 `172.20.0.1/30` 与 `198.20.0.1/16`（不要用 `198.19.x`， // secret-scan:allow 测试夹具
//! 它落在主客户端 /15 的范围内）。

/// macOS 的 TUN 网段。
pub const TUN_ADDRESS_MACOS: &str = "172.20.0.1/30";

/// Windows 的 fakeip 段。
pub const TUN_ADDRESS_WINDOWS: &str = "198.20.0.1/16"; // secret-scan:allow 测试夹具

/// Windows TUN 的 IPv6 地址（ULA）。
///
/// 只用于避免 sing-tun 在「TUN 没有 IPv6 地址」时给整机 WFP 加 IPv6 block
/// （`ALE_AUTH_CONNECT_V6`）——那会连 `::1` 回环一起封，绑定 localhost 的
/// 本地工具直接 WSAEACCES。IPv6 目的地由路由规则一律拒绝，不接管、不走节点。
/// 与主客户端的 ULA（`fdfe:7665:796c::1/64`）错开，两套 APP 同时接管不冲突。
#[cfg(target_os = "windows")]
pub const TUN_ADDRESS_WINDOWS6: &str = "fdfe:7663:6c69::1/64";

/// TUN 入站的协议栈：全程用户态，不依赖内核 NAT（macOS 上 mixed 会握手不完成）。
pub const TUN_STACK: &str = "gvisor";

/// TUN 设备 MTU。
pub const TUN_MTU: u32 = 9000;

/// Clash API 只监听回环。
pub const CLASH_LISTEN: &str = "127.0.0.1";

/// TUN 入站宣告给系统的 DNS 地址。**必须落在本平台网段内**：服务端模板里的
/// `dns_address` 属于它自己的网段，照抄会指向一个不在隧道里的地址，表现是
/// 「连上了但域名解析不了」。
pub fn dns_address() -> &'static str {
    if cfg!(windows) {
        "198.20.0.2" // secret-scan:allow 测试夹具
    } else {
        "172.20.0.2"
    }
}

/// 本平台使用的 TUN 网段。
pub fn tun_address() -> &'static str {
    if cfg!(windows) {
        TUN_ADDRESS_WINDOWS
    } else {
        TUN_ADDRESS_MACOS
    }
}

/// 随包内核的文件名。Windows 上必须带 `.exe`，否则找不到。
pub const RUNTIME_BINARY_NAME: &str = if cfg!(windows) {
    "sing-box.exe"
} else {
    "sing-box"
};

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个 APP 同时接管时地址不能撞（技术设计 §2.3）。
    #[test]
    fn ranges_do_not_overlap_the_main_client() {
        assert_ne!(TUN_ADDRESS_MACOS, "172.19.0.1/30");
        assert_ne!(TUN_ADDRESS_WINDOWS, "198.18.0.1/15");
        // 198.19.x 落在主客户端 /15 里。
        assert!(!TUN_ADDRESS_WINDOWS.starts_with("198.19."));
    }

    /// 宣告的 DNS 地址必须落在自己的网段里，否则域名解析会指向隧道外。
    #[test]
    fn the_announced_dns_address_lives_inside_our_range() {
        let (network, prefix) = tun_address().split_once('/').unwrap();
        let octets: Vec<u32> = network.split('.').map(|part| part.parse().unwrap()).collect();
        let dns: Vec<u32> = dns_address().split('.').map(|part| part.parse().unwrap()).collect();
        assert_eq!(&octets[..3], &dns[..3]);
        assert_eq!(prefix, if cfg!(windows) { "16" } else { "30" });
        // /30 只有 .0–.3；Windows 的 /16 更宽，.2 同样在范围内。
        assert!(dns[3] <= 3, "DNS 地址落在网段的主机位范围之外");
    }

    /// Windows TUN 的 IPv6 ULA 只用于避开 sing-tun 的全机 v6 封禁（连 `::1`
    /// 一起封）。它必须与主客户端的 ULA 不同，且落在固定排除表放行的
    /// `fc00::/7` 里——否则自己的地址会被当成「隧道外」或与主客户端冲突。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_ipv6_address_is_a_distinct_ula() {
        assert_ne!(TUN_ADDRESS_WINDOWS6, "fdfe:7665:796c::1/64");
        let (address, prefix) = TUN_ADDRESS_WINDOWS6.split_once('/').unwrap();
        assert_eq!(prefix, "64");
        let address: std::net::Ipv6Addr = address.parse().expect("ULA 必须是合法 IPv6 地址");
        assert_eq!(address.segments()[0] & 0xfe00, 0xfc00, "必须落在 fc00::/7");
    }
}
