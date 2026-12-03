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
    private let stateQueue = DispatchQueue(label: "xyz.dessage.veyl.tunnel.lifecycle")
    private var statusWriter: TunnelStatusWriter?
    private var heartbeatTimer: DispatchSourceTimer?
    private var platformInterface: ExtensionPlatformInterface?
    private var commandServer: LibboxCommandServer?
    private var speedTester: TunnelSpeedTester?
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
        #if DEBUG
        // S1 spike：连接后用当前节点 tag 自动跑一次，验证 command client / urlTest / 订阅链路。
        if let tag = envelope.nodeTag {
            tester.test(tags: [tag], timeout: 16) { results in
                for result in results {
                    ExtensionLogger.shared.log(
                        "spike speed \(result.tag): \(result.state.rawValue) delay=\(result.delayMS.map(String.init) ?? "-") error=\(result.error ?? "-")"
                    )
                }
            }
        }
        #endif
    }

    private func fail(_ failure: TunnelFailure) {
        ExtensionLogger.shared.log("tunnel failed: \(failure.code.stringValue) \(sanitizeText(failure.message))")
        stateQueue.sync { statusWriter?.setFailed(failure) }
        cancelTimers()
    }

    private func startTimer(interval: TimeInterval) {
        cancelTimers()
        let timer = DispatchSource.makeTimerSource(
            queue: DispatchQueue(label: "xyz.dessage.veyl.tunnel.heartbeat")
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
        }
        completionHandler()
    }

    // App → Extension：{"cmd":"urlTest","tags":["tag", ...]}，最多 4 个。
    override func handleAppMessage(
        _ messageData: Data,
        completionHandler: ((Data?) -> Void)?
    ) {
        guard
            let object = try? JSONSerialization.jsonObject(with: messageData) as? [String: Any],
            object["cmd"] as? String == "urlTest",
            let tags = object["tags"] as? [String],
            !tags.isEmpty
        else {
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
            completionHandler?(
                Self.encodeSpeedResults(
                    results.map { result in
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
                )
            )
        }
    }

    private static func encodeSpeedResults(_ items: [[String: Any]]) -> Data? {
        try? JSONSerialization.data(withJSONObject: ["results": items])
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
