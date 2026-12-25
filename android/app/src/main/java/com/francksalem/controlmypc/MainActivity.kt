package com.francksalem.controlmypc

import android.os.Bundle
import android.os.SystemClock
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_WEAK
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import com.francksalem.controlmypc.ui.LockScreen
import com.francksalem.controlmypc.ui.Main
import com.francksalem.controlmypc.ui.Theme

class MainActivity : FragmentActivity() {
    private val hub get() = (application as App).hub
    private var unlocked by mutableStateOf(false)
    private var theme by mutableStateOf("auto")
    private var prompting = false
    private var leftAt = 0L

    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        enableEdgeToEdge()
        theme = hub.store.theme
        setContent {
            Theme(theme) {
                if (unlocked) Main(hub, theme, onTheme = { theme = it; hub.store.theme = it }, testCode = testCode())
                else LockScreen { unlock() }
            }
        }
    }

    /** Version d'essai uniquement : permet aux tests automatiques de fournir le code du PC. */
    private fun testCode() = if (BuildConfig.DEBUG) intent.getStringExtra("code") else null

    override fun onStart() {
        super.onStart()
        // Reverrouille après une minute d'absence.
        if (unlocked && hub.store.lock && SystemClock.elapsedRealtime() - leftAt > 60_000) unlocked = false
        if (!unlocked) unlock() else hub.foreground()
    }

    override fun onStop() {
        super.onStop()
        leftAt = SystemClock.elapsedRealtime()
        hub.background()
    }

    private fun open() {
        unlocked = true
        hub.foreground()
    }

    private fun unlock() {
        val auth = BIOMETRIC_WEAK or DEVICE_CREDENTIAL
        if (!hub.store.lock || BiometricManager.from(this).canAuthenticate(auth) != BiometricManager.BIOMETRIC_SUCCESS) return open()
        if (prompting) return
        prompting = true
        BiometricPrompt(this, ContextCompat.getMainExecutor(this), object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult) { prompting = false; open() }
            override fun onAuthenticationError(c: Int, m: CharSequence) { prompting = false }
        }).authenticate(
            BiometricPrompt.PromptInfo.Builder()
                .setTitle("Control My PC")
                .setSubtitle("Déverrouille pour accéder à tes PC")
                .setAllowedAuthenticators(auth)
                .build()
        )
    }
}
