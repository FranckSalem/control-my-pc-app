package com.francksalem.controlmypc.net

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.IOException
import kotlin.coroutines.coroutineContext

/** Copies de fichiers entre le téléphone et un PC. */
class Transfer(private val ctx: Context, private val hub: Hub) {

    /** PC -> dossier Téléchargements/Control My PC du téléphone. */
    suspend fun download(pc: String, path: String, name: String, progress: (Float) -> Unit): Uri = withContext(Dispatchers.IO) {
        val s = Native.open(hub.conn(pc), JSONObject().put("op", "fs.get").put("path", path).toString().toByteArray())
        val cr = ctx.contentResolver
        var uri: Uri? = null
        try {
            val size = hub.reply(Native.recv(s)).getLong("size")
            uri = cr.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/Control My PC")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }) ?: throw IOException("Mémoire du téléphone indisponible")
            var done = 0L
            cr.openOutputStream(uri)!!.use { o ->
                while (true) {
                    coroutineContext.ensureActive()
                    val d = Native.recv(s) ?: throw IOException("Téléchargement interrompu")
                    if (d.isEmpty()) break
                    // Erreur signalée par le PC en cours de route.
                    if (done + d.size > size && d[0] == '{'.code.toByte()) hub.reply(d)
                    o.write(d)
                    done += d.size
                    progress(if (size > 0) (done.toFloat() / size).coerceAtMost(1f) else 1f)
                }
            }
            if (done < size) throw IOException("Téléchargement interrompu")
            cr.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            uri
        } catch (e: Throwable) {
            uri?.let { runCatching { cr.delete(it, null, null) } }
            throw e
        } finally {
            Native.closeStream(s)
        }
    }

    /** Téléphone -> dossier du PC. Renvoie le nom final. */
    suspend fun upload(pc: String, dir: String, src: Uri, progress: (Float) -> Unit): String = withContext(Dispatchers.IO) {
        val cr = ctx.contentResolver
        var name = "fichier"
        var size = -1L
        cr.query(src, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                c.getString(0)?.let { name = it }
                if (!c.isNull(1)) size = c.getLong(1)
            }
        }
        name = name.map { if (it in "/\\:*?\"<>|" || it.isISOControl()) '_' else it }.joinToString("")
        val s = Native.open(hub.conn(pc), JSONObject().put("op", "fs.put").put("path", dir).put("name", name).toString().toByteArray())
        try {
            hub.reply(Native.recv(s))
            val buf = ByteArray(128 * 1024)
            var done = 0L
            (cr.openInputStream(src) ?: throw IOException("Fichier illisible")).use { i ->
                while (true) {
                    coroutineContext.ensureActive()
                    val n = i.read(buf)
                    if (n < 0) break
                    if (n == 0) continue
                    Native.send(s, buf.copyOf(n))
                    done += n
                    if (size > 0) progress((done.toFloat() / size).coerceAtMost(1f))
                }
            }
            Native.send(s, ByteArray(0))
            hub.reply(Native.recv(s)).getString("name")
        } finally {
            Native.closeStream(s)
        }
    }
}
