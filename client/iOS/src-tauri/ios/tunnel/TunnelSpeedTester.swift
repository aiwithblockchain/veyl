import Foundation
import Libbox

// 扩展内测速：本地 LibboxCommandClient 连自己的 command.sock，调 urlTest，
// 从 SubscribeOutbounds 的 urlTestTime/urlTestDelay 判定 ok / unreachable / untested。
final class TunnelSpeedTester: NSObject, LibboxCommandClientHandlerProtocol {
    enum State: String {
        case ok
        case unreachable
        case untested
    }

    struct Result {
        let tag: String
        let state: State
        let delayMS: Int32?
        let error: String?
        let testedAt: Int64?
    }

    private struct TagRun {
        let requestedAt: Int64
        var timer: DispatchSourceTimer?
        var completions: [(Result) -> Void]
    }

    private let stateQueue = DispatchQueue(label: "org.dessage.veyl.ios.speed")
    private var client: LibboxCommandClient?
    private var active: [String: TagRun] = [:]
    private var historySeen: Set<String> = []
    private var lastItems: [String: (time: Int64, delay: Int32)] = [:]
    private var isConnected = false

    func start() {
        stateQueue.async { [weak self] in
            guard let self, self.client == nil else { return }
            let options = LibboxCommandClientOptions()
            options.addCommand(LibboxCommandOutbounds)
            let client = LibboxNewCommandClient(self, options)
            do {
                try client?.connect()
                self.client = client
                ExtensionLogger.shared.log("speed tester connected")
            } catch {
                ExtensionLogger.shared.log("speed tester connect failed: \(sanitizeText(error.localizedDescription))")
            }
        }
    }

    func stop() {
        stateQueue.async { [weak self] in
            guard let self else { return }
            try? self.client?.disconnect()
            self.client = nil
            self.isConnected = false
            for (_, run) in self.active {
                run.timer?.cancel()
            }
            self.active.removeAll()
        }
    }

    /// 返回结果顺序与入参 tags 一致。
    func test(
        tags: [String],
        timeout: TimeInterval = 16,
        completion: @escaping ([Result]) -> Void
    ) {
        var seen: Set<String> = []
        let unique = tags.filter { seen.insert($0).inserted }
        guard !unique.isEmpty else {
            completion([])
            return
        }
        let group = DispatchGroup()
        let lock = NSLock()
        var results: [String: Result] = [:]
        for tag in unique {
            group.enter()
            run(tag: tag, timeout: timeout) { result in
                lock.lock()
                results[tag] = result
                lock.unlock()
                group.leave()
            }
        }
        group.notify(queue: .global()) {
            lock.lock()
            let ordered = unique.compactMap { results[$0] }
            lock.unlock()
            completion(ordered)
        }
    }

    /// selector 热切换出口；不重启隧道、不中断已有连接。
    func selectOutbound(group: String, outbound: String, completion: @escaping (Bool, String?) -> Void) {
        stateQueue.async { [weak self] in
            guard let self, let client = self.client else {
                completion(false, "not_ready")
                return
            }
            do {
                try client.selectOutbound(group, outboundTag: outbound)
                ExtensionLogger.shared.log(
                    "selectOutbound \(sanitizeText(group)) -> \(sanitizeText(outbound)) ok"
                )
                completion(true, nil)
            } catch {
                let text = sanitizeText(error.localizedDescription)
                ExtensionLogger.shared.log("selectOutbound failed: \(text)")
                completion(false, Self.selectErrorCode(text))
            }
        }
    }

    private static func selectErrorCode(_ text: String) -> String {
        let lowered = text.lowercased()
        if lowered.contains("not found") || lowered.contains("no such") {
            return "not_found"
        }
        if lowered.contains("closed") || lowered.contains("not connected") || lowered.contains("not started") {
            return "not_ready"
        }
        return "invalid_argument"
    }

    private func run(tag: String, timeout: TimeInterval, completion: @escaping (Result) -> Void) {
        stateQueue.async { [weak self] in
            guard let self else { return }
            guard let client = self.client else {
                completion(Result(tag: tag, state: .untested, delayMS: nil, error: "NOT_READY", testedAt: nil))
                return
            }
            if var existing = self.active[tag] {
                // 同一 tag 同时只允许一个 in-flight；后来者共享结果，不能丢回调。
                existing.completions.append(completion)
                self.active[tag] = existing
                return
            }
            let requestedAt = Int64(Date().timeIntervalSince1970)
            self.active[tag] = TagRun(
                requestedAt: requestedAt,
                timer: nil,
                completions: [completion]
            )
            do {
                try client.urlTest(tag)
            } catch {
                self.active.removeValue(forKey: tag)
                ExtensionLogger.shared.log("speed urlTest \(tag) failed: \(sanitizeText(error.localizedDescription))")
                let failure = Result(tag: tag, state: .untested, delayMS: nil, error: "URLTEST_FAILED", testedAt: nil)
                completion(failure)
                return
            }
            let timer = DispatchSource.makeTimerSource(queue: self.stateQueue)
            timer.schedule(deadline: .now() + timeout)
            timer.setEventHandler { [weak self] in
                self?.finish(
                    tag: tag,
                    result: Result(
                        tag: tag,
                        state: .unreachable,
                        delayMS: nil,
                        error: "TIMEOUT",
                        testedAt: Int64(Date().timeIntervalSince1970)
                    )
                )
            }
            timer.resume()
            self.active[tag]?.timer = timer
        }
    }

    private func finish(tag: String, result: Result) {
        guard let run = active.removeValue(forKey: tag) else { return }
        run.timer?.cancel()
        ExtensionLogger.shared.log(
            "speed result \(tag): \(result.state.rawValue) delay=\(result.delayMS.map(String.init) ?? "-") error=\(result.error ?? "-")"
        )
        for completion in run.completions {
            completion(result)
        }
    }

    // MARK: - LibboxCommandClientHandler

    func connected() {
        stateQueue.async { self.isConnected = true }
    }

    func disconnected(_ message: String?) {
        stateQueue.async {
            self.isConnected = false
            self.client = nil
        }
    }

    func writeOutbounds(_ message: LibboxOutboundGroupItemIteratorProtocol?) {
        guard let iterator = message else { return }
        stateQueue.async { [weak self] in
            guard let self else { return }
            while iterator.hasNext() {
                guard let item = iterator.next() else { break }
                let tag = item.tag
                let time = item.urlTestTime
                let delay = item.urlTestDelay
                let previous = self.lastItems[tag]
                self.lastItems[tag] = (time, delay)
                if time > 0 || delay > 0 {
                    self.historySeen.insert(tag)
                }
                guard self.active[tag] != nil else { continue }
                if delay > 0 || (time > 0 && delay == 0) {
                    self.finish(
                        tag: tag,
                        result: Result(
                            tag: tag,
                            state: .ok,
                            delayMS: delay,
                            error: nil,
                            testedAt: Int64(Date().timeIntervalSince1970)
                        )
                    )
                } else if time == 0, delay == 0,
                          self.historySeen.contains(tag),
                          (previous?.time ?? 0) != 0 || (previous?.delay ?? 0) != 0
                {
                    // 有 history 的 tag 被清零：libbox 测试失败删除了记录。
                    self.finish(
                        tag: tag,
                        result: Result(
                            tag: tag,
                            state: .unreachable,
                            delayMS: nil,
                            error: "UNREACHABLE",
                            testedAt: Int64(Date().timeIntervalSince1970)
                        )
                    )
                }
            }
        }
    }

    func clearLogs() {}
    func initializeClashMode(_ modeList: LibboxStringIteratorProtocol?, currentMode: String?) {}
    func setDefaultLogLevel(_ level: Int32) {}
    func updateClashMode(_ newMode: String?) {}
    func write(_ events: LibboxConnectionEvents?) {}
    func writeGroups(_ message: LibboxOutboundGroupIteratorProtocol?) {}
    func writeLogs(_ messageList: LibboxLogIteratorProtocol?) {}
    func writeStatus(_ message: LibboxStatusMessage?) {}
}
