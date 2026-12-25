package com.francksalem.controlmypc.net

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.Build
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.IOException
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress

sealed interface Link {
    data object Idle : Link
    data object Connecting : Link
    /** [direct] : liaison directe ; sinon elle passe par un relais (toujours chiffrée). */
    data class Online(val conn: Int, val direct: Boolean = false, val ms: Int = 0) : Link
    data class Off(val why: String) : Link
}

/** Garde une connexion ouverte avec chaque PC enregistré, pour passer de l'un à l'autre sans attendre. */
class Hub(private val ctx: Context) {
    val store = Store(ctx)
    val pcs = MutableStateFlow(store.pcs())
    val links = MutableStateFlow<Map<String, Link>>(emptyMap())

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val locks = HashMap<String, Mutex>()
    private val startLock = Mutex()
    private var started = false
    private var loop: Job? = null
    private var stopper: Job? = null

    init {
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        cm.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(n: Network) = changed()
            override fun onLinkPropertiesChanged(n: Network, l: LinkProperties) = changed()
            private fun changed() { if (started) Native.networkChanged() }
        })
    }

    private suspend fun ensureStarted() = startLock.withLock {
        if (!started) {
            Native.init(ctx)
            Native.start(store.key(), store.relay)
            started = true
        }
    }

    /** Après un changement de relais. */
    fun restart() = scope.launch {
        startLock.withLock { started = false }
        links.value = emptyMap()
        runCatching { ensureStarted() }.onFailure { Log.w("cmpc", "réseau", it) }
        pcs.value.forEach { launch { connect(it.id) } }
    }

    fun foreground() {
        stopper?.cancel()
        if (loop?.isActive == true) return
        loop = scope.launch {
            val nextTry = HashMap<String, Long>()
            while (isActive) {
                for (pc in pcs.value) {
                    when (val l = links.value[pc.id] ?: Link.Idle) {
                        is Link.Online -> {
                            val p = Native.path(l.conn)
                            if (p.isEmpty()) {
                                val why = Native.closeReason(l.conn)
                                Native.close(l.conn)
                                set(pc.id, Link.Off(why))
                                nextTry[pc.id] = 0
                            } else {
                                val (d, ms) = p.split('/')
                                set(pc.id, l.copy(direct = d == "1", ms = ms.toInt()))
                            }
                        }
                        Link.Connecting -> {}
                        else -> if (System.currentTimeMillis() >= (nextTry[pc.id] ?: 0)) {
                            nextTry[pc.id] = System.currentTimeMillis() + 30_000
                            launch { connect(pc.id) }
                        }
                    }
                }
                delay(2000)
            }
        }
    }

    /** En arrière-plan, on garde les liaisons deux minutes puis on coupe, pour la batterie et la sécurité. */
    fun background() {
        stopper?.cancel()
        stopper = scope.launch {
            delay(120_000)
            loop?.cancel()
            links.value.values.forEach { if (it is Link.Online) Native.close(it.conn) }
            links.value = emptyMap()
        }
    }

    private fun set(id: String, l: Link) = links.update { it + (id to l) }

    fun retry(id: String) = scope.launch { connect(id) }

    private suspend fun connect(id: String): Link {
        val m = synchronized(locks) { locks.getOrPut(id) { Mutex() } }
        return m.withLock {
            (links.value[id] as? Link.Online)?.takeIf { Native.path(it.conn).isNotEmpty() }?.let { return@withLock it }
            val pc = pcs.value.find { it.id == id } ?: return@withLock Link.Idle
            set(id, Link.Connecting)
            val l = try {
                ensureStarted()
                val c = Native.connect(id, pc.addrs, 15_000)
                try {
                    learn(ask(c, JSONObject().put("op", "info")))
                    Link.Online(c)
                } catch (e: IOException) {
                    delay(400) // laisse arriver la raison donnée par le PC
                    val why = Native.closeReason(c)
                    Native.close(c)
                    Link.Off(if (Native.path(c).isEmpty() && why != "non connecté") why else e.message ?: "")
                }
            } catch (e: IOException) {
                Link.Off(e.message ?: "PC injoignable")
            }
            if (pcs.value.none { it.id == id }) {
                (l as? Link.Online)?.let { Native.close(it.conn) }
                links.update { it - id }
                return@withLock Link.Idle
            }
            set(id, l)
            l
        }
    }

    /** Retient les nouvelles adresses du PC pour s'y connecter en Wi-Fi local même sans internet. */
    private fun learn(o: JSONObject) {
        val n = Pc.from(o)
        pcs.update { l -> l.map { if (it.id == n.id) n.copy(name = it.name, addrs = n.addrs.ifEmpty { it.addrs }) else it } }
        store.savePcs(pcs.value)
    }

    /** Ajoute un PC avec le contenu de son QR code. */
    suspend fun pair(code: String): Pc = withContext(Dispatchers.IO) {
        val (id, secret, addrs) = Native.parseCode(code).split('/')
        ensureStarted()
        val c = Native.connect(id, addrs, 25_000)
        val r = ask(c, JSONObject().put("op", "pair").put("secret", secret).put("name", phoneName()))
        val pc = Pc.from(r).let { if (it.addrs.isEmpty()) it.copy(addrs = addrs) else it }
        pcs.update { l -> l.filter { it.id != pc.id } + pc }
        store.savePcs(pcs.value)
        (links.value[pc.id] as? Link.Online)?.let { Native.close(it.conn) }
        set(pc.id, Link.Online(c))
        pc
    }

    fun phoneName(): String {
        val m = Build.MODEL ?: "Android"
        val b = Build.MANUFACTURER?.replaceFirstChar { it.uppercase() } ?: ""
        return if (m.startsWith(b, true)) m else "$b $m"
    }

    fun rename(id: String, name: String) {
        pcs.update { l -> l.map { if (it.id == id) it.copy(name = name) else it } }
        store.savePcs(pcs.value)
    }

    fun forget(id: String) {
        pcs.update { l -> l.filter { it.id != id } }
        store.savePcs(pcs.value)
        (links.value[id] as? Link.Online)?.let { Native.close(it.conn) }
        links.update { it - id }
    }

    suspend fun conn(id: String): Int = withContext(Dispatchers.IO) {
        when (val l = connect(id)) {
            is Link.Online -> l.conn
            is Link.Off -> throw IOException(l.why)
            else -> throw IOException("PC injoignable")
        }
    }

    /** Une demande, une réponse. */
    suspend fun ask(id: String, op: String, vararg args: Pair<String, Any>): JSONObject = withContext(Dispatchers.IO) {
        ask(conn(id), JSONObject().put("op", op).apply { args.forEach { (k, v) -> put(k, v) } })
    }

    private fun ask(c: Int, o: JSONObject): JSONObject {
        val s = Native.open(c, o.toString().toByteArray())
        try {
            return reply(Native.recv(s))
        } finally {
            Native.closeStream(s)
        }
    }

    fun reply(b: ByteArray?): JSONObject {
        val r = JSONObject(String(b ?: throw IOException("Connexion perdue")))
        if (!r.optBoolean("ok")) throw IOException(r.optString("error", "Refusé par le PC"))
        return r
    }

    /** Réveille un PC éteint : depuis ce Wi-Fi, et par les autres PC déjà connectés. */
    suspend fun wake(pc: Pc): Int = withContext(Dispatchers.IO) {
        var helpers = 0
        for (mac in pc.macs) {
            runCatching {
                val m = mac.split(':').map { it.toInt(16).toByte() }.toByteArray()
                val d = ByteArray(6) { -1 } + (1..16).flatMap { m.toList() }.toByteArray()
                DatagramSocket().use { s ->
                    s.broadcast = true
                    repeat(3) { s.send(DatagramPacket(d, d.size, InetAddress.getByName("255.255.255.255"), 9)) }
                }
            }
            for ((id, l) in links.value) if (id != pc.id && l is Link.Online) {
                runCatching { ask(l.conn, JSONObject().put("op", "wake").put("mac", mac)); helpers++ }
            }
        }
        helpers
    }
}
