//! 控制面环境判定：dev / prod 两个 Worker，解析顺序固定且不依赖网络。
//!
//! 优先级：URL 覆盖 > 环境覆盖 > 编译期默认值（debug 或 `dev-channel`）。
//! **release 构建只认 Prod**：环境变量不能把它骗到测试端点。唯一例外是编译期
//! feature `dev-channel`——它由发布脚本产出（见 `scripts/release/release.sh --env dev`），
//! 只用来在 dev 环境跑完整升级验证，默认就连 dev；否则测试包用 dev 账号登不进生产后端。

pub const DEV_URL: &str = "https://veyl-dev-api.dessage.org";
pub const PROD_URL: &str = "https://veyl-api.dessage.org";
/// 站点地址（下载页等）与 API 主机不同。值抄自
/// `cloudflare/control-plane/wrangler.jsonc` 的 `PUBLIC_SITE_URL`
/// （生产 :45、dev :107），不要手写，也不要从 `base_url` 反推：
/// URL 覆盖只改控制面地址，不改变站点环境。
pub const PROD_SITE_URL: &str = "https://veyl.dessage.org";
pub const DEV_SITE_URL: &str = "https://veyl-dev.dessage.org";
/// 自有域名：控制面与种子源都在它下面。
pub const BASE_DOMAIN: &str = "dessage.org";

pub const ENV_VAR: &str = "VEYL_CONTROL_PLANE_ENV";
pub const URL_VAR: &str = "VEYL_CONTROL_PLANE_URL";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlPlaneEnv {
    Dev,
    Prod,
}

/// 这次解析实际用了哪一层。只用于日志，便于排查「连到了哪个环境」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sources {
    Default,
    EnvOverride,
    UrlOverride,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub env: ControlPlaneEnv,
    pub base_url: String,
    /// 站点地址（不带尾斜杠）。**由 [`Self::env`] 决定**，不随 `base_url`
    /// 的 URL 覆盖变化——覆盖的是 API 地址，不是站点环境。
    pub site_url: String,
    pub source: Sources,
}

/// 站点地址只看环境。URL 覆盖（`VEYL_CONTROL_PLANE_URL`）只改 `base_url`。
///
/// `pub(crate)`：导出路径与测试都要消费同一个纯函数，不能各取一份来源。
pub(crate) fn site_url_for(env: ControlPlaneEnv) -> &'static str {
    match env {
        ControlPlaneEnv::Dev => DEV_SITE_URL,
        ControlPlaneEnv::Prod => PROD_SITE_URL,
    }
}

impl Resolved {
    fn new(env: ControlPlaneEnv, base_url: impl Into<String>, source: Sources) -> Self {
        Self {
            env,
            site_url: site_url_for(env).to_string(),
            base_url: base_url.into(),
            source,
        }
    }
}

fn parse_env(value: &str) -> Option<ControlPlaneEnv> {
    match value.trim().to_ascii_lowercase().as_str() {
        "dev" => Some(ControlPlaneEnv::Dev),
        "production" => Some(ControlPlaneEnv::Prod),
        _ => None,
    }
}

/// 只接受非空的 `https://` URL；空白字符一律拒绝（防止把 `https://a b` 传给 HTTP 层）。
fn valid_https(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let rest = trimmed.strip_prefix("https://")?;
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return None;
    }
    Some(trimmed)
}

/// 纯函数：输入编译期标志与两个覆盖值，返回最终环境。
///
/// - `debug` 或 `dev_channel` 任一为真，默认环境就是 Dev；
/// - `dev_channel` **只改默认值，不放宽覆盖门槛**：`env_override = "dev"` 仍要求
///   `debug`，`url_override` 仍只在 `debug` 生效。非 dev-channel 的 release 构建
///   依旧骗不动；dev-channel 构建本来就默认在 dev，不需要再被覆盖过去；
/// - URL 必须是 `https://` 开头且非空，否则忽略。
pub fn resolve(
    debug: bool,
    dev_channel: bool,
    env_override: Option<&str>,
    url_override: Option<&str>,
) -> Resolved {
    let default_env = if debug || dev_channel {
        ControlPlaneEnv::Dev
    } else {
        ControlPlaneEnv::Prod
    };

    let mut env_source = Sources::Default;
    let mut env = default_env;
    if let Some(parsed) = env_override.and_then(parse_env) {
        // release 不能被环境变量骗到测试端点；production 与默认一致，照常记录来源。
        if debug || parsed != ControlPlaneEnv::Dev {
            env = parsed;
            env_source = Sources::EnvOverride;
        }
    }

    if debug {
        if let Some(url) = url_override.and_then(valid_https) {
            return Resolved::new(env, url, Sources::UrlOverride);
        }
    }

    let base_url = match env {
        ControlPlaneEnv::Dev => DEV_URL,
        ControlPlaneEnv::Prod => PROD_URL,
    };
    Resolved::new(env, base_url, env_source)
}

/// 读编译期标志与 `VEYL_CONTROL_PLANE_ENV` / `VEYL_CONTROL_PLANE_URL`。
pub fn current() -> Resolved {
    let env = std::env::var(ENV_VAR).ok();
    let url = std::env::var(URL_VAR).ok();
    resolve(
        cfg!(debug_assertions),
        cfg!(feature = "dev-channel"),
        env.as_deref(),
        url.as_deref(),
    )
}

/// App 自己的控制通道（控制面 + 种子源）必须直连的域名后缀。
///
/// 隧道由 App 管理，控制通道**不能依赖它**：2026-11-22 真机实测，轮换正在使用的
/// 节点时节点重启，经隧道发出的 `/credentials` 与 `/v1/servers` 连续
/// `tls handshake eof`，本机凭据只能等用户断开后才补上；智能诊断恰恰在最需要
/// 控制面的时候拿不到数据。生成路由时把它放在内网直连之后、所有分流之前。
pub fn control_domain_suffixes() -> Vec<String> {
    control_domain_suffixes_for(&current().base_url)
}

fn control_domain_suffixes_for(base_url: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(host) = url::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
    {
        // `veyl-dev-api.dessage.org` 这类子域由下面那条后缀覆盖。
        let under_base = host == BASE_DOMAIN || host.ends_with(&format!(".{BASE_DOMAIN}"));
        if !under_base {
            out.push(host);
        }
    }
    // 自有域名永远直连：种子源也在它下面，dev 构建同样要能拉种子。
    out.push(BASE_DOMAIN.to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_defaults_to_dev() {
        let resolved = resolve(true, false, None, None);
        assert_eq!(resolved.env, ControlPlaneEnv::Dev);
        assert_eq!(resolved.base_url, DEV_URL);
        assert_eq!(resolved.source, Sources::Default);
    }

    #[test]
    fn release_defaults_to_prod() {
        let resolved = resolve(false, false, None, None);
        assert_eq!(resolved.env, ControlPlaneEnv::Prod);
        assert_eq!(resolved.base_url, PROD_URL);
        assert_eq!(resolved.source, Sources::Default);
    }

    /// dev-channel 包是 release 构建（发布脚本 `--features dev-channel`），
    /// 它必须默认连 dev：否则测试包连生产后端，dev 账号登不进去，看不到连接页。
    #[test]
    fn a_dev_channel_release_build_defaults_to_dev() {
        let resolved = resolve(false, true, None, None);
        assert_eq!(resolved.env, ControlPlaneEnv::Dev);
        assert_eq!(resolved.base_url, DEV_URL);
        assert_eq!(resolved.source, Sources::Default);
    }

    /// dev-channel 只改默认值，不放宽覆盖门槛：URL 覆盖仍只认 debug。
    #[test]
    fn dev_channel_does_not_widen_the_override_gate() {
        let resolved = resolve(
            false,
            true,
            Some("production"),
            Some("https://example.test"),
        );
        assert_eq!(resolved.env, ControlPlaneEnv::Prod);
        assert_eq!(resolved.base_url, PROD_URL, "release 下 env 覆盖照旧生效");
        assert_eq!(resolved.source, Sources::EnvOverride);

        let resolved = resolve(false, true, Some("dev"), Some("https://example.test"));
        assert_eq!(resolved.base_url, DEV_URL, "命中的是默认值，不是覆盖");
        assert_eq!(resolved.source, Sources::Default);
    }

    #[test]
    fn debug_can_switch_to_production() {
        let resolved = resolve(true, false, Some("production"), None);
        assert_eq!(resolved.env, ControlPlaneEnv::Prod);
        assert_eq!(resolved.base_url, PROD_URL);
        assert_eq!(resolved.source, Sources::EnvOverride);
    }

    #[test]
    fn release_ignores_a_dev_override() {
        let resolved = resolve(false, false, Some("dev"), None);
        assert_eq!(resolved.env, ControlPlaneEnv::Prod, "release 不能被骗到测试端点");
        assert_eq!(resolved.base_url, PROD_URL);
        assert_eq!(resolved.source, Sources::Default);
    }

    #[test]
    fn release_accepts_a_redundant_production_override() {
        let resolved = resolve(false, false, Some("PRODUCTION"), None);
        assert_eq!(resolved.env, ControlPlaneEnv::Prod);
        assert_eq!(resolved.source, Sources::EnvOverride);
    }

    #[test]
    fn env_values_are_case_insensitive_and_trimmed() {
        assert_eq!(
            resolve(true, false, Some("  DeV  "), None).env,
            ControlPlaneEnv::Dev
        );
        assert_eq!(
            resolve(true, false, Some("Production\n"), None).env,
            ControlPlaneEnv::Prod
        );
        assert_eq!(
            resolve(true, false, Some("PRODUCTION"), None).env,
            ControlPlaneEnv::Prod
        );
    }

    #[test]
    fn invalid_env_values_are_ignored() {
        for value in ["", "staging", "devops", "1", "prod", "production-ish"] {
            let resolved = resolve(true, false, Some(value), None);
            assert_eq!(resolved.env, ControlPlaneEnv::Dev, "{value:?}");
            assert_eq!(resolved.source, Sources::Default, "{value:?}");
        }
    }

    #[test]
    fn a_debug_url_override_wins_over_everything() {
        let resolved = resolve(
            true,
            false,
            Some("production"),
            Some("https://example.test/api"),
        );
        assert_eq!(resolved.env, ControlPlaneEnv::Prod, "env 覆盖仍然生效");
        assert_eq!(resolved.base_url, "https://example.test/api");
        assert_eq!(resolved.source, Sources::UrlOverride);

        // 没有 env 覆盖时，env 保持 debug 默认的 Dev。
        let resolved = resolve(true, false, None, Some("https://example.test"));
        assert_eq!(resolved.env, ControlPlaneEnv::Dev);
        assert_eq!(resolved.base_url, "https://example.test");
        assert_eq!(resolved.source, Sources::UrlOverride);
    }

    #[test]
    fn a_release_url_override_is_ignored() {
        let resolved = resolve(false, false, None, Some("https://example.test"));
        assert_eq!(resolved.env, ControlPlaneEnv::Prod);
        assert_eq!(resolved.base_url, PROD_URL);
        assert_eq!(resolved.source, Sources::Default);
    }

    #[test]
    fn a_non_https_or_empty_url_is_ignored() {
        for value in [
            "",
            "   ",
            "http://example.test",
            "https://",
            "https://exa mple.test",
            "example.test",
        ] {
            let resolved = resolve(true, false, None, Some(value));
            assert_eq!(resolved.base_url, DEV_URL, "{value:?}");
            assert_eq!(resolved.source, Sources::Default, "{value:?}");
        }
    }

    #[test]
    fn control_domains_cover_prod_dev_and_overrides() {
        assert_eq!(
            control_domain_suffixes_for(PROD_URL),
            vec![BASE_DOMAIN.to_string()]
        );
        // dev 是自有域名的子域，一条后缀足够。
        assert_eq!(
            control_domain_suffixes_for(DEV_URL),
            vec![BASE_DOMAIN.to_string()]
        );
        assert_eq!(
            control_domain_suffixes_for("https://example.test/api"),
            vec!["example.test".to_string(), BASE_DOMAIN.to_string()]
        );
        // 端口不进域名，大小写归一。
        let with_port = control_domain_suffixes_for("https://Example.Test:8443");
        assert_eq!(with_port[0], "example.test");
        // 解析不出来也不能丢自有域名。
        assert_eq!(
            control_domain_suffixes_for("not a url"),
            vec![BASE_DOMAIN.to_string()]
        );
    }

    /// 站点地址由环境决定，不从 `base_url` 反推：URL 覆盖只改 API 地址。
    #[test]
    fn site_url_follows_the_environment_not_the_base_url() {
        let resolved = resolve(
            true,
            false,
            Some("production"),
            Some("https://example.test/api"),
        );
        assert_eq!(resolved.base_url, "https://example.test/api", "base_url 被覆盖");
        assert_eq!(resolved.site_url, PROD_SITE_URL, "站点仍随生产环境");
        assert_ne!(resolved.site_url, PROD_URL, "站点与 API 是不同主机");

        // release 下 URL 覆盖本来就被忽略：两者都留在生产。
        let resolved = resolve(false, false, None, Some("https://example.test"));
        assert_eq!(resolved.base_url, PROD_URL);
        assert_eq!(resolved.site_url, PROD_SITE_URL);
    }

    /// 常量本身写错也要红：字面量逐字抄自 `cloudflare/control-plane/wrangler.jsonc`
    /// 的 `PUBLIC_SITE_URL`（生产 :45、dev :107）。
    #[test]
    fn site_url_constants_match_the_control_plane_config() {
        assert_eq!(PROD_SITE_URL, "https://veyl.dessage.org");
        assert_eq!(DEV_SITE_URL, "https://veyl-dev.dessage.org");
    }

    /// dev-channel 包：站点与 API 都走 dev，且 origin 不带尾斜杠。
    #[test]
    fn dev_channel_uses_the_dev_site_and_api() {
        let resolved = resolve(false, true, None, None);
        assert_eq!(resolved.base_url, DEV_URL);
        assert_eq!(resolved.site_url, DEV_SITE_URL);
        assert!(!resolved.site_url.ends_with('/'));
    }
}
