package com.francksalem.controlmypc.net

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import android.view.Surface
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicLong

data class PcCursor(val x: Float = 0.5f, val y: Float = 0.5f, val shape: Int = 0, val visible: Boolean = false)

/** Écran distant : reçoit l'image, l'affiche, et envoie souris et clavier. */
class Remote(private val hub: Hub, val pc: String, quality: String) {
    val size = MutableStateFlow<Pair<Int, Int>?>(null)
    val cursor = MutableStateFlow(PcCursor())
    val error = MutableStateFlow<String?>(null)
    val ready = MutableStateFlow(false)

    @Volatile var monitor = 0; private set
    @Volatile private var quality = quality
    @Volatile private var surface: Surface? = null
    @Volatile private var video = 0
    @Volatile private var closed = false
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val out = LinkedBlockingQueue<ByteArray>(2000)
    private val lastLocalMove = AtomicLong(0)
    private var decoder: Decoder? = null

    init {
        scope.launch { videoLoop() }
        scope.launch { inputLoop() }
    }

    private suspend fun videoLoop() {
        while (scope.isActive && !closed) {
            try {
                val s = Native.open(hub.conn(pc), JSONObject().put("op", "video").put("monitor", monitor).put("quality", quality).toString().toByteArray())
                video = s
                if (closed) { Native.closeStream(s); return }
                error.value = null
                while (true) {
                    val f = Native.recv(s) ?: throw IOException("L'image s'est arrêtée")
                    when (f[0].toInt()) {
                        1 -> frame(s, f)
                        2 -> {
                            val c = PcCursor(u16(f, 1) / 65535f, u16(f, 3) / 65535f, f[5].toInt(), f[6].toInt() != 0)
                            // Pendant qu'on déplace la souris d'ici, la position locale fait foi : aucun retard visible.
                            val mine = System.nanoTime() - lastLocalMove.get() < 350_000_000
                            cursor.value = if (mine) cursor.value.copy(shape = c.shape, visible = true) else c
                        }
                        '{'.code -> hub.reply(f)
                    }
                }
            } catch (e: IOException) {
                if (closed) return
                error.value = e.message
                ready.value = false
                Native.closeStream(video)
                delay(1500)
            }
        }
    }

    private fun frame(s: Int, f: ByteArray) {
        val key = f[1].toInt() != 0
        val w = u16(f, 6)
        val h = u16(f, 8)
        val shown = synchronized(this) {
            val sf = surface
            if (sf == null) false else {
                var d = decoder
                if (d == null || d.w != w || d.h != h || d.broken) {
                    d?.release()
                    d = null
                    decoder = null
                    if (key) d = runCatching { Decoder(w, h, sf) }.onFailure { Log.e("cmpc", "décodeur", it) }.getOrNull()
                    decoder = d
                }
                d != null && d.feed(f, 10, key)
            }
        }
        Native.send(s, byteArrayOf(0, f[2], f[3], f[4], f[5]))
        if (shown) {
            size.value = w to h
            ready.value = true
        } else if (surface != null && !key) askKey(s)
    }

    private var lastKeyAsk = 0L
    private fun askKey(s: Int) {
        val now = System.currentTimeMillis()
        if (now - lastKeyAsk > 500) {
            lastKeyAsk = now
            Native.send(s, """{"key":true}""".toByteArray())
        }
    }

    fun setSurface(sf: Surface?) {
        synchronized(this) {
            decoder?.release()
            decoder = null
            surface = sf
        }
        if (sf != null) control("""{"key":true}""")
    }

    private fun control(json: String) = scope.launch { runCatching { if (video != 0) Native.send(video, json.toByteArray()) } }

    fun setQuality(q: String) { quality = q; control(JSONObject().put("quality", q).toString()) }
    fun setMonitor(m: Int) { monitor = m; control(JSONObject().put("monitor", m).toString()) }

    // ---- souris et clavier

    private suspend fun inputLoop() {
        while (scope.isActive && !closed) {
            try {
                val s = Native.open(hub.conn(pc), """{"op":"input"}""".toByteArray())
                try {
                    hub.reply(Native.recv(s))
                    out.clear()
                    while (!closed) {
                        var m = out.poll(500, java.util.concurrent.TimeUnit.MILLISECONDS) ?: continue
                        if (m.isEmpty()) return
                        // Regroupe les déplacements en attente : seul le dernier compte.
                        while (m[0] == 1.toByte() && out.peek()?.firstOrNull() == 1.toByte()) m = out.poll()!!
                        Native.send(s, m)
                    }
                } finally {
                    Native.closeStream(s)
                }
            } catch (e: IOException) {
                delay(1500)
            }
        }
    }

    private fun post(m: ByteArray) { out.offer(m) }

    fun moveTo(x: Float, y: Float) {
        val cx = x.coerceIn(0f, 1f)
        val cy = y.coerceIn(0f, 1f)
        lastLocalMove.set(System.nanoTime())
        cursor.value = cursor.value.copy(x = cx, y = cy, visible = true)
        val ix = (cx * 65535).toInt()
        val iy = (cy * 65535).toInt()
        post(byteArrayOf(1, monitor.toByte(), (ix shr 8).toByte(), ix.toByte(), (iy shr 8).toByte(), iy.toByte()))
    }
    fun button(b: Int, down: Boolean) = post(byteArrayOf(3, b.toByte(), if (down) 1 else 0))
    fun click(b: Int = 0) { button(b, true); button(b, false) }
    fun wheel(dx: Int, dy: Int) {
        if (dx != 0 || dy != 0) post(byteArrayOf(4, (dx shr 8).toByte(), dx.toByte(), (dy shr 8).toByte(), dy.toByte()))
    }
    fun key(vk: Int, down: Boolean) = post(byteArrayOf(5, (vk shr 8).toByte(), vk.toByte(), if (down) 1 else 0))
    fun tap(vararg vks: Int) {
        vks.forEach { key(it, true) }
        vks.reversed().forEach { key(it, false) }
    }
    fun text(t: String) { if (t.isNotEmpty()) post(byteArrayOf(6) + t.toByteArray()) }

    fun close() {
        closed = true
        out.offer(ByteArray(0))
        val v = video
        scope.launch(Dispatchers.IO) { Native.closeStream(v) }.invokeOnCompletion { scope.cancel() }
        setSurface(null)
    }

    private fun u16(b: ByteArray, i: Int) = ((b[i].toInt() and 255) shl 8) or (b[i + 1].toInt() and 255)
}

/** Décodage H.264 par la puce vidéo du téléphone. */
private class Decoder(val w: Int, val h: Int, surface: Surface) {
    private val codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
    @Volatile var broken = false; private set
    @Volatile private var running = true
    private val drain: Thread

    init {
        val f = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h).apply {
            setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 4 * 1024 * 1024)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            if (Build.VERSION.SDK_INT >= 30 && codec.codecInfo.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                    .isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
            ) setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        }
        try {
            codec.configure(f, surface, null, 0)
            codec.start()
        } catch (e: Exception) {
            codec.release()
            throw e
        }
        drain = Thread({
            val info = MediaCodec.BufferInfo()
            try {
                while (running) {
                    val i = codec.dequeueOutputBuffer(info, 20_000)
                    if (i >= 0) codec.releaseOutputBuffer(i, true)
                }
            } catch (e: IllegalStateException) {
                broken = true
            }
        }, "cmpc-video").apply { start() }
    }

    fun feed(d: ByteArray, off: Int, key: Boolean): Boolean {
        try {
            val i = codec.dequeueInputBuffer(250_000)
            if (i < 0) { broken = true; return false }
            val b: ByteBuffer = codec.getInputBuffer(i) ?: return false
            b.clear()
            b.put(d, off, d.size - off)
            codec.queueInputBuffer(i, 0, d.size - off, System.nanoTime() / 1000, if (key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
            return true
        } catch (e: Exception) {
            broken = true
            return false
        }
    }

    fun release() {
        running = false
        runCatching { drain.join(300) }
        runCatching { codec.stop() }
        codec.release()
    }
}
