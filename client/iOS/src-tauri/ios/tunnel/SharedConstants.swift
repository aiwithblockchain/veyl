import Foundation

// 与 Rust 侧镜像的共享常量。改动时两边同步，不要各写一份字符串。
enum SharedConstants {
    static let appBundleIdentifier = "org.dessage.veyl.ios"
    static let tunnelBundleIdentifier = "org.dessage.veyl.ios.tunnel"
    static let appGroupIdentifier = "group.org.dessage.veyl.ios"

    static let errorDomain = "org.dessage.veyl.ios.tunnel"

    // 信封放在 Library 下：App Group 根目录不在 devicectl 的容器访问白名单里，
    // 放根目录没法做验收核对。status/speeds/logs 仍留在根目录。
    static let configRelativePath = "Library/veyl/config.json"
    /// 1.0.4 及更早的信封位置；读取时迁移到 configRelativePath，迁移后删除旧文件。
    static let legacyConfigRelativePath = "veyl/config.json"
    static let statusRelativePath = "veyl/tunnel-status.json"
    static let speedsRelativePath = "veyl/speeds.json"
    static let logsRelativePath = "veyl/logs"

    static let schemaVersion = 1
    // starting 状态刷新间隔；ready 后心跳间隔。
    static let startingRefreshInterval: TimeInterval = 2
    static let heartbeatInterval: TimeInterval = 30

    static let logRotationBytes = 2 * 1024 * 1024
    static let logRetentionDays = 7
}

// 状态文件里的字符串错误码，主 App 按它做文案映射。
enum TunnelErrorCode: Int {
    case configMissing = 2
    case configInvalid = 3
    case profileMismatch = 4
    case setupFailed = 5
    case serviceStartFailed = 6
    case missingTunFileDescriptor = 7
    case providerFailed = 8
    case vpnRevoked = 9
    case disconnected = 10
    case ruleSetDownloadFailed = 11

    var stringValue: String {
        switch self {
        case .configMissing: return "CONFIG_MISSING"
        case .configInvalid: return "CONFIG_INVALID"
        case .profileMismatch: return "PROFILE_MISMATCH"
        case .setupFailed: return "TUNNEL_SETUP_FAILED"
        case .serviceStartFailed: return "TUNNEL_START_FAILED"
        case .missingTunFileDescriptor: return "TUNNEL_START_FAILED"
        case .providerFailed: return "PROVIDER_FAILED"
        case .vpnRevoked: return "VPN_REVOKED"
        case .disconnected: return "DISCONNECTED"
        case .ruleSetDownloadFailed: return "RULE_SET_DOWNLOAD_FAILED"
        }
    }
}
