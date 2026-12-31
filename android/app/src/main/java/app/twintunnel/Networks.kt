package app.twintunnel

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address

/**
 * Keeps every kind of network the phone has up at the same time (normally Android drops mobile
 * data as soon as Wi-Fi connects) and tells the engine about them. Each one keeps a stable name,
 * because a network in TwinTunnel refers to it by name: "Wi-Fi", "Mobile data", "Ethernet".
 */
class Networks(context: Context) {
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val kinds = listOf(
        Triple("Wi-Fi", "wifi", NetworkCapabilities.TRANSPORT_WIFI),
        Triple("Mobile data", "phone", NetworkCapabilities.TRANSPORT_CELLULAR),
        Triple("Ethernet", "ethernet", NetworkCapabilities.TRANSPORT_ETHERNET),
    )
    private val up = linkedMapOf<String, Pair<Network, LinkProperties?>>()
    private val callbacks = mutableListOf<ConnectivityManager.NetworkCallback>()

    fun start() {
        for ((name, _, transport) in kinds) {
            val req = NetworkRequest.Builder()
                .addTransportType(transport)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                // a VPN (ours in whole-phone mode included) is never one of these
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build()
            val cb = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = put(name, network, cm.getLinkProperties(network))
                override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) = put(name, network, lp)
                override fun onLost(network: Network) = drop(name, network)
                override fun onUnavailable() = drop(name, null)
            }
            // requestNetwork, not registerNetworkCallback: it asks Android to keep this one up.
            runCatching { cm.requestNetwork(req, cb) }.onSuccess { callbacks += cb }
        }
    }

    fun stop() {
        callbacks.forEach { runCatching { cm.unregisterNetworkCallback(it) } }
        callbacks.clear()
        synchronized(up) { up.clear() }
        push()
    }

    private fun put(name: String, n: Network, lp: LinkProperties?) {
        synchronized(up) { up[name] = n to lp }
        push()
    }

    private fun drop(name: String, n: Network?) {
        synchronized(up) { if (n == null || up[name]?.first == n) up.remove(name) }
        push()
    }

    private fun push() {
        val arr = JSONArray()
        synchronized(up) {
            for ((name, v) in up) {
                val (n, lp) = v
                val kind = kinds.first { it.first == name }.second
                val ip = lp?.linkAddresses?.map { it.address }?.firstOrNull { it is Inet4Address }?.hostAddress
                arr.put(
                    JSONObject().put("name", name).put("kind", kind).put("handle", n.networkHandle)
                        .put("ipv4", ip ?: JSONObject.NULL).put("iface", lp?.interfaceName ?: "")
                )
            }
        }
        Native.setNetworks(arr.toString())
    }
}
