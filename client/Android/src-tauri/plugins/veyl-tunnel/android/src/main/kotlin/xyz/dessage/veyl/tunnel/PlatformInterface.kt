package xyz.dessage.veyl.tunnel

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.util.Log
import io.nekohasekai.libbox.BridgeOptions
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.BridgeSession
import io.nekohasekai.libbox.ConnectionOwner
import io.nekohasekai.libbox.InterfaceUpdateListener
import io.nekohasekai.libbox.LocalDNSTransport
import io.nekohasekai.libbox.NeighborUpdateListener
import io.nekohasekai.libbox.NetworkInterfaceIterator
import io.nekohasekai.libbox.Notification as LibboxNotification
import io.nekohasekai.libbox.PlatformInterface
import io.nekohasekai.libbox.PlatformUser
import io.nekohasekai.libbox.ShellSession
import io.nekohasekai.libbox.StringIterator
import io.nekohasekai.libbox.TunOptions
import io.nekohasekai.libbox.WIFIState
import io.nekohasekai.libbox.NetworkInterface as LibboxNetworkInterface
import java.net.InetSocketAddress
import java.net.NetworkInterface

/**
 * libbox 的平台接口。A0-3b 只实现 VpnService 必需的部分：
 * TUN 建立、socket protect、底层接口监测、连接归属查询；其余能力显式关闭或抛 Unsupported。
 */
class VeylPlatformInterface(private val service: VeylVpnService) : PlatformInterface {
    companion object {
        private const val TAG = "VeylPlatform"
    }

    private var interfaceListener: InterfaceUpdateListener? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private val callbackThread by lazy { HandlerThread("veyl-netmon").apply { start() } }

    // ---------- 隧道必需 ----------

    override fun usePlatformAutoDetectInterfaceControl(): Boolean = true

    override fun autoDetectInterfaceControl(fd: Int) {
        val ok = runCatching { service.protect(fd) }.getOrDefault(false)
        if (ok) {
            Log.i(TAG, "protect(fd=$fd) ok")
        } else {
            Log.w(TAG, "protect(fd=$fd) failed")
        }
    }

    override fun openTun(options: TunOptions): Int = service.openTunFromLibbox(options)

    override fun findConnectionOwner(
        ipProtocol: Int,
        sourceAddress: String?,
        sourcePort: Int,
        destinationAddress: String?,
        destinationPort: Int,
    ): ConnectionOwner {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q ||
            sourceAddress == null || destinationAddress == null
        ) {
            error("veyl-tunnel: findConnectionOwner 不支持（API < 29 或地址为空）")
        }
        return try {
            val cm = service.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            val uid = cm.getConnectionOwnerUid(
                ipProtocol,
                InetSocketAddress(sourceAddress, sourcePort),
                InetSocketAddress(destinationAddress, destinationPort),
            )
            if (uid == Process.INVALID_UID) {
                error("veyl-tunnel: connection owner not found")
            }
            ConnectionOwner().apply {
                userId = uid
                val packages = service.packageManager.getPackagesForUid(uid)
                userName = packages?.firstOrNull() ?: ""
                setAndroidPackageNames(StringArray(packages?.toList() ?: emptyList()))
            }
        } catch (t: Throwable) {
            Log.w(TAG, "findConnectionOwner failed: ${t.message}")
            throw t
        }
    }

    // ---------- 底层网络监测 ----------

    override fun startDefaultInterfaceMonitor(listener: InterfaceUpdateListener?) {
        if (listener == null) return
        closeDefaultInterfaceMonitor(interfaceListener)
        interfaceListener = listener
        val cm = service.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        notifyDefaultInterface(cm, cm.activeNetwork, listener)

        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) =
                notifyDefaultInterface(cm, network, listener)

            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) =
                notifyDefaultInterface(cm, network, listener)

            override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) =
                notifyDefaultInterface(cm, network, listener)
        }
        val handler = Handler(callbackThread.looper)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                cm.registerBestMatchingNetworkCallback(defaultNetworkRequest(), callback, handler)
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                cm.registerDefaultNetworkCallback(callback, handler)
            } else {
                cm.registerDefaultNetworkCallback(callback)
            }
            networkCallback = callback
        } catch (t: Throwable) {
            Log.w(TAG, "register network callback failed: ${t.message}")
            networkCallback = null
        }
    }

    override fun closeDefaultInterfaceMonitor(listener: InterfaceUpdateListener?) {
        interfaceListener = null
        val callback = networkCallback ?: return
        networkCallback = null
        runCatching {
            val cm = service.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
            cm.unregisterNetworkCallback(callback)
        }.onFailure {
            Log.w(TAG, "unregister network callback failed: ${it.message}")
        }
    }

    private fun defaultNetworkRequest(): NetworkRequest =
        NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
            .build()

    private fun notifyDefaultInterface(
        cm: ConnectivityManager,
        network: Network?,
        listener: InterfaceUpdateListener,
    ) {
        if (network == null) {
            listener.updateDefaultInterface("", -1, false, false)
            return
        }
        val caps = cm.getNetworkCapabilities(network)
        // Android P 起默认回调可能返回我们自己的 tun，绝不能把 tun 当成底层出口。
        if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) {
            return
        }
        var name = ""
        var index = -1
        for (attempt in 0 until 10) {
            val candidate = cm.getLinkProperties(network)?.interfaceName
            if (!candidate.isNullOrEmpty()) {
                val ni = runCatching { NetworkInterface.getByName(candidate) }.getOrNull()
                if (ni != null) {
                    name = candidate
                    index = ni.index
                    break
                }
            }
            Thread.sleep(100)
        }
        if (name.isEmpty()) {
            // 拿不到接口名时保留上一次的默认接口，别发 -1 把它清空。
            Log.w(TAG, "default interface name unavailable, keep previous")
            return
        }
        val metered = caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)?.not() ?: false
        Log.i(TAG, "default interface: $name index=$index metered=$metered")
        listener.updateDefaultInterface(name, index, metered, false)
    }

    // ---------- A0 不提供的平台能力 ----------

    override fun underNetworkExtension(): Boolean = false

    override fun includeAllNetworks(): Boolean = false

    override fun usePlatformBridge(): Boolean = false

    override fun usePlatformShell(): Boolean = false

    override fun checkPlatformShell() {}

    override fun clearDNSCache() {}

    override fun localDNSTransport(): LocalDNSTransport? = null

    override fun readWIFIState(): WIFIState? = null

    override fun registerMyInterface(name: String?) {}

    override fun sendNotification(notification: LibboxNotification?) {}

    override fun cancelNotification(identifier: String?, typeID: Int) {}

    override fun tailscaleHostname(): String = "${Build.MANUFACTURER} ${Build.MODEL}"

    override fun lookupSFTPServer(): String = ""

    override fun readSystemSSHHostKey(): String =
        throw UnsupportedOperationException("veyl-tunnel: SSH host key 未实现")

    override fun lookupUser(username: String?): PlatformUser =
        throw UnsupportedOperationException("veyl-tunnel: lookupUser 未实现")

    override fun openShellSession(
        user: PlatformUser?,
        command: String?,
        environ: StringIterator?,
        term: String?,
        rows: Int,
        cols: Int,
    ): ShellSession = throw UnsupportedOperationException("veyl-tunnel: shell 未实现")

    override fun createBridge(options: BridgeOptions?): BridgeSession =
        throw UnsupportedOperationException("veyl-tunnel: bridge 未实现")

    override fun startNeighborMonitor(listener: NeighborUpdateListener?) {}

    override fun closeNeighborMonitor(listener: NeighborUpdateListener?) {}

    /**
     * libbox 在 `updateDefaultInterface` 里用 index 到这里的表里按 index 查找；
     * 空表会让 NetworkManager 一直认为「missing default interface」，出站全部失败。
     * 单个网卡构造失败只跳过它，整体失败返回空表，但不把异常抛回 native。
     */
    override fun getInterfaces(): NetworkInterfaceIterator {
        val interfaces = runCatching {
            NetworkInterface.getNetworkInterfaces()?.toList().orEmpty()
                .mapNotNull { ni ->
                    runCatching { ni.toLibboxInterface() }.getOrElse { t ->
                        Log.w(TAG, "skip interface ${ni.name}: ${t.message}")
                        null
                    }
                }
        }.getOrElse { t ->
            Log.w(TAG, "enumerate interfaces failed: ${t.message}")
            emptyList()
        }
        return object : NetworkInterfaceIterator {
            private val iterator = interfaces.iterator()

            override fun hasNext(): Boolean = iterator.hasNext()

            override fun next(): LibboxNetworkInterface {
                if (!iterator.hasNext()) {
                    throw NoSuchElementException("veyl-tunnel: no more interfaces")
                }
                return iterator.next()
            }
        }
    }

    private fun NetworkInterface.toLibboxInterface(): LibboxNetworkInterface {
        val addresses = interfaceAddresses.mapNotNull { address ->
            val host = address.address?.hostAddress?.substringBefore('%') ?: return@mapNotNull null
            "$host/${address.networkPrefixLength}"
        }
        var flags = 0
        if (isUp) flags = flags or 0x1 or 0x40 // IFF_UP | IFF_RUNNING
        if (interfaceAddresses.any { it.broadcast != null }) flags = flags or 0x2 // IFF_BROADCAST
        if (isLoopback) flags = flags or 0x8 // IFF_LOOPBACK
        if (isPointToPoint) flags = flags or 0x10 // IFF_POINTOPOINT
        if (supportsMulticast()) flags = flags or 0x1000 // IFF_MULTICAST
        val type = when {
            name.startsWith("wlan") || name.startsWith("ap") -> Libbox.InterfaceTypeWIFI
            name.startsWith("rmnet") || name.startsWith("ccmni") ||
                name.startsWith("pdp") -> Libbox.InterfaceTypeCellular
            name.startsWith("eth") -> Libbox.InterfaceTypeEthernet
            else -> Libbox.InterfaceTypeOther
        }
        return LibboxNetworkInterface().apply {
            index = this@toLibboxInterface.index
            setMTU(runCatching { this@toLibboxInterface.getMTU() }.getOrDefault(0))
            this.name = this@toLibboxInterface.name
            this.addresses = StringArray(addresses)
            this.flags = flags
            this.type = type
            metered = false
        }
    }

    private class StringArray(private val values: List<String>) : StringIterator {
        private val iterator = values.iterator()

        override fun hasNext(): Boolean = iterator.hasNext()

        override fun len(): Int = values.size

        override fun next(): String = iterator.next()
    }
}
