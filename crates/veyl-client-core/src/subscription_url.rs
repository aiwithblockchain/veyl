//! 订阅链接的解析、归一化与打码。
//!
//! 链接形如 `https://veyl:<token>@<origin>/v1/mobile/profile`。令牌就是凭据，
//! 因此这个类型只以打码形式出现在 `Display` / `Debug` 里；完整链接只能通过
//! [`SubscriptionUrl::expose_secret`] 显式取出，交给密钥存储。
//!
//! 规则见 `docs/design/client-apps/design.md`「订阅拉取」与
//! `docs/design/my-servers/design.md`「移动端导出」。

use std::fmt;

use url::Url;

const PROFILE_PATH: &str = "/v1/mobile/profile";
const TOKEN_PREFIX: &str = "mp_";
/// `mp_` + 32 字节随机数的 base64url = 46 个字符（mobile-export-technical §1.2）。
const TOKEN_LEN: usize = 46;

pub struct SubscriptionUrl {
    url: Url,
    token: String,
}

impl SubscriptionUrl {
    pub fn parse(raw: &str) -> Result<Self, SubscriptionUrlError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SubscriptionUrlError::Empty);
        }

        let mut url = Url::parse(trimmed).map_err(|_| SubscriptionUrlError::Malformed)?;

        match url.scheme() {
            "https" => {}
            // 回环 http 只给本地测试夹具用；发布构建里连回环也要求 https。
            "http" if (cfg!(debug_assertions) || cfg!(test)) && is_loopback(&url) => {}
            "http" => return Err(SubscriptionUrlError::InsecureScheme),
            _ => return Err(SubscriptionUrlError::UnsupportedScheme),
        }

        // 查询串会进访问日志与 Referer，令牌只能放在 userinfo 里。
        if url.query().is_some() || url.fragment().is_some() {
            return Err(SubscriptionUrlError::QueryOrFragment);
        }

        let token = url.password().unwrap_or_default().to_string();
        if token.is_empty() {
            return Err(SubscriptionUrlError::MissingToken);
        }
        if !valid_token(&token) {
            return Err(SubscriptionUrlError::MalformedToken);
        }

        let path = url.path().trim_end_matches('/');
        if path != PROFILE_PATH {
            return Err(SubscriptionUrlError::WrongPath);
        }

        // 服务端只校验密码，用户名归一化即可（mobile-export-technical §1.2）。
        url.set_username("veyl")
            .map_err(|_| SubscriptionUrlError::Malformed)?;

        Ok(Self { url, token })
    }

    /// 完整链接（含令牌）。名字故意醒目：只给密钥存储用，不要写日志、不要进命令返回值。
    pub fn expose_secret(&self) -> &str {
        self.url.as_str()
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// 主机（含非默认端口），用于界面显示来源。
    pub fn host(&self) -> String {
        match self.url.port() {
            Some(port) => format!("{}:{port}", self.url.host_str().unwrap_or("")),
            None => self.url.host_str().unwrap_or("").to_string(),
        }
    }

    /// 纯主机名（不含端口、IPv6 不带方括号）。DoH 解析与固定地址只认主机名。
    pub fn hostname(&self) -> &str {
        let host = self.url.host_str().unwrap_or("");
        // url crate 给 IPv6 字面量带方括号（`[::1]`），传给 DoH 与解析器前要去掉。
        match host.strip_prefix('[') {
            Some(rest) => rest.strip_suffix(']').unwrap_or(host),
            None => host,
        }
    }

    /// 实际连接端口：显式端口，否则按 scheme 取默认值。
    pub fn port_or_known_default(&self) -> Option<u16> {
        self.url.port_or_known_default()
    }

    /// 不含凭据的请求地址。认证走 `Authorization` 头，令牌不进请求行。
    pub fn request_url(&self) -> String {
        format!("{}://{}{}", self.url.scheme(), self.host(), PROFILE_PATH)
    }

    pub fn masked(&self) -> String {
        format!(
            "{}://veyl:***@{}{}",
            self.url.scheme(),
            self.host(),
            PROFILE_PATH
        )
    }
}

impl fmt::Display for SubscriptionUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

impl fmt::Debug for SubscriptionUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

/// 链接不合法的原因。变体不携带输入内容，避免错误对象本身泄漏令牌。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubscriptionUrlError {
    #[error("订阅链接是空的")]
    Empty,
    #[error("这不是一个合法的链接")]
    Malformed,
    #[error("订阅链接必须用 https")]
    InsecureScheme,
    #[error("只支持 https 链接（本地测试除外）")]
    UnsupportedScheme,
    #[error("链接不能带查询参数或锚点")]
    QueryOrFragment,
    #[error("链接里没有令牌")]
    MissingToken,
    #[error("链接里的令牌形态不对")]
    MalformedToken,
    #[error("这不是 Veyl 的订阅链接")]
    WrongPath,
}

impl SubscriptionUrlError {
    /// 静态原因，给事件/错误对象用；命令层接线时不能留空。
    pub fn reason(self) -> &'static str {
        match self {
            Self::Empty => "链接是空的",
            Self::Malformed => "无法按 URL 解析",
            Self::InsecureScheme => "http 会把链接里的令牌明文发到网络上",
            Self::UnsupportedScheme => "只支持 https 链接",
            Self::QueryOrFragment => "令牌只能放在用户名密码段，放进查询串会进访问日志",
            Self::MissingToken => "链接里没有密码段",
            Self::MalformedToken => "令牌应为 mp_ 开头的 46 个字符",
            Self::WrongPath => "路径应当以 /v1/mobile/profile 结尾",
        }
    }

    /// 给界面的下一步提示。
    pub fn hint(self) -> &'static str {
        match self {
            Self::Empty | Self::MissingToken => "回主客户端重新复制一次完整订阅链接。",
            Self::Malformed => "链接应该以 https:// 开头，从主客户端直接复制。",
            Self::InsecureScheme => "把链接开头的 http:// 换成 https:// 再试。",
            Self::UnsupportedScheme => "从主客户端复制以 https:// 开头的订阅链接。",
            Self::QueryOrFragment => "只保留 https://veyl:<令牌>@主机/v1/mobile/profile 这一段。",
            Self::MalformedToken => "回主客户端重新复制一次完整链接，不要手动改动。",
            Self::WrongPath => "从主客户端「在其它设备上使用」里复制完整订阅链接。",
        }
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain("localhost")) => true,
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.starts_with(TOKEN_PREFIX)
        && token[TOKEN_PREFIX.len()..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> String {
        format!("mp_{}", "a".repeat(43))
    }

    fn link(host: &str) -> String {
        format!("https://veyl:{}@{host}/v1/mobile/profile", token())
    }

    #[test]
    fn parses_a_real_shaped_link() {
        let parsed = SubscriptionUrl::parse(&link("vpn.example.com")).unwrap();
        assert_eq!(parsed.token(), token());
        assert_eq!(parsed.host(), "vpn.example.com");
        assert_eq!(
            parsed.request_url(),
            "https://vpn.example.com/v1/mobile/profile"
        );
    }

    /// 服务端只校验密码，非 veyl 用户名要归一化，不能拒绝也不能保留。
    #[test]
    fn normalizes_a_non_veyl_username() {
        let raw = format!(
            "https://someone:{}@vpn.example.com/v1/mobile/profile",
            token()
        );
        let parsed = SubscriptionUrl::parse(&raw).unwrap();
        assert_eq!(
            parsed.expose_secret(),
            format!("https://veyl:{}@vpn.example.com/v1/mobile/profile", token())
        );
    }

    #[test]
    fn accepts_a_trailing_slash() {
        assert!(SubscriptionUrl::parse(&format!("{}/", link("vpn.example.com"))).is_ok());
    }

    #[test]
    fn rejects_empty_input() {
        assert_eq!(
            SubscriptionUrl::parse("   ").unwrap_err(),
            SubscriptionUrlError::Empty
        );
    }

    #[test]
    fn rejects_a_link_without_a_token() {
        let error =
            SubscriptionUrl::parse("https://vpn.example.com/v1/mobile/profile").unwrap_err();
        assert_eq!(error, SubscriptionUrlError::MissingToken);
        assert!(error.to_string().contains("令牌"));
    }

    #[test]
    fn rejects_plain_http_for_remote_hosts() {
        let raw = format!("http://veyl:{}@vpn.example.com/v1/mobile/profile", token());
        assert_eq!(
            SubscriptionUrl::parse(&raw).unwrap_err(),
            SubscriptionUrlError::InsecureScheme
        );
    }

    #[test]
    fn rejects_other_schemes() {
        let raw = format!("ftp://veyl:{}@vpn.example.com/v1/mobile/profile", token());
        assert_eq!(
            SubscriptionUrl::parse(&raw).unwrap_err(),
            SubscriptionUrlError::UnsupportedScheme
        );
    }

    #[test]
    fn allows_http_only_on_loopback() {
        let raw = format!("http://veyl:{}@127.0.0.1:8123/v1/mobile/profile", token());
        let parsed = SubscriptionUrl::parse(&raw).unwrap();
        assert_eq!(parsed.host(), "127.0.0.1:8123");
    }

    /// url crate 给 IPv6 字面量带方括号；`hostname()` 必须去掉，
    /// 否则 DoH 的字面量判断失效，IPv6 订阅链接会白跑一次查询。
    #[test]
    fn strips_ipv6_brackets_from_the_hostname() {
        let raw = format!("https://veyl:{}@[::1]:8443/v1/mobile/profile", token());
        let parsed = SubscriptionUrl::parse(&raw).unwrap();
        assert_eq!(parsed.hostname(), "::1");
        assert_eq!(parsed.host(), "[::1]:8443");
        assert_eq!(parsed.port_or_known_default(), Some(8443));
    }

    #[test]
    fn reports_the_port_actually_connected() {
        let parsed = SubscriptionUrl::parse(&link("vpn.example.com")).unwrap();
        assert_eq!(parsed.hostname(), "vpn.example.com");
        assert_eq!(parsed.port_or_known_default(), Some(443));
    }

    #[test]
    fn rejects_query_or_fragment_tokens() {
        let raw = format!(
            "https://vpn.example.com/v1/mobile/profile?token={}",
            token()
        );
        assert_eq!(
            SubscriptionUrl::parse(&raw).unwrap_err(),
            SubscriptionUrlError::QueryOrFragment
        );

        let raw = format!(
            "https://veyl:{}@vpn.example.com/v1/mobile/profile#Veyl",
            token()
        );
        assert_eq!(
            SubscriptionUrl::parse(&raw).unwrap_err(),
            SubscriptionUrlError::QueryOrFragment
        );
    }

    #[test]
    fn rejects_other_paths() {
        let raw = format!(
            "https://veyl:{}@vpn.example.com/v1/mobile/profile/clash",
            token()
        );
        assert_eq!(
            SubscriptionUrl::parse(&raw).unwrap_err(),
            SubscriptionUrlError::WrongPath
        );
    }

    #[test]
    fn rejects_a_malformed_token() {
        let short = "https://veyl:short@vpn.example.com/v1/mobile/profile";
        assert_eq!(
            SubscriptionUrl::parse(short).unwrap_err(),
            SubscriptionUrlError::MalformedToken
        );

        let wrong_prefix = format!(
            "https://veyl:{}@vpn.example.com/v1/mobile/profile",
            "x".repeat(46)
        );
        assert_eq!(
            SubscriptionUrl::parse(&wrong_prefix).unwrap_err(),
            SubscriptionUrlError::MalformedToken
        );

        let bad_chars = format!(
            "https://veyl:mp_{}@vpn.example.com/v1/mobile/profile",
            "!".repeat(43)
        );
        assert_eq!(
            SubscriptionUrl::parse(&bad_chars).unwrap_err(),
            SubscriptionUrlError::MalformedToken
        );
    }

    #[test]
    fn rejects_unparseable_input() {
        assert_eq!(
            SubscriptionUrl::parse("not a url").unwrap_err(),
            SubscriptionUrlError::Malformed
        );
    }

    #[test]
    fn request_url_has_no_userinfo() {
        let parsed = SubscriptionUrl::parse(&link("vpn.example.com")).unwrap();
        assert!(!parsed.request_url().contains(&token()));
        assert!(!parsed.request_url().contains('@'));
    }

    #[test]
    fn never_prints_the_token() {
        let parsed = SubscriptionUrl::parse(&link("vpn.example.com")).unwrap();
        let shown = format!("{parsed} {parsed:?}");
        assert!(shown.contains("veyl:***@vpn.example.com"));
        assert!(!shown.contains(&token()));
        assert_eq!(
            parsed.masked(),
            "https://veyl:***@vpn.example.com/v1/mobile/profile"
        );
    }

    #[test]
    fn every_error_has_a_reason_and_hint() {
        for error in [
            SubscriptionUrlError::Empty,
            SubscriptionUrlError::Malformed,
            SubscriptionUrlError::InsecureScheme,
            SubscriptionUrlError::UnsupportedScheme,
            SubscriptionUrlError::QueryOrFragment,
            SubscriptionUrlError::MissingToken,
            SubscriptionUrlError::MalformedToken,
            SubscriptionUrlError::WrongPath,
        ] {
            assert!(!error.reason().is_empty(), "{error}");
            assert!(!error.hint().is_empty(), "{error}");
            assert!(!error.to_string().is_empty(), "{error}");
        }
    }
}
