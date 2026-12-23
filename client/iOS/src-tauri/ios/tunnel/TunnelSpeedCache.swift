import Foundation

// 扩展内自动测速结果：每有一条结果就原子落盘 `veyl/speeds.json`，
// 主 App 读取同一文件后经 speedChannel 转发。扩展不能直接向 Tauri Channel 推送。
final class TunnelSpeedCache {
    private let queue = DispatchQueue(label: "org.dessage.veyl.ios.speed-cache")
    private let url: URL?
    private let profileID: String
    private let order: [String]
    private var results: [String: TunnelSpeedTester.Result] = [:]
    private let formatter: ISO8601DateFormatter

    init(profileID: String, tags: [String]) {
        self.profileID = profileID
        order = tags
        url = TunnelStorage.url(forRelativePath: SharedConstants.speedsRelativePath)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        self.formatter = formatter
        queue.sync { writeLocked() }
    }

    func record(_ result: TunnelSpeedTester.Result) {
        queue.sync {
            results[result.tag] = result
            writeLocked()
        }
    }

    func snapshot() -> [String: Any] {
        queue.sync { payloadLocked() }
    }

    private func payloadLocked() -> [String: Any] {
        var items: [[String: Any]] = []
        for tag in order {
            guard let result = results[tag] else { continue }
            var item: [String: Any] = [
                "tag": tag,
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
            items.append(item)
        }
        return [
            "schemaVersion": 1,
            "profileId": profileID,
            "updatedAt": formatter.string(from: Date()),
            "results": items,
        ]
    }

    private func writeLocked() {
        guard let url,
              let data = try? JSONSerialization.data(withJSONObject: payloadLocked(), options: [.sortedKeys])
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
