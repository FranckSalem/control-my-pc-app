package com.francksalem.controlmypc.net

import android.content.Context
import java.io.IOException

/** Bibliothèque réseau (Rust) : connexions chiffrées de bout en bout entre ce téléphone et les PC. */
object Native {
    init { System.loadLibrary("cmpc") }

    external fun init(ctx: Context)
    external fun newKey(): ByteArray
    @Throws(IOException::class) external fun start(key: ByteArray, relay: String): String
    @Throws(IOException::class) external fun parseCode(code: String): String
    @Throws(IOException::class) external fun connect(id: String, addrs: String, timeoutMs: Long): Int
    @Throws(IOException::class) external fun open(conn: Int, first: ByteArray): Int
    @Throws(IOException::class) external fun send(stream: Int, data: ByteArray)
    @Throws(IOException::class) external fun recv(stream: Int): ByteArray?
    external fun closeStream(stream: Int)
    external fun close(conn: Int)
    external fun networkChanged()
    external fun path(conn: Int): String
    external fun closeReason(conn: Int): String
}
