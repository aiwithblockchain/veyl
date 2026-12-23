import Foundation
import NetworkExtension
import os
import Security
import Tauri

private enum TunnelWireCode {
  static let startFailed = "start_failed"
  static let stopFailed = "stop_failed"
  static let unsupported = "unsupported"
  static let invalidState = "invalid_state"
  static let secretFailed = "secret_failed"
  // 与 core 的 WIRE_PERMISSION_DENIED 一致：用户在「添加 VPN 配置」弹窗点了不允许。
  static let permissionDenied = "VPN_PERMISSION_DENIED"
}

/// 用户拒绝授权等失败都落在 NEVPNErrorDomain；这类应引导去授权，而不是「隧道启动
/// 失败、重启 App」。具体码随系统版本变化，按域判定更稳。
/// 注意：configurationDisabled 也在这个域里，但它不是权限问题，由
/// `isConfigurationDisabledError` 单独处理（重新启用后重试）。
private func isTunnelAuthorizationError(_ error: Error) -> Bool {
  (error as NSError).domain == NEVPNErrorDomain
}

private let appGroupIdentifier = "group.org.dessage.veyl.ios"
private let tunnelBundleIdentifier = "org.dessage.veyl.ios.tunnel"
// 与 ios/tunnel/SharedConstants.swift 镜像：插件是独立 SPM 模块，编不到那份文件。
private let configRelativePath = "Library/veyl/config.json"
/// 1.0.4 及更早的信封位置；写入前先搬到新路径，避免扩展读到两份。
private let legacyConfigRelativePath = "veyl/config.json"
private let statusRelativePath = "veyl/tunnel-status.json"
private let speedsRelativePath = "veyl/speeds.json"
private let configSchemaVersion = 1
// 比 Rust 外层超时留出余量：start 60s、stop 10s。
private let startTimeout: TimeInterval = 55
private let stopTimeout: TimeInterval = 8

private struct StartArgs: Decodable {
  let config: String
  let profileId: String
  let statusChannel: Channel?
  let speedChannel: Channel?
}

private struct StageArgs: Decodable {
  let config: String
  let profileId: String
}

private struct AccountArgs: Decodable {
  let account: String
}

private struct SecretArgs: Decodable {
  let account: String
  let value: String
}

private struct SpeedArgs: Decodable {
  let tags: [String]
}

private struct SelectArgs: Decodable {
  let group: String
  let outbound: String
}

private struct SpeedSnapshotArgs: Decodable {
  let profileId: String
}

// source: current（本次连接产生）/ previous（上次连接留下）/ none（没有该配置的快照）。
private struct SpeedSnapshotPayload: Encodable {
  let profileId: String
  let updatedAt: String?
  let source: String
  let results: [SpeedItem]
}

private struct SelectResult: Encodable {
  let ok: Bool
  var error: String?
}

private struct StatusError: Encodable {
  let code: String
  let message: String
  var reason: String?
  var hint: String?
}

private struct StatusPayload: Encodable {
  let state: String
  var substate: String?
  var profileId: String?
  var node: String?
  var error: StatusError?
  let updatedAt: String
}

// 扩展落盘 `veyl/speeds.json`，这里原样转发到 speedChannel。
private struct SpeedItem: Codable {
  let tag: String
  let state: String
  let delayMS: Int?
  let error: String?
  let testedAt: Int64?

  enum CodingKeys: String, CodingKey {
    case tag, state, error
    case delayMS = "delay_ms"
    case testedAt = "tested_at"
  }
}

private struct SpeedSnapshot: Codable {
  let profileId: String?
  let updatedAt: String?
  let results: [SpeedItem]
}

class VeylTunnelPlugin: Plugin {
  private let stateQueue = DispatchQueue(label: "org.dessage.veyl.ios.plugin.state")
  private var tunnelManager: NETunnelProviderManager?
  private var cachedStatus: NEVPNStatus = .invalid
  private var cachedProfileId: String?
  private var statusChannel: Channel?
  private var speedChannel: Channel?
  private var speedTimer: DispatchSourceTimer?
  private var lastSpeedStamp: String?
  private var speedSessionStartedAt: Date?
  private let speedStampFormatter: ISO8601DateFormatter = {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return formatter
  }()
  private var observer: NSObjectProtocol?
  private let osLogger = Logger(subsystem: "org.dessage.veyl.ios", category: "plugin")
  override init() {
    super.init()
    observer = NotificationCenter.default.addObserver(
      forName: .NEVPNStatusDidChange,
      object: nil,
      queue: nil
    ) { [weak self] _ in
      self?.refreshAndEmit()
    }
    reloadManager()
  }

  deinit {
    if let observer {
      NotificationCenter.default.removeObserver(observer)
    }
    speedTimer?.cancel()
  }

  // MARK: - Commands

  @objc public func tunnelPing(_ invoke: Invoke) {
    invoke.resolve("pong")
  }

  @objc public func tunnelStage(_ invoke: Invoke) {
    let args: StageArgs
    do {
      args = try invoke.parseArgs(StageArgs.self)
    } catch {
      invoke.reject(TunnelWireCode.invalidState)
      return
    }
    guard !args.profileId.isEmpty,
          let configData = args.config.data(using: .utf8),
          let configObject = try? JSONSerialization.jsonObject(with: configData)
    else {
      invoke.reject(TunnelWireCode.invalidState)
      return
    }
    // 信封只给下次 tunnelStart 消费；若 manager 仍是别的 profileId，写进去会让扩展
    // 重启时 profileMismatch，所以不一致就跳过，等 tunnelStart 一并写 manager+信封。
    findManager { [weak self] manager in
      guard let self else {
        invoke.reject(TunnelWireCode.startFailed)
        return
      }
      if let manager,
         self.configurationProfileID(manager) != args.profileId
      {
        invoke.resolve()
        return
      }
      do {
        try self.writeConfigEnvelope(profileId: args.profileId, config: configObject)
        invoke.resolve()
      } catch {
        NSLog("[veyl] tunnelStage writeConfigEnvelope failed: %@", String(describing: error))
        invoke.reject(TunnelWireCode.startFailed)
      }
    }
  }

  @objc public func tunnelStart(_ invoke: Invoke) {
    let args: StartArgs
    do {
      args = try invoke.parseArgs(StartArgs.self)
    } catch {
      invoke.reject(TunnelWireCode.invalidState)
      return
    }
    guard !args.profileId.isEmpty,
          let configData = args.config.data(using: .utf8),
          let configObject = try? JSONSerialization.jsonObject(with: configData)
    else {
      invoke.reject(TunnelWireCode.invalidState)
      return
    }

    stateQueue.sync {
      statusChannel = args.statusChannel
      speedChannel = args.speedChannel
      lastSpeedStamp = nil
      speedSessionStartedAt = Date()
    }

    // 先让 manager 带着新 profileId 落盘，再写 config.json，保证扩展比对一致。
    prepareManager(profileId: args.profileId) { [weak self] result in
      guard let self else {
        invoke.reject(TunnelWireCode.startFailed)
        return
      }
      switch result {
      case .failure(let error):
        invoke.reject(self.wireCode(for: error))
      case .success(let manager):
        do {
          try self.writeConfigEnvelope(profileId: args.profileId, config: configObject)
        } catch {
          invoke.reject(TunnelWireCode.startFailed)
          return
        }
        let startAndWait = {
          self.waitForReady(profileId: args.profileId, timeout: startTimeout) { ok, code in
            if ok {
              self.startSpeedWatcher()
              invoke.resolve()
            } else {
              invoke.reject(code ?? TunnelWireCode.startFailed)
            }
          }
        }
        do {
          try manager.connection.startVPNTunnel()
        } catch {
          guard self.isConfigurationDisabledError(error) else {
            NSLog("[veyl] tunnelStart startVPNTunnel failed: %@", String(describing: error))
            invoke.reject(self.wireCode(for: error))
            return
          }
          // 配置被系统禁用：重新启用并重试一次，仍失败才按启动失败上报。
          NSLog("[veyl] tunnelStart configuration disabled, re-enabling and retrying")
          self.enableAndReload(manager) { enableError in
            if enableError != nil {
              invoke.reject(TunnelWireCode.startFailed)
              return
            }
            do {
              try manager.connection.startVPNTunnel()
            } catch {
              NSLog("[veyl] tunnelStart retry startVPNTunnel failed: %@", String(describing: error))
              invoke.reject(self.wireCode(for: error))
              return
            }
            startAndWait()
          }
          return
        }
        startAndWait()
      }
    }
  }

  @objc public func tunnelStop(_ invoke: Invoke) {
    // 没有现存 manager 就是已停止，不要为此新建空配置。
    findManager { [weak self] manager in
      guard let self else {
        invoke.reject(TunnelWireCode.stopFailed)
        return
      }
      guard let manager else {
        invoke.resolve()
        return
      }
      let status = manager.connection.status
      if status == .disconnected || status == .invalid {
        invoke.resolve()
        return
      }
      manager.connection.stopVPNTunnel()
      self.stopSpeedWatcher()
      self.waitForStatus(timeout: stopTimeout) { ok in
        if ok {
          invoke.resolve()
        } else {
          invoke.reject(TunnelWireCode.stopFailed)
        }
      }
    }
  }

  @objc public func speedTest(_ invoke: Invoke) {
    let args: SpeedArgs
    do {
      args = try invoke.parseArgs(SpeedArgs.self)
    } catch {
      invoke.reject("invalid_state")
      return
    }
    guard !args.tags.isEmpty else {
      invoke.reject("invalid_state")
      return
    }
    runSpeedTest(tags: Array(args.tags.prefix(4))) { results, code in
      if let results {
        invoke.resolve(["results": results] as [String: Any?])
      } else {
        invoke.reject(code ?? "urltest_failed")
      }
    }
  }

  // Rust MobileBridge.select_outbound 对应：扩展回 {ok, error?}。
  @objc public func selectOutbound(_ invoke: Invoke) {
    let args: SelectArgs
    do {
      args = try invoke.parseArgs(SelectArgs.self)
    } catch {
      invoke.resolve(SelectResult(ok: false, error: "invalid_argument"))
      return
    }
    guard !args.group.isEmpty, !args.outbound.isEmpty else {
      invoke.resolve(SelectResult(ok: false, error: "invalid_argument"))
      return
    }
    var manager: NETunnelProviderManager?
    stateQueue.sync { manager = tunnelManager }
    guard let manager,
          let session = manager.connection as? NETunnelProviderSession,
          session.status == .connected
    else {
      invoke.resolve(SelectResult(ok: false, error: "not_ready"))
      return
    }
    let payload: [String: Any] = [
      "cmd": "selectOutbound",
      "group": args.group,
      "outbound": args.outbound,
    ]
    guard let data = try? JSONSerialization.data(withJSONObject: payload) else {
      invoke.resolve(SelectResult(ok: false, error: "invalid_argument"))
      return
    }
    let lock = NSLock()
    var finished = false
    func finish(_ result: SelectResult) {
      lock.lock()
      let shouldSend = !finished
      finished = true
      lock.unlock()
      guard shouldSend else { return }
      if result.ok {
        osLogger.info(
          "selectOutbound ok group=\(args.group, privacy: .public) outbound=\(args.outbound, privacy: .public)"
        )
      } else {
        osLogger.info("selectOutbound failed=\(result.error ?? "unknown", privacy: .public)")
      }
      invoke.resolve(result)
    }
    DispatchQueue.global().asyncAfter(deadline: .now() + 5) {
      finish(SelectResult(ok: false, error: "timeout"))
    }
    do {
      try session.sendProviderMessage(data) { response in
        guard let response,
              let object = try? JSONSerialization.jsonObject(with: response) as? [String: Any]
        else {
          finish(SelectResult(ok: false, error: "invalid_argument"))
          return
        }
        finish(SelectResult(ok: object["ok"] as? Bool ?? false, error: object["error"] as? String))
      }
    } catch {
      finish(SelectResult(ok: false, error: "not_ready"))
    }
  }

  // 冷启动时 Rust 没有内存缓存，直接读 App Group 的历史快照；按 profileId 过滤。
  @objc public func speedSnapshot(_ invoke: Invoke) {
    let args: SpeedSnapshotArgs
    do {
      args = try invoke.parseArgs(SpeedSnapshotArgs.self)
    } catch {
      invoke.reject("invalid_argument")
      return
    }
    guard !args.profileId.isEmpty else {
      invoke.reject("invalid_argument")
      return
    }
    guard let stored = readSpeedSnapshot(), stored.profileId == args.profileId else {
      #if DEBUG
      osLogger.info(
        "debug speedSnapshot profile=\(args.profileId, privacy: .public) source=none results=0"
      )
      #endif
      invoke.resolve(SpeedSnapshotPayload(
        profileId: args.profileId,
        updatedAt: nil,
        source: "none",
        results: []
      ))
      return
    }
    let startedAt = stateQueue.sync { speedSessionStartedAt }
    var source = "previous"
    if let startedAt,
       let updated = stored.updatedAt.flatMap({ speedStampFormatter.date(from: $0) }),
       updated >= startedAt
    {
      source = "current"
    }
    #if DEBUG
    osLogger.info(
      "debug speedSnapshot profile=\(args.profileId, privacy: .public) source=\(source, privacy: .public) results=\(stored.results.count, privacy: .public)"
    )
    #endif
    invoke.resolve(SpeedSnapshotPayload(
      profileId: args.profileId,
      updatedAt: stored.updatedAt,
      source: source,
      results: stored.results
    ))
  }

  @objc public func tunnelStatus(_ invoke: Invoke) {
    let payload: StatusPayload = stateQueue.sync {
      if let tunnelManager {
        cachedStatus = tunnelManager.connection.status
        cachedProfileId = configurationProfileID(tunnelManager)
      }
      return buildStatusPayload()
    }
    invoke.resolve(payload)
  }

  // MARK: - Secrets（service = bundle id，account = profileId，默认 access group）

  @objc public func secretsSet(_ invoke: Invoke) {
    do {
      let args = try invoke.parseArgs(SecretArgs.self)
      guard !args.account.isEmpty, let data = args.value.data(using: .utf8) else {
        invoke.reject(TunnelWireCode.secretFailed)
        return
      }
      let query = keychainQuery(account: args.account)
      let attributes: [String: Any] = [kSecValueData as String: data]
      var status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
      if status == errSecItemNotFound {
        var addQuery = query
        addQuery[kSecValueData as String] = data
        addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        status = SecItemAdd(addQuery as CFDictionary, nil)
      }
      if status == errSecSuccess {
        invoke.resolve()
      } else {
        invoke.reject(TunnelWireCode.secretFailed)
      }
    } catch {
      invoke.reject(TunnelWireCode.secretFailed)
    }
  }

  @objc public func secretsGet(_ invoke: Invoke) {
    do {
      let args = try invoke.parseArgs(AccountArgs.self)
      var query = keychainQuery(account: args.account)
      query[kSecReturnData as String] = true
      query[kSecMatchLimit as String] = kSecMatchLimitOne
      var item: CFTypeRef?
      let status = SecItemCopyMatching(query as CFDictionary, &item)
      if status == errSecItemNotFound {
        invoke.resolve()
        return
      }
      guard status == errSecSuccess,
            let data = item as? Data,
            let value = String(data: data, encoding: .utf8)
      else {
        invoke.reject(TunnelWireCode.secretFailed)
        return
      }
      invoke.resolve(value)
    } catch {
      invoke.reject(TunnelWireCode.secretFailed)
    }
  }

  @objc public func secretsDelete(_ invoke: Invoke) {
    do {
      let args = try invoke.parseArgs(AccountArgs.self)
      let status = SecItemDelete(keychainQuery(account: args.account) as CFDictionary)
      if status == errSecSuccess || status == errSecItemNotFound {
        invoke.resolve()
      } else {
        invoke.reject(TunnelWireCode.secretFailed)
      }
    } catch {
      invoke.reject(TunnelWireCode.secretFailed)
    }
  }

  // MARK: - Manager

  private func configurationProfileID(_ manager: NETunnelProviderManager) -> String? {
    (manager.protocolConfiguration as? NETunnelProviderProtocol)?
      .providerConfiguration?["profileId"] as? String
  }

  private func reloadManager() {
    NETunnelProviderManager.loadAllFromPreferences { [weak self] managers, _ in
      guard let self else { return }
      let found = managers?.first { manager in
        (manager.protocolConfiguration as? NETunnelProviderProtocol)?
          .providerBundleIdentifier == tunnelBundleIdentifier
      }
      self.stateQueue.sync {
        if let found {
          self.tunnelManager = found
          self.cachedStatus = found.connection.status
          self.cachedProfileId = self.configurationProfileID(found)
        } else {
          self.tunnelManager = nil
          self.cachedStatus = .invalid
          self.cachedProfileId = nil
        }
      }
      // 启动 reconcile 前要先把真实状态推出去。
      self.refreshAndEmit()
    }
  }

  private func findManager(completion: @escaping (NETunnelProviderManager?) -> Void) {
    var cached: NETunnelProviderManager?
    stateQueue.sync { cached = tunnelManager }
    if let cached {
      completion(cached)
      return
    }
    NETunnelProviderManager.loadAllFromPreferences { [weak self] managers, _ in
      let found = managers?.first { manager in
        (manager.protocolConfiguration as? NETunnelProviderProtocol)?
          .providerBundleIdentifier == tunnelBundleIdentifier
      }
      if let found, let self {
        self.stateQueue.sync {
          self.tunnelManager = found
          self.cachedStatus = found.connection.status
          self.cachedProfileId = self.configurationProfileID(found)
        }
      }
      completion(found)
    }
  }

  private func prepareManager(
    profileId: String,
    completion: @escaping (Result<NETunnelProviderManager, Error>) -> Void
  ) {
    findManager { [weak self] existing in
      guard let self else {
        completion(.failure(NSError(
          domain: "veyl-tunnel",
          code: -1,
          userInfo: [NSLocalizedDescriptionKey: "released"]
        )))
        return
      }
      guard let existing else {
        self.applyAndPersist(
          manager: NETunnelProviderManager(),
          profileId: profileId,
          isNew: true,
          completion: completion
        )
        return
      }
      // 缓存的 manager 可能已过期：别的 VPN 配置拿到启用权时系统会把本配置置为
      // enabled = 0，内存里的 isEnabled 仍是 true。先按落盘状态刷新再决定是否保存。
      existing.loadFromPreferences { loadError in
        if let loadError {
          NSLog("[veyl] tunnelStart refresh loadFromPreferences failed: %@", String(describing: loadError))
        }
        self.applyAndPersist(
          manager: existing,
          profileId: profileId,
          isNew: false,
          forceSave: loadError != nil,
          completion: completion
        )
      }
    }
  }

  private func applyAndPersist(
    manager: NETunnelProviderManager,
    profileId: String,
    isNew: Bool,
    forceSave: Bool = false,
    completion: @escaping (Result<NETunnelProviderManager, Error>) -> Void
  ) {
    // 先记下落盘时的启用状态：下面会把 manager.isEnabled 改为 true，改完就看不出来了。
    let wasEnabled = manager.isEnabled
    let proto = (manager.protocolConfiguration as? NETunnelProviderProtocol)
      ?? NETunnelProviderProtocol()
    var configuration = proto.providerConfiguration ?? [:]
    let profileChanged = (configuration["profileId"] as? String) != profileId
    let schemaChanged = (configuration["schemaVersion"] as? Int) != configSchemaVersion
    configuration["profileId"] = profileId
    configuration["schemaVersion"] = configSchemaVersion
    proto.providerBundleIdentifier = tunnelBundleIdentifier
    proto.serverAddress = "veyl"
    proto.providerConfiguration = configuration
    manager.protocolConfiguration = proto
    manager.localizedDescription = "veyl"
    manager.isEnabled = true

    let status = manager.connection.status
    let active = status == .connecting || status == .connected
      || status == .reasserting || status == .disconnecting
    let needsSave = !active
      && (forceSave || isNew || profileChanged || schemaChanged || !wasEnabled || status == .invalid)
    if !needsSave {
      self.stateQueue.sync {
        self.tunnelManager = manager
        self.cachedStatus = status
        self.cachedProfileId = profileId
      }
      completion(.success(manager))
      return
    }

    manager.saveToPreferences { saveError in
      if let saveError {
        NSLog("[veyl] tunnelStart saveToPreferences failed: %@", String(describing: saveError))
        completion(.failure(saveError))
        return
      }
      manager.loadFromPreferences { loadError in
        if let loadError {
          NSLog("[veyl] tunnelStart loadFromPreferences failed: %@", String(describing: loadError))
          completion(.failure(loadError))
          return
        }
        self.stateQueue.sync {
          self.tunnelManager = manager
          self.cachedStatus = manager.connection.status
          self.cachedProfileId = profileId
        }
        completion(.success(manager))
      }
    }
  }

  // 系统同一时间只允许一个设备 VPN 配置处于启用状态；别的 VPN 应用占用启用权时，
  // 本配置会被置为 enabled = 0，startVPNTunnel 直接抛这个错误。
  private func isConfigurationDisabledError(_ error: Error) -> Bool {
    let nsError = error as NSError
    return nsError.domain == NEVPNErrorDomain
      && nsError.code == NEVPNError.configurationDisabled.rawValue
  }

  private func wireCode(for error: Error) -> String {
    if isConfigurationDisabledError(error) {
      return TunnelWireCode.startFailed
    }
    return isTunnelAuthorizationError(error)
      ? TunnelWireCode.permissionDenied
      : TunnelWireCode.startFailed
  }

  private func enableAndReload(
    _ manager: NETunnelProviderManager,
    completion: @escaping (Error?) -> Void
  ) {
    manager.isEnabled = true
    manager.saveToPreferences { saveError in
      if let saveError {
        NSLog("[veyl] tunnelStart re-enable saveToPreferences failed: %@", String(describing: saveError))
        completion(saveError)
        return
      }
      manager.loadFromPreferences { loadError in
        if let loadError {
          NSLog("[veyl] tunnelStart re-enable loadFromPreferences failed: %@", String(describing: loadError))
        }
        completion(nil)
      }
    }
  }

  private func runSpeedTest(
    tags: [String],
    completion: @escaping ([[String: Any]]?, String?) -> Void
  ) {
    var manager: NETunnelProviderManager?
    stateQueue.sync { manager = tunnelManager }
    guard let manager,
          let session = manager.connection as? NETunnelProviderSession,
          session.status == .connected
    else {
      completion(nil, "not_ready")
      return
    }
    let payload: [String: Any] = ["cmd": "urlTest", "tags": tags]
    guard let data = try? JSONSerialization.data(withJSONObject: payload) else {
      completion(nil, "invalid_state")
      return
    }
    let lock = NSLock()
    var finished = false
    func finish(_ results: [[String: Any]]?, _ code: String?) {
      lock.lock()
      let shouldSend = !finished
      finished = true
      lock.unlock()
      if shouldSend {
        completion(results, code)
      }
    }
    DispatchQueue.global().asyncAfter(deadline: .now() + 20) {
      finish(nil, "timeout")
    }
    do {
      try session.sendProviderMessage(data) { response in
        guard let response,
              let object = try? JSONSerialization.jsonObject(with: response) as? [String: Any],
              let results = object["results"] as? [[String: Any]]
        else {
          finish(nil, "urltest_failed")
          return
        }
        finish(results, nil)
      }
    } catch {
      finish(nil, "not_ready")
    }
  }

  // MARK: - Speed relay（扩展写 speeds.json，这里转发给 speedChannel）

  private func startSpeedWatcher() {
    stateQueue.sync {
      speedTimer?.cancel()
      let timer = DispatchSource.makeTimerSource(
        queue: DispatchQueue(label: "org.dessage.veyl.ios.speed-watch")
      )
      timer.schedule(deadline: .now() + 0.5, repeating: 0.5)
      timer.setEventHandler { [weak self] in
        self?.pollSpeeds()
      }
      timer.resume()
      speedTimer = timer
    }
  }

  private func stopSpeedWatcher() {
    stateQueue.sync {
      speedTimer?.cancel()
      speedTimer = nil
      lastSpeedStamp = nil
    }
  }

  private func pollSpeeds() {
    guard let snapshot = readSpeedSnapshot() else {
      return
    }
    let stamp = snapshot.updatedAt ?? ""
    guard stamp != stateQueue.sync(execute: { lastSpeedStamp }) else {
      return
    }
    stateQueue.sync { lastSpeedStamp = stamp }
    // 上一次连接落盘的旧快照不能推给本次会话。
    if let startedAt = stateQueue.sync(execute: { speedSessionStartedAt }),
       let updated = speedStampFormatter.date(from: stamp),
       updated < startedAt
    {
      return
    }
    if let channel = stateQueue.sync(execute: { speedChannel }) {
      try? channel.send(snapshot)
    }
    #if DEBUG
    osLogger.info(
      "debug speeds snapshot results=\(snapshot.results.count, privacy: .public)"
    )
    #endif
  }

  private func readSpeedSnapshot() -> SpeedSnapshot? {
    guard let group = appGroupURL else { return nil }
    let url = group.appendingPathComponent(speedsRelativePath)
    guard let data = try? Data(contentsOf: url) else { return nil }
    return try? JSONDecoder().decode(SpeedSnapshot.self, from: data)
  }

  private func refreshAndEmit() {
    let (payload, status): (StatusPayload, NEVPNStatus) = stateQueue.sync {
      if let tunnelManager {
        cachedStatus = tunnelManager.connection.status
        cachedProfileId = configurationProfileID(tunnelManager)
      }
      return (buildStatusPayload(), cachedStatus)
    }
    if let channel = stateQueue.sync(execute: { statusChannel }) {
      try? channel.send(payload)
    }
    if status == .disconnected || status == .invalid {
      stopSpeedWatcher()
    }
  }

  private func buildStatusPayload() -> StatusPayload {
    let file = readStatusFile()
    let state = mapStatus(cachedStatus)
    var error: StatusError?
    if state == "failed",
       let raw = file?["error"] as? [String: Any],
       let code = raw["code"] as? String
    {
      error = StatusError(
        code: code,
        message: raw["message"] as? String ?? "",
        reason: raw["reason"] as? String,
        hint: raw["hint"] as? String
      )
    }
    return StatusPayload(
      state: state,
      substate: nil,
      profileId: cachedProfileId ?? file?["profileId"] as? String,
      node: file?["node"] as? String,
      error: error,
      updatedAt: Self.isoNow()
    )
  }

  private func mapStatus(_ status: NEVPNStatus) -> String {
    switch status {
    case .invalid, .disconnected: return "idle"
    case .connecting, .reasserting: return "connecting"
    case .connected: return "connected"
    case .disconnecting: return "disconnecting"
    default: return "failed"
    }
  }

  private func waitForReady(
    profileId: String,
    timeout: TimeInterval,
    completion: @escaping (Bool, String?) -> Void
  ) {
    let deadline = Date().addingTimeInterval(timeout)
    let waitStartedAt = Date()
    DispatchQueue.global().async { [weak self] in
      guard let self else {
        completion(false, TunnelWireCode.startFailed)
        return
      }
      var sawFreshStatus = false
      while Date() < deadline {
        if let file = self.readStatusFile() {
          let phase = file["phase"] as? String
          let fileProfile = file["profileId"] as? String
          // 状态文件可能是上一次连接留下的；mtime 早于本次启动就不算数。
          let startedAt = self.stateQueue.sync { self.speedSessionStartedAt }
          let fileDate = self.statusFileDate()
          let fresh = fileDate == nil || startedAt == nil || fileDate! >= startedAt!
          if fresh, fileProfile == profileId {
            sawFreshStatus = true
            if phase == "ready" {
              self.refreshAndEmit()
              completion(true, nil)
              return
            }
            if phase == "failed" {
              self.refreshAndEmit()
              completion(false, TunnelWireCode.startFailed)
              return
            }
          }
        }
        // 配置被禁用时系统直接拒绝启动命令，startVPNTunnel 不一定抛错，扩展也不会
        // 启动。8 秒内既没写本次状态文件、连接也没进入连接中/已连接，就不必干等
        // startTimeout（55 秒）。
        let connectionStatus = self.stateQueue.sync {
          self.tunnelManager?.connection.status ?? .invalid
        }
        if !sawFreshStatus,
           Date().timeIntervalSince(waitStartedAt) >= 8,
           connectionStatus == .invalid || connectionStatus == .disconnected
        {
          self.refreshAndEmit()
          completion(false, TunnelWireCode.startFailed)
          return
        }
        Thread.sleep(forTimeInterval: 0.3)
      }
      completion(false, TunnelWireCode.startFailed)
    }
  }

  private func waitForStatus(timeout: TimeInterval, completion: @escaping (Bool) -> Void) {
    let deadline = Date().addingTimeInterval(timeout)
    DispatchQueue.global().async { [weak self] in
      while Date() < deadline {
        let status = self?.stateQueue.sync { self?.tunnelManager?.connection.status ?? .invalid } ?? .invalid
        if status == .disconnected || status == .invalid {
          self?.refreshAndEmit()
          completion(true)
          return
        }
        Thread.sleep(forTimeInterval: 0.2)
      }
      completion(false)
    }
  }

  // MARK: - Files

  private var appGroupURL: URL? {
    FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroupIdentifier)
  }

  /// 信封位置。与扩展侧 TunnelStorage.configFileURL 同一套规则：新路径没有文件、
  /// 旧路径有时，先把旧信封搬到新路径再返回，保证升级后 always-on 恢复仍读到它。
  private func configFileURL(in group: URL) -> URL {
    let current = group.appendingPathComponent(configRelativePath)
    let legacy = group.appendingPathComponent(legacyConfigRelativePath)
    let fileManager = FileManager.default
    if fileManager.fileExists(atPath: current.path) {
      return current
    }
    guard fileManager.fileExists(atPath: legacy.path) else {
      return current
    }
    do {
      try fileManager.createDirectory(
        at: current.deletingLastPathComponent(),
        withIntermediateDirectories: true
      )
      try fileManager.moveItem(at: legacy, to: current)
    } catch {
      // 并发下扩展可能刚把旧文件复制走并删除，这时旧路径已不存在，改看新路径。
      return fileManager.fileExists(atPath: current.path) ? current : legacy
    }
    return current
  }

  private func writeConfigEnvelope(profileId: String, config: Any) throws {
    guard let group = appGroupURL else {
      throw NSError(
        domain: "veyl-tunnel",
        code: -1,
        userInfo: [NSLocalizedDescriptionKey: "App Group unavailable"]
      )
    }
    let url = configFileURL(in: group)
    try FileManager.default.createDirectory(
      at: url.deletingLastPathComponent(),
      withIntermediateDirectories: true
    )
    let envelope: [String: Any] = [
      "schemaVersion": configSchemaVersion,
      "profileId": profileId,
      "writtenAt": Self.isoNow(),
      "config": config,
    ]
    let data = try JSONSerialization.data(withJSONObject: envelope, options: [.sortedKeys])
    try data.write(to: url, options: .atomic)
    try? FileManager.default.setAttributes(
      [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
      ofItemAtPath: url.path
    )
  }

  private func readStatusFile() -> [String: Any]? {
    guard let group = appGroupURL else {
      return nil
    }
    let url = group.appendingPathComponent(statusRelativePath)
    guard let data = try? Data(contentsOf: url),
          let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else {
      return nil
    }
    return object
  }

  private func statusFileDate() -> Date? {
    guard let group = appGroupURL else { return nil }
    let url = group.appendingPathComponent(statusRelativePath)
    return (try? FileManager.default.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date
  }

  // MARK: - Keychain

  private var keychainService: String {
    Bundle.main.bundleIdentifier ?? "org.dessage.veyl.ios"
  }

  private func keychainQuery(account: String) -> [String: Any] {
    [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: keychainService,
      kSecAttrAccount as String: account,
    ]
  }

  static func isoNow() -> String {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return formatter.string(from: Date())
  }

  // Rust 端只接受 .mmmZ 或整秒 Z；两种都视为合法。
  static func isValidUpdatedAt(_ value: String) -> Bool {
    let pattern = #"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{3})?Z$"#
    return value.range(of: pattern, options: .regularExpression) != nil
  }
}

@_cdecl("init_plugin_veyl_tunnel")
public func initPlugin() -> Plugin {
  return VeylTunnelPlugin()
}
