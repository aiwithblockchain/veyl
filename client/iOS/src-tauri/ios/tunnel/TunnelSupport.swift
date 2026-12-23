import Foundation
import os

enum TunnelStorage {
    // 真机必须拿到 App Group；模拟器 ad-hoc 签名可能拿不到，退回扩展自己的缓存目录仅用于调试。
    static var containerURL: URL? {
        if let url = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: SharedConstants.appGroupIdentifier
        ) {
            return url
        }
        #if targetEnvironment(simulator)
        let fallback = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("veyl-dev", isDirectory: true)
        try? FileManager.default.createDirectory(at: fallback, withIntermediateDirectories: true)
        return fallback
        #else
        return nil
        #endif
    }

    static func url(forRelativePath path: String) -> URL? {
        containerURL?.appendingPathComponent(path)
    }

    /// 信封的唯一入口。新路径没有文件、旧路径有时，把旧信封搬到新路径，
    /// 保证 1.0.4 升级上来的机器仍能恢复连接。
    static func configFileURL() -> URL? {
        guard let current = url(forRelativePath: SharedConstants.configRelativePath) else {
            return nil
        }
        let fileManager = FileManager.default
        if fileManager.fileExists(atPath: current.path) {
            return current
        }
        guard
            let legacy = url(forRelativePath: SharedConstants.legacyConfigRelativePath),
            fileManager.fileExists(atPath: legacy.path)
        else {
            return current
        }
        do {
            try fileManager.createDirectory(
                at: current.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            // 同卷 rename 是原子的：中途被杀不会留半份文件，保护级别随 inode 保留。
            try fileManager.moveItem(at: legacy, to: current)
            ExtensionLogger.shared.log("config migrated to Library")
        } catch {
            // 并发下 App 可能刚把旧文件搬走，这时旧路径已不存在，改看新路径。
            return fileManager.fileExists(atPath: current.path) ? current : legacy
        }
        return current
    }

    static func protectFile(at url: URL) {
        try? FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: url.path
        )
    }
}

struct TunnelConfigEnvelope {
    let schemaVersion: Int
    let profileID: String
    let configContent: String
    /// 未打码的当前节点 tag，仅用于扩展内测速/内部逻辑，不写状态文件。
    let nodeTag: String?
    let nodeName: String?
    /// 当前选择器里的全部节点 tag（自动测速用），保持配置顺序。
    let nodeTags: [String]

    static func load(expectedProfileID: String) throws -> TunnelConfigEnvelope {
        guard let url = TunnelStorage.configFileURL() else {
            throw TunnelFailure(.configMissing, message: "App Group container unavailable")
        }
        guard let data = try? Data(contentsOf: url) else {
            throw TunnelFailure(.configMissing, message: "config.json not found")
        }
        guard
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let schemaVersion = root["schemaVersion"] as? Int,
            schemaVersion == SharedConstants.schemaVersion,
            let profileID = root["profileId"] as? String,
            let config = root["config"] as? [String: Any]
        else {
            throw TunnelFailure(.configInvalid, message: "config.json schema invalid")
        }
        guard expectedProfileID == profileID else {
            throw TunnelFailure(.profileMismatch, message: "config profileId does not match tunnel")
        }
        guard
            let configData = try? JSONSerialization.data(withJSONObject: config),
            let configContent = String(data: configData, encoding: .utf8)
        else {
            throw TunnelFailure(.configInvalid, message: "config object not serializable")
        }
        let nodeTag = selectedNodeTag(in: config)
        return TunnelConfigEnvelope(
            schemaVersion: schemaVersion,
            profileID: profileID,
            configContent: configContent,
            nodeTag: nodeTag,
            nodeName: maskNodeName(nodeTag),
            nodeTags: nodeTags(in: config)
        )
    }

    private static let nonNodeTypes: Set<String> = ["direct", "block", "dns", "selector", "urltest"]

    // 自动测速范围：主 selector 的 outbounds（过滤 direct/block 等），没有 selector 时退回所有代理 outbound。
    static func nodeTags(in config: [String: Any]) -> [String] {
        guard let outbounds = config["outbounds"] as? [[String: Any]] else {
            return []
        }
        var types: [String: String] = [:]
        for outbound in outbounds {
            if let tag = outbound["tag"] as? String, let type = outbound["type"] as? String {
                types[tag] = type
            }
        }
        func isNode(_ tag: String) -> Bool {
            guard let type = types[tag] else { return false }
            return !nonNodeTypes.contains(type)
        }
        for outbound in outbounds where outbound["type"] as? String == "selector" {
            if let tags = outbound["outbounds"] as? [String] {
                let nodes = tags.filter(isNode)
                if !nodes.isEmpty {
                    return nodes
                }
            }
        }
        return outbounds.compactMap { $0["tag"] as? String }.filter(isNode)
    }

    // 从 selector 的 default 取当前节点；没有就退回第一个非 direct/block 的 outbound。
    static func selectedNodeTag(in config: [String: Any]) -> String? {
        guard let outbounds = config["outbounds"] as? [[String: Any]] else {
            return nil
        }
        for outbound in outbounds where outbound["type"] as? String == "selector" {
            if let name = outbound["default"] as? String {
                return name
            }
            if let tags = outbound["outbounds"] as? [String], let first = tags.first {
                return first
            }
        }
        for outbound in outbounds {
            let type = outbound["type"] as? String ?? ""
            if type == "direct" || type == "block" {
                continue
            }
            if let tag = outbound["tag"] as? String {
                return tag
            }
        }
        return nil
    }
}

func maskNodeName(_ name: String?) -> String? {
    guard let name, !name.isEmpty else {
        return nil
    }
    if name.contains(".") || name.contains(":") {
        return "***"
    }
    return name
}

// libbox 原文可能带节点地址：只保留有限长度并遮掉 IPv4/IPv6/URL 片段。
func sanitizeText(_ text: String, limit: Int = 200) -> String {
    var value = String(text.prefix(limit))
    value = value.replacingOccurrences(
        of: #"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?\b"#,
        with: "***",
        options: .regularExpression
    )
    value = value.replacingOccurrences(
        of: #"\b[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){2,}(?::\d{1,5})?\b"#,
        with: "***",
        options: .regularExpression
    )
    value = value.replacingOccurrences(
        of: #"https?://\S+"#,
        with: "***",
        options: .regularExpression
    )
    return value
}

struct TunnelFailure: Error {
    let code: TunnelErrorCode
    let message: String

    init(_ code: TunnelErrorCode, message: String) {
        self.code = code
        self.message = message
    }

    var nsError: NSError {
        NSError(
            domain: SharedConstants.errorDomain,
            code: code.rawValue,
            userInfo: [NSLocalizedDescriptionKey: message]
        )
    }

    static func fromLibbox(_ code: TunnelErrorCode, message: String) -> TunnelFailure {
        let lowered = message.lowercased()
        if lowered.contains("rule-set") || lowered.contains("rule_set") || lowered.contains("ruleset") {
            return TunnelFailure(.ruleSetDownloadFailed, message: "rule set download failed")
        }
        return TunnelFailure(code, message: message)
    }
}

final class TunnelStatusWriter {
    enum Phase: String {
        case starting
        case ready
        case idle
        case failed
    }

    private let queue = DispatchQueue(label: "org.dessage.veyl.ios.tunnel.status")
    private let url: URL?
    private var phase: Phase
    private var profileID: String
    private var node: String?
    private let since: String
    private var error: [String: Any]?
    private let formatter = ISO8601DateFormatter()

    init(profileID: String, node: String?) {
        url = TunnelStorage.url(forRelativePath: SharedConstants.statusRelativePath)
        phase = .starting
        self.profileID = profileID
        self.node = node
        since = formatter.string(from: Date())
        if let url, let dir = Optional(url.deletingLastPathComponent()) {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
    }

    func setStarting() {
        write(phase: .starting, error: nil)
    }

    func setReady(node: String?) {
        queue.sync {
            self.node = node
        }
        write(phase: .ready, error: nil)
    }

    /// 热切换节点后更新状态文件里的 node，并刷新 updated_at（隧道未重连）。
    func setNode(_ node: String?) {
        queue.sync {
            self.node = node
            writeLocked(phase: phase, error: error)
        }
    }

    func setIdle() {
        write(phase: .idle, error: nil)
    }

    func setFailed(_ failure: TunnelFailure) {
        write(
            phase: .failed,
            error: [
                "code": failure.code.stringValue,
                "message": sanitizeText(failure.message),
            ]
        )
    }

    func setProfileID(_ profileID: String) {
        queue.sync {
            self.profileID = profileID
        }
    }

    func touch() {
        queue.sync {
            writeLocked(phase: phase, error: error)
        }
    }

    private func write(phase: Phase, error: [String: Any]?) {
        queue.sync {
            writeLocked(phase: phase, error: error)
        }
    }

    private func writeLocked(phase: Phase, error: [String: Any]?) {
        self.phase = phase
        self.error = error
        guard let url else {
            return
        }
        let payload: [String: Any] = [
            "phase": phase.rawValue,
            "profileId": profileID,
            "node": node ?? NSNull(),
            "since": since,
            "updated_at": formatter.string(from: Date()),
            "error": error ?? NSNull(),
        ]
        guard
            let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
        else {
            return
        }
        try? FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try? data.write(to: url, options: .atomic)
        TunnelStorage.protectFile(at: url)
    }
}

final class ExtensionLogger {
    static let shared = ExtensionLogger()

    private let queue = DispatchQueue(label: "org.dessage.veyl.ios.tunnel.log")
    private let directory: URL?
    private let fileURL: URL?
    private let rotatedURL: URL?
    private var prepared = false

    private init() {
        directory = TunnelStorage.url(forRelativePath: SharedConstants.logsRelativePath)
        fileURL = directory?.appendingPathComponent("extension.log")
        rotatedURL = directory?.appendingPathComponent("extension.log.1")
    }

    private let osLogger = Logger(subsystem: "org.dessage.veyl.ios", category: "tunnel")

    func log(_ message: String) {
        let masked = sanitizeText(message, limit: 512)
        osLogger.info("\(masked, privacy: .public)")
        NSLog("[veyl] %@", masked)
        queue.async {
            self.prepareIfNeeded()
            guard let fileURL = self.fileURL, let rotatedURL = self.rotatedURL else {
                return
            }
            let line = "[\(Self.timestamp())] \(masked)\n"
            guard let data = line.data(using: .utf8) else {
                return
            }
            if let attributes = try? FileManager.default.attributesOfItem(atPath: fileURL.path),
               let size = attributes[.size] as? Int,
               size + data.count > SharedConstants.logRotationBytes
            {
                try? FileManager.default.removeItem(at: rotatedURL)
                try? FileManager.default.moveItem(at: fileURL, to: rotatedURL)
            }
            if let handle = try? FileHandle(forWritingTo: fileURL) {
                defer { try? handle.close() }
                _ = try? handle.seekToEnd()
                try? handle.write(contentsOf: data)
            } else {
                try? data.write(to: fileURL, options: .atomic)
            }
            TunnelStorage.protectFile(at: fileURL)
        }
    }

    private func prepareIfNeeded() {
        guard !prepared else {
            return
        }
        prepared = true
        guard let directory else {
            return
        }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        pruneOldLogs()
    }

    private func pruneOldLogs() {
        guard let directory else {
            return
        }
        let cutoff = Date().addingTimeInterval(-Double(SharedConstants.logRetentionDays) * 86400)
        guard let files = try? FileManager.default.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.contentModificationDateKey]
        ) else {
            return
        }
        for file in files {
            guard
                let date = try? file.resourceValues(forKeys: [.contentModificationDateKey])
                    .contentModificationDate,
                date < cutoff
            else {
                continue
            }
            try? FileManager.default.removeItem(at: file)
        }
    }

    private static func timestamp() -> String {
        let formatter = ISO8601DateFormatter()
        return formatter.string(from: Date())
    }
}
