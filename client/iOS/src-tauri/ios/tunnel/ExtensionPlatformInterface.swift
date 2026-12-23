import Foundation
import Libbox
import Network
import NetworkExtension

final class ExtensionPlatformInterface: NSObject, LibboxPlatformInterfaceProtocol {
    private weak var provider: PacketTunnelProvider?
    private var networkSettings: NEPacketTunnelNetworkSettings?
    private var pathMonitor: Network.NWPathMonitor?
    private var lastNetworkPath: String?

    init(_ provider: PacketTunnelProvider) {
        self.provider = provider
    }

    // MARK: - Tun

    func openTun(_ options: LibboxTunOptionsProtocol?, ret0_: UnsafeMutablePointer<Int32>?) throws {
        ExtensionLogger.shared.log("openTun entry")
        guard let options else {
            throw TunnelFailure(.serviceStartFailed, message: "libbox passed nil tun options").nsError
        }
        guard let ret0_ else {
            throw TunnelFailure(.serviceStartFailed, message: "libbox passed nil fd pointer").nsError
        }
        guard let provider else {
            throw TunnelFailure(.serviceStartFailed, message: "provider released").nsError
        }

        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
        settings.mtu = NSNumber(value: options.getMTU())

        var ipv4Addresses: [String] = []
        var ipv4Masks: [String] = []
        if let iterator = options.getInet4Address() {
            while iterator.hasNext() {
                guard let prefix = iterator.next() else { break }
                ipv4Addresses.append(prefix.address())
                ipv4Masks.append(prefix.mask())
            }
        }
        var ipv6Addresses: [String] = []
        var ipv6Prefixes: [NSNumber] = []
        if let iterator = options.getInet6Address() {
            while iterator.hasNext() {
                guard let prefix = iterator.next() else { break }
                ipv6Addresses.append(prefix.address())
                ipv6Prefixes.append(NSNumber(value: prefix.prefix()))
            }
        }

        var dnsSettings: NEDNSSettings?
        if options.getDNSMode()?.value != LibboxDNSModeDisabled,
           let iterator = try? options.getDNSServerAddress()
        {
            var servers: [String] = []
            while iterator.hasNext() {
                servers.append(iterator.next())
            }
            if !servers.isEmpty {
                dnsSettings = NEDNSSettings(servers: servers)
            }
        }

        if options.getAutoRoute() {
            if !ipv4Addresses.isEmpty {
                let ipv4Settings = NEIPv4Settings(addresses: ipv4Addresses, subnetMasks: ipv4Masks)
                var routes: [NEIPv4Route] = []
                if let iterator = options.getInet4RouteAddress() {
                    while iterator.hasNext() {
                        guard let prefix = iterator.next() else { break }
                        routes.append(NEIPv4Route(
                            destinationAddress: prefix.address(),
                            subnetMask: prefix.mask()
                        ))
                    }
                }
                if routes.isEmpty {
                    routes.append(NEIPv4Route.default())
                }
                var excluded: [NEIPv4Route] = []
                if let iterator = options.getInet4RouteExcludeAddress() {
                    while iterator.hasNext() {
                        guard let prefix = iterator.next() else { break }
                        excluded.append(NEIPv4Route(
                            destinationAddress: prefix.address(),
                            subnetMask: prefix.mask()
                        ))
                    }
                }
                ipv4Settings.includedRoutes = routes
                ipv4Settings.excludedRoutes = excluded
                settings.ipv4Settings = ipv4Settings
            }
            if !ipv6Addresses.isEmpty {
                let ipv6Settings = NEIPv6Settings(
                    addresses: ipv6Addresses,
                    networkPrefixLengths: ipv6Prefixes
                )
                var routes: [NEIPv6Route] = []
                if let iterator = options.getInet6RouteAddress() {
                    while iterator.hasNext() {
                        guard let prefix = iterator.next() else { break }
                        routes.append(NEIPv6Route(
                            destinationAddress: prefix.address(),
                            networkPrefixLength: NSNumber(value: prefix.prefix())
                        ))
                    }
                }
                if routes.isEmpty {
                    routes.append(NEIPv6Route.default())
                }
                var excluded: [NEIPv6Route] = []
                if let iterator = options.getInet6RouteExcludeAddress() {
                    while iterator.hasNext() {
                        guard let prefix = iterator.next() else { break }
                        excluded.append(NEIPv6Route(
                            destinationAddress: prefix.address(),
                            networkPrefixLength: NSNumber(value: prefix.prefix())
                        ))
                    }
                }
                ipv6Settings.includedRoutes = routes
                ipv6Settings.excludedRoutes = excluded
                settings.ipv6Settings = ipv6Settings
            }
            let hasDefaultRoute = settings.ipv4Settings?.includedRoutes?.contains {
                $0.destinationAddress == "0.0.0.0" && $0.destinationSubnetMask == "0.0.0.0"
            } ?? false
            if !hasDefaultRoute {
                dnsSettings?.matchDomains = [""]
                dnsSettings?.matchDomainsNoSearch = true
            }
        } else {
            if !ipv4Addresses.isEmpty {
                settings.ipv4Settings = NEIPv4Settings(
                    addresses: ipv4Addresses,
                    subnetMasks: ipv4Masks
                )
            }
            if !ipv6Addresses.isEmpty {
                settings.ipv6Settings = NEIPv6Settings(
                    addresses: ipv6Addresses,
                    networkPrefixLengths: ipv6Prefixes
                )
            }
        }
        settings.dnsSettings = dnsSettings

        networkSettings = settings

        let semaphore = DispatchSemaphore(value: 0)
        var applyError: Error?
        provider.setTunnelNetworkSettings(settings) { error in
            applyError = error
            semaphore.signal()
        }
        semaphore.wait()
        if let applyError {
            throw applyError
        }

        let fd = LibboxGetTunnelFileDescriptor()
        ExtensionLogger.shared.log("openTun: LibboxGetTunnelFileDescriptor=\(fd)")
        guard fd != -1 else {
            throw TunnelFailure(
                .missingTunFileDescriptor,
                message: "utun file descriptor not found"
            ).nsError
        }
        ret0_.pointee = fd
    }

    // MARK: - Platform hooks

    func underNetworkExtension() -> Bool { true }
    func includeAllNetworks() -> Bool { false }
    func usePlatformAutoDetectControl() -> Bool { false }
    func usePlatformBridge() -> Bool { false }
    func usePlatformShell() -> Bool { false }
    func autoDetectControl(_ fd: Int32) throws {}
    func clearDNSCache() {}

    func writeLog(_ message: String?) {
        guard let message else { return }
        // 不在 Go 回调线程上同步做日志格式化，避免与 libbox 的回调栈重入。
        let text = String(message)
        DispatchQueue.global(qos: .utility).async {
            ExtensionLogger.shared.log(text)
        }
    }

    func checkPlatformShell() throws {
        throw NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "sshd not supported"]
        )
    }

    func startDefaultInterfaceMonitor(_ listener: LibboxInterfaceUpdateListenerProtocol?) throws {
        guard let listener else { return }
        ExtensionLogger.shared.log("startDefaultInterfaceMonitor")
        let monitor = Network.NWPathMonitor()
        pathMonitor = monitor
        let firstUpdate = DispatchSemaphore(value: 0)
        monitor.pathUpdateHandler = { [weak self] path in
            self?.update(path: path, listener: listener)
            firstUpdate.signal()
            monitor.pathUpdateHandler = { [weak self] path in
                self?.update(path: path, listener: listener)
            }
        }
        monitor.start(queue: DispatchQueue(label: "org.dessage.veyl.ios.tunnel.path"))
        // 与官方 SFI 一致：等第一次回调完成后再返回，避免与 libbox 初始化并发。
        firstUpdate.wait()
        ExtensionLogger.shared.log("startDefaultInterfaceMonitor ready")
    }

    func closeDefaultInterfaceMonitor(_ listener: LibboxInterfaceUpdateListenerProtocol?) throws {
        pathMonitor?.cancel()
        pathMonitor = nil
        lastNetworkPath = nil
    }

    func getInterfaces() throws -> LibboxNetworkInterfaceIteratorProtocol {
        var interfaces: [LibboxNetworkInterface] = []
        if let path = pathMonitor?.currentPath, path.status != .unsatisfied {
            for item in path.availableInterfaces {
                let interface = LibboxNetworkInterface()
                interface.name = item.name
                interface.index = Int32(item.index)
                switch item.type {
                case .wifi:
                    interface.type = LibboxInterfaceTypeWIFI
                case .cellular:
                    interface.type = LibboxInterfaceTypeCellular
                case .wiredEthernet:
                    interface.type = LibboxInterfaceTypeEthernet
                default:
                    interface.type = LibboxInterfaceTypeOther
                }
                interfaces.append(interface)
            }
        }
        return InterfaceArray(interfaces)
    }

    func registerMyInterface(_ name: String?) {}
    func startNeighborMonitor(_ listener: LibboxNeighborUpdateListenerProtocol?) throws {}
    func closeNeighborMonitor(_ listener: LibboxNeighborUpdateListenerProtocol?) throws {}
    func readWIFIState() -> LibboxWIFIState? { nil }
    func localDNSTransport() -> (any LibboxLocalDNSTransportProtocol)? { nil }
    func tailscaleHostname() -> String { "" }

    func send(_ notification: LibboxNotification?) throws {}

    func cancelNotification(_ identifier: String?, typeID: Int32) throws {}

    func findConnectionOwner(
        _ ipProtocol: Int32,
        sourceAddress: String?,
        sourcePort: Int32,
        destinationAddress: String?,
        destinationPort: Int32
    ) throws -> LibboxConnectionOwner {
        throw NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "findConnectionOwner not supported"]
        )
    }

    func readSystemSSHHostKey(_ error: NSErrorPointer) -> String {
        error?.pointee = NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "ssh not supported"]
        )
        return ""
    }

    func lookupUser(_ username: String?) throws -> LibboxPlatformUser {
        throw NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "lookupUser not supported"]
        )
    }

    func lookupSFTPServer(_ error: NSErrorPointer) -> String {
        error?.pointee = NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "sftp not supported"]
        )
        return ""
    }

    func openShellSession(
        _ user: LibboxPlatformUser?,
        command: String?,
        environ: LibboxStringIteratorProtocol?,
        term: String?,
        rows: Int32,
        cols: Int32
    ) throws -> LibboxShellSessionProtocol {
        throw NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "shell not supported"]
        )
    }

    func createBridge(_ options: LibboxBridgeOptions?) throws -> LibboxBridgeSessionProtocol {
        throw NSError(
            domain: SharedConstants.errorDomain,
            code: -1,
            userInfo: [NSLocalizedDescriptionKey: "bridge not supported"]
        )
    }

    // MARK: - Helpers

    private func update(path: Network.NWPath, listener: LibboxInterfaceUpdateListenerProtocol) {
        let description = describe(path)
        ExtensionLogger.shared.log("path update: \(description)")
        listener.updateNetworkPath(description)
        ExtensionLogger.shared.log("updateNetworkPath done")
        if description == lastNetworkPath {
            return
        }
        lastNetworkPath = description
        guard path.status != .unsatisfied, let defaultInterface = path.availableInterfaces.first else {
            ExtensionLogger.shared.log("updateDefaultInterface: unsatisfied -> empty")
            listener.updateDefaultInterface("", interfaceIndex: -1, isExpensive: false, isConstrained: false)
            ExtensionLogger.shared.log("updateDefaultInterface done (empty)")
            return
        }
        ExtensionLogger.shared.log("updateDefaultInterface: \(defaultInterface.name)#\(defaultInterface.index)")
        listener.updateDefaultInterface(
            defaultInterface.name,
            interfaceIndex: Int32(defaultInterface.index),
            isExpensive: path.isExpensive,
            isConstrained: path.isConstrained
        )
        ExtensionLogger.shared.log("updateDefaultInterface done")
    }

    private func describe(_ path: Network.NWPath) -> String {
        var components: [String] = []
        switch path.status {
        case .satisfied: components.append("satisfied")
        case .unsatisfied: components.append("unsatisfied")
        case .requiresConnection: components.append("requiresConnection")
        @unknown default: components.append("unknown")
        }
        components.append("interfaces=" + path.availableInterfaces.map { "\($0.name)#\($0.index)" }.joined(separator: ","))
        if path.isExpensive { components.append("expensive") }
        if path.isConstrained { components.append("constrained") }
        return components.joined(separator: " ")
    }

    private final class InterfaceArray: NSObject, LibboxNetworkInterfaceIteratorProtocol {
        private var iterator: IndexingIterator<[LibboxNetworkInterface]>
        private var current: LibboxNetworkInterface?

        init(_ values: [LibboxNetworkInterface]) {
            iterator = values.makeIterator()
        }

        func hasNext() -> Bool {
            current = iterator.next()
            return current != nil
        }

        func next() -> LibboxNetworkInterface? {
            current
        }
    }
}
