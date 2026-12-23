import Foundation
import Libbox
import NetworkExtension

// 停止原因 → 状态文件错误码（主 App 经 tunnel-status.json 消费）：
//   .userInitiated / .none                 → idle（正常断开）
//   .configurationRemoved                  → failed / VPN_REVOKED
//   .providerFailed                        → failed / PROVIDER_FAILED
//   .noNetworkAvailable / .userSwitch /
//   .idleTimeout / .superseded / .appUpdate /
//   .authenticationCanceled / 其它          → failed / DISCONNECTED
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let stateQueue = DispatchQueue(label: "org.dessage.veyl.ios.tunnel.lifecycle")
    private var statusWriter: TunnelStatusWriter?
    private var heartbeatTimer: DispatchSourceTimer?
    private var platformInterface: ExtensionPlatformInterface?
    private var commandServer: LibboxCommandServer?
    private var speedTester: TunnelSpeedTester?
    private var speedCache: TunnelSpeedCache?
    private var cancelled = false

    // NSError domain/code 映射见 SharedConstants.TunnelErrorCode。
    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else {
                completionHandler(TunnelFailure(.providerFailed, message: "provider released").nsError)
                return
            }
            do {
                try self.startTunnelBlocking()
                completionHandler(nil)
            } catch {
                let failure = (error as? TunnelFailure)
                    ?? TunnelFailure(.providerFailed, message: error.localizedDescription)
                self.fail(failure)
                completionHandler(failure.nsError)
            }
        }
    }

    private func startTunnelBlocking() throws {
        guard TunnelStorage.containerURL != nil else {
            throw TunnelFailure(.configMissing, message: "App Group container unavailable")
        }
        let profileID = (protocolConfiguration as? NETunnelProviderProtocol)?
            .providerConfiguration?["profileId"] as? String
        guard let profileID, !profileID.isEmpty else {
            throw TunnelFailure(.configInvalid, message: "providerConfiguration.profileId missing")
        }

        // 先建 writer：配置加载失败也要落 failed 状态。
        let writer = TunnelStatusWriter(profileID: profileID, node: nil)
        stateQueue.sync { statusWriter = writer }
        writer.setStarting()
        startTimer(interval: SharedConstants.startingRefreshInterval)

        let envelope: TunnelConfigEnvelope
        do {
            envelope = try TunnelConfigEnvelope.load(expectedProfileID: profileID)
        } catch {
            let failure = (error as? TunnelFailure)
                ?? TunnelFailure(.configInvalid, message: error.localizedDescription)
            writer.setFailed(failure)
            throw failure
        }
        writer.setProfileID(envelope.profileID)
        ExtensionLogger.shared.log("config loaded for profile \(envelope.profileID), nodes=\(envelope.nodeName ?? "-")")

        guard let container = TunnelStorage.containerURL else {
            throw TunnelFailure(.configMissing, message: "App Group container unavailable")
        }
        let basePath = container.path
        let workingPath = basePath + "/veyl/working"
        let tempPath = basePath + "/veyl/tmp"
        try? FileManager.default.createDirectory(
            atPath: workingPath,
            withIntermediateDirectories: true
        )
        try? FileManager.default.createDirectory(
            atPath: tempPath,
            withIntermediateDirectories: true
        )

        let setupOptions = LibboxSetupOptions()
        setupOptions.basePath = basePath
        setupOptions.workingPath = workingPath
        setupOptions.tempPath = tempPath
        setupOptions.logMaxLines = 1000
        setupOptions.debug = false
        setupOptions.appVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "0"
        setupOptions.appMarketingVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
        setupOptions.crashReportSource = "NetworkExtension"
        setupOptions.oomKillerEnabled = true

        var setupError: NSError?
        let setupOK = LibboxSetup(setupOptions, &setupError)
        ExtensionLogger.shared.log("LibboxSetup ok=\(setupOK) error=\(setupError?.localizedDescription ?? "none")")
        if !setupOK || setupError != nil {
            let reason = sanitizeText(setupError?.localizedDescription ?? "unknown")
            throw TunnelFailure.fromLibbox(.setupFailed, message: "libbox setup failed: \(reason)")
        }

        let platformInterface = ExtensionPlatformInterface(self)
        stateQueue.sync { self.platformInterface = platformInterface }

        var serverError: NSError?
        guard let server = LibboxNewCommandServer(nil, platformInterface, &serverError) else {
            let reason = sanitizeText(serverError?.localizedDescription ?? "unknown")
            throw TunnelFailure(.setupFailed, message: "command server failed: \(reason)")
        }
        do {
            try server.start()
            ExtensionLogger.shared.log("command server started")
        } catch {
            server.close()
            stateQueue.sync { commandServer = nil }
            let reason = sanitizeText(error.localizedDescription)
            throw TunnelFailure(.setupFailed, message: "command server start failed: \(reason)")
        }
        stateQueue.sync { commandServer = server }

        do {
            ExtensionLogger.shared.log("starting service")
            try server.startOrReloadService(
                envelope.configContent,
                options: LibboxOverrideOptions()
            )
        } catch {
            server.close()
            stateQueue.sync { commandServer = nil }
            let reason = sanitizeText(error.localizedDescription)
            throw TunnelFailure.fromLibbox(.serviceStartFailed, message: "start service failed: \(reason)")
        }

        writer.setReady(node: envelope.nodeName)
        startTimer(interval: SharedConstants.heartbeatInterval)
        ExtensionLogger.shared.log("tunnel ready for profile \(envelope.profileID)")

        let tester = TunnelSpeedTester()
        tester.start()
        stateQueue.sync { speedTester = tester }

        // 自动测速由 App 侧分批驱动（它有进度/取消）；扩展只维护结果缓存供 speeds 查询。
        // 连接时先写一份空快照，避免主 App 转发上一次连接的旧结果。
        let cache = TunnelSpeedCache(profileID: envelope.profileID, tags: envelope.nodeTags)
        stateQueue.sync { speedCache = cache }
    }

    private func fail(_ failure: TunnelFailure) {
        ExtensionLogger.shared.log("tunnel failed: \(failure.code.stringValue) \(sanitizeText(failure.message))")
        stateQueue.sync { statusWriter?.setFailed(failure) }
        cancelTimers()
    }

    private func startTimer(interval: TimeInterval) {
        cancelTimers()
        let timer = DispatchSource.makeTimerSource(
            queue: DispatchQueue(label: "org.dessage.veyl.ios.tunnel.heartbeat")
        )
        timer.schedule(deadline: .now() + interval, repeating: interval)
        timer.setEventHandler { [weak self] in
            self?.stateQueue.sync {
                self?.statusWriter?.touch()
            }
        }
        timer.resume()
        stateQueue.sync { heartbeatTimer = timer }
    }

    private func cancelTimers() {
        stateQueue.sync {
            heartbeatTimer?.cancel()
            heartbeatTimer = nil
        }
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        stateQueue.sync { cancelled = true }
        if reason == .userInitiated || reason == .none {
            stateQueue.sync { statusWriter?.setIdle() }
            ExtensionLogger.shared.log("tunnel stopped by user")
        } else {
            let code = Self.code(for: reason)
            let failure = TunnelFailure(code, message: "stopped: reason \(reason.rawValue)")
            stateQueue.sync { statusWriter?.setFailed(failure) }
            ExtensionLogger.shared.log("tunnel stopped: reason \(reason.rawValue)")
        }
        cancelTimers()
        var tester: TunnelSpeedTester?
        stateQueue.sync {
            tester = speedTester
            speedTester = nil
        }
        tester?.stop()

        var server: LibboxCommandServer?
        stateQueue.sync { server = commandServer }
        if let server {
            try? server.closeService()
            server.close()
        }
        stateQueue.sync {
            commandServer = nil
            platformInterface = nil
            speedCache = nil
        }
        completionHandler()
    }

    // App → Extension：
    //   {"cmd":"urlTest","tags":["tag", ...]}（最多 4 个）
    //   {"cmd":"selectOutbound","group":"<selectorTag>","outbound":"<nodeTag>"}
    //   {"cmd":"speeds"}
    override func handleAppMessage(
        _ messageData: Data,
        completionHandler: ((Data?) -> Void)?
    ) {
        guard
            let object = try? JSONSerialization.jsonObject(with: messageData) as? [String: Any],
            let cmd = object["cmd"] as? String
        else {
            completionHandler?(nil)
            return
        }

        switch cmd {
        case "urlTest":
            handleUrlTest(object, completionHandler: completionHandler)
        case "selectOutbound":
            handleSelectOutbound(object, completionHandler: completionHandler)
        case "speeds":
            var cache: TunnelSpeedCache?
            stateQueue.sync { cache = speedCache }
            if let cache {
                completionHandler?(Self.encodeJSON(cache.snapshot()))
            } else {
                completionHandler?(nil)
            }
        default:
            completionHandler?(nil)
        }
    }

    private func handleUrlTest(_ object: [String: Any], completionHandler: ((Data?) -> Void)?) {
        guard let tags = object["tags"] as? [String], !tags.isEmpty else {
            completionHandler?(nil)
            return
        }
        let limited = Array(tags.prefix(4))
        var tester: TunnelSpeedTester?
        stateQueue.sync { tester = speedTester }
        guard let tester else {
            completionHandler?(
                Self.encodeSpeedResults(
                    limited.map {
                        ["tag": $0, "state": "untested", "error": "NOT_READY"]
                    }
                )
            )
            return
        }
        tester.test(tags: limited) { results in
            var cache: TunnelSpeedCache?
            self.stateQueue.sync { cache = self.speedCache }
            for result in results {
                cache?.record(result)
            }
            completionHandler?(
                Self.encodeSpeedResults(
                    results.map(Self.speedResultItem)
                )
            )
        }
    }

    private func handleSelectOutbound(_ object: [String: Any], completionHandler: ((Data?) -> Void)?) {
        guard
            let group = object["group"] as? String, !group.isEmpty,
            let outbound = object["outbound"] as? String, !outbound.isEmpty
        else {
            completionHandler?(Self.encodeJSON(["ok": false, "error": "invalid_argument"]))
            return
        }
        var tester: TunnelSpeedTester?
        stateQueue.sync { tester = speedTester }
        guard let tester else {
            completionHandler?(Self.encodeJSON(["ok": false, "error": "not_ready"]))
            return
        }
        tester.selectOutbound(group: group, outbound: outbound) { ok, error in
            if ok {
                // 与 setReady 同一写入路径：App 被回收后 reconcile 仍能读到新节点。
                var writer: TunnelStatusWriter?
                self.stateQueue.sync { writer = self.statusWriter }
                writer?.setNode(maskNodeName(outbound))
            }
            var payload: [String: Any] = ["ok": ok]
            if let error {
                payload["error"] = error
            }
            completionHandler?(Self.encodeJSON(payload))
        }
    }

    private static func speedResultItem(_ result: TunnelSpeedTester.Result) -> [String: Any] {
        var item: [String: Any] = [
            "tag": result.tag,
            "state": result.state.rawValue,
        ]
        if let delay = result.delayMS {
            item["delay_ms"] = Int(delay)
        }
        if let error = result.error {
            item["error"] = error
        }
        if let testedAt = result.testedAt {
            item["tested_at"] = testedAt * 1000
        }
        return item
    }

    private static func encodeJSON(_ object: [String: Any]) -> Data? {
        try? JSONSerialization.data(withJSONObject: object)
    }

    private static func encodeSpeedResults(_ items: [[String: Any]]) -> Data? {
        encodeJSON(["results": items])
    }

    private static func code(for reason: NEProviderStopReason) -> TunnelErrorCode {
        switch reason {
        case .providerFailed:
            return .providerFailed
        case .configurationRemoved:
            return .vpnRevoked
        default:
            return .disconnected
        }
    }
}
