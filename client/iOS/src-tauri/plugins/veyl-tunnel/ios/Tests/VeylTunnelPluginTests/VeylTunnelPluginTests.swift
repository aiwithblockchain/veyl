import XCTest
@testable import tauri_plugin_veyl_tunnel

final class VeylTunnelPluginTests: XCTestCase {
    func testUpdatedAtHasMilliseconds() {
        let value = VeylTunnelPlugin.isoNow()
        XCTAssertTrue(VeylTunnelPlugin.isValidUpdatedAt(value), value)
        XCTAssertTrue(value.hasSuffix("Z"))
        XCTAssertTrue(value.contains("."))
    }

    func testUpdatedAtAcceptsBothPrecisions() {
        XCTAssertTrue(VeylTunnelPlugin.isValidUpdatedAt("2026-12-03T04:11:42Z"))
        XCTAssertTrue(VeylTunnelPlugin.isValidUpdatedAt("2026-12-03T04:11:42.123Z"))
    }

    func testUpdatedAtRejectsNonISO() {
        XCTAssertFalse(VeylTunnelPlugin.isValidUpdatedAt("2026-12-03 04:11:42"))
        XCTAssertFalse(VeylTunnelPlugin.isValidUpdatedAt("2026-12-03T04:11:42+08:00"))
    }
}
