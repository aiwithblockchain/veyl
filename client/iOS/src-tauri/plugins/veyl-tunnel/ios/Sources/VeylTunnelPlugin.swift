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
}

private let appGroupIdentifier = "group.xyz.dessage.veyl"
private let tunnelBundleIdentifier = "xyz.dessage.veyl.tunnel"
private let configRelativePath = "veyl/config.json"
private let statusRelativePath = "veyl/tunnel-status.json"
private let configSchemaVersion = 1
// 比 Rust 外层超时留出余量：start 60s、stop 10s。
private let startTimeout: TimeInterval = 55
private let stopTimeout: TimeInterval = 8

private struct StartArgs: Decodable {
  let config: String
  let profileId: String
  let statusChannel: Channel?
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

class VeylTunnelPlugin: Plugin {
  private let stateQueue = DispatchQueue(label: "xyz.dessage.veyl.plugin.state")
  private var tunnelManager: NETunnelProviderManager?
  private var cachedStatus: NEVPNStatus = .invalid
  private var cachedProfileId: String?
  private var statusChannel: Channel?
  private var observer: NSObjectProtocol?
  private let osLogger = Logger(subsystem: "xyz.dessage.veyl", category: "plugin")
  #if DEBUG
  private var debugSpeedTriggered = false
  #endif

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
  }

  // MARK: - Commands

  @objc public func tunnelPing(_ invoke: Invoke) {
    invoke.resolve("pong")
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

    stateQueue.sync { statusChannel = args.statusChannel }

    // 先让 manager 带着新 profileId 落盘，再写 config.json，保证扩展比对一致。
    prepareManager(profileId: args.profileId) { [weak self] result in
      guard let self else {
        invoke.reject(TunnelWireCode.startFailed)
        return
      }
      switch result {
      case .failure:
        invoke.reject(TunnelWireCode.startFailed)
      case .success(let manager):
        do {
          try self.writeConfigEnvelope(profileId: args.profileId, config: configObject)
        } catch {
          invoke.reject(TunnelWireCode.startFailed)
          return
        }
        do {
          try manager.connection.startVPNTunnel()
        } catch {
          NSLog("[veyl] tunnelStart startVPNTunnel failed: %@", String(describing: error))
          invoke.reject(TunnelWireCode.startFailed)
          return
        }
        self.waitForReady(profileId: args.profileId, timeout: startTimeout) { ok, code in
          if ok {
            invoke.resolve()
          } else {
            invoke.reject(code ?? TunnelWireCode.startFailed)
          }
        }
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
      let manager = existing ?? NETunnelProviderManager()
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

      let needsSave = existing == nil || profileChanged || schemaChanged
        || manager.connection.status == .invalid
      if !needsSave {
        self.stateQueue.sync {
          self.tunnelManager = manager
          self.cachedStatus = manager.connection.status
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

  private func configNodeTag() -> String? {
    guard let group = appGroupURL else { return nil }
    let url = group.appendingPathComponent(configRelativePath)
    guard let data = try? Data(contentsOf: url),
          let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let config = object["config"] as? [String: Any],
          let outbounds = config["outbounds"] as? [[String: Any]]
    else {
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
    return nil
  }

  private func refreshAndEmit() {
    let payload: StatusPayload = stateQueue.sync {
      if let tunnelManager {
        cachedStatus = tunnelManager.connection.status
        cachedProfileId = configurationProfileID(tunnelManager)
      }
      return buildStatusPayload()
    }
    if let channel = stateQueue.sync(execute: { statusChannel }) {
      try? channel.send(payload)
    }
    #if DEBUG
    if cachedStatus == .connected, !debugSpeedTriggered, let tag = configNodeTag() {
      debugSpeedTriggered = true
      osLogger.info("debug speedTest start tag=\(tag, privacy: .public)")
      runSpeedTest(tags: [tag]) { results, code in
        if let results {
          self.osLogger.info("debug speedTest result=\(String(describing: results), privacy: .public)")
        } else {
          self.osLogger.info("debug speedTest failed=\(code ?? "unknown", privacy: .public)")
        }
      }
    }
    #endif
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
    DispatchQueue.global().async { [weak self] in
      while Date() < deadline {
        if let file = self?.readStatusFile() {
          let phase = file["phase"] as? String
          let fileProfile = file["profileId"] as? String
          if phase == "ready", fileProfile == profileId {
            self?.refreshAndEmit()
            completion(true, nil)
            return
          }
          if phase == "failed", fileProfile == profileId {
            self?.refreshAndEmit()
            completion(false, TunnelWireCode.startFailed)
            return
          }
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

  private func writeConfigEnvelope(profileId: String, config: Any) throws {
    guard let group = appGroupURL else {
      throw NSError(
        domain: "veyl-tunnel",
        code: -1,
        userInfo: [NSLocalizedDescriptionKey: "App Group unavailable"]
      )
    }
    let directory = group.appendingPathComponent("veyl", isDirectory: true)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    let envelope: [String: Any] = [
      "schemaVersion": configSchemaVersion,
      "profileId": profileId,
      "writtenAt": Self.isoNow(),
      "config": config,
    ]
    let data = try JSONSerialization.data(withJSONObject: envelope, options: [.sortedKeys])
    let url = group.appendingPathComponent(configRelativePath)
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

  // MARK: - Keychain

  private var keychainService: String {
    Bundle.main.bundleIdentifier ?? "xyz.dessage.veyl"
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
