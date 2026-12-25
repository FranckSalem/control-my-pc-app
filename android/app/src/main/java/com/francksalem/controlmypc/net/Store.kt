package com.francksalem.controlmypc.net

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class Pc(
    val id: String,
    val name: String,
    val addrs: String,
    val os: String = "",
    val macs: List<String> = emptyList(),
) {
    fun json(): JSONObject = JSONObject().put("id", id).put("name", name).put("addrs", addrs).put("os", os).put("macs", JSONArray(macs))

    companion object {
        fun from(o: JSONObject) = Pc(
            o.getString("id"), o.optString("name", "PC"), o.optString("addrs"), o.optString("os"),
            o.optJSONArray("macs")?.let { a -> List(a.length()) { a.getString(it) } } ?: emptyList(),
        )
    }
}

/** Réglages et liste des PC. La clé du téléphone est chiffrée par la puce de sécurité d'Android. */
class Store(ctx: Context) {
    private val p = ctx.getSharedPreferences("cmpc", Context.MODE_PRIVATE)

    fun pcs(): List<Pc> = runCatching {
        JSONArray(p.getString("pcs", "[]")).let { a -> List(a.length()) { Pc.from(a.getJSONObject(it)) } }
    }.getOrDefault(emptyList())

    fun savePcs(l: List<Pc>) = p.edit().putString("pcs", JSONArray().apply { l.forEach { put(it.json()) } }.toString()).apply()

    var lock by Pref("lock", true)
    var quality by Pref("quality", "auto")
    var speed by Pref("speed", 1.0f)
    var touchMode by Pref("touch", false)
    var landscape by Pref("landscape", true)
    var theme by Pref("theme", "auto")
    var relay by Pref("relay", "")
    var hints by Pref("hints", true)

    private inner class Pref<T : Any>(val k: String, val d: T) {
        @Suppress("UNCHECKED_CAST")
        operator fun getValue(o: Any?, q: kotlin.reflect.KProperty<*>): T = when (d) {
            is Boolean -> p.getBoolean(k, d)
            is Float -> p.getFloat(k, d)
            else -> p.getString(k, d as String)
        } as T
        operator fun setValue(o: Any?, q: kotlin.reflect.KProperty<*>, v: T) {
            p.edit().apply {
                when (v) {
                    is Boolean -> putBoolean(k, v)
                    is Float -> putFloat(k, v)
                    else -> putString(k, v as String)
                }
            }.apply()
        }
    }

    private fun wrap(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey("cmpc", null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(
                KeyGenParameterSpec.Builder("cmpc", KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256).build()
            )
            generateKey()
        }
    }

    /** Clé d'identité du téléphone, créée au premier lancement. */
    fun key(): ByteArray {
        p.getString("key", null)?.let { s ->
            runCatching {
                val b = Base64.decode(s, Base64.NO_WRAP)
                return Cipher.getInstance("AES/GCM/NoPadding").run {
                    init(Cipher.DECRYPT_MODE, wrap(), GCMParameterSpec(128, b, 0, 12))
                    doFinal(b, 12, b.size - 12)
                }
            }
        }
        val k = Native.newKey()
        val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, wrap()) }
        p.edit().putString("key", Base64.encodeToString(c.iv + c.doFinal(k), Base64.NO_WRAP)).commit()
        return k
    }
}
