package com.francksalem.controlmypc.ui

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

/** Vue invisible qui reçoit la frappe du clavier du téléphone et la transmet au PC au fur et à mesure. */
class KeyboardView(ctx: Context) : View(ctx) {
    var onText: (String) -> Unit = {}
    var onKey: (Int) -> Unit = {}
    /** Mot en cours de composition, déjà tapé sur le PC. */
    private var composing = ""

    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor() = true

    fun show() {
        requestFocus()
        post { ctxImm().showSoftInput(this, 0) }
    }
    fun hide() { ctxImm().hideSoftInputFromWindow(windowToken, 0) }
    private fun ctxImm() = context.getSystemService(InputMethodManager::class.java)

    /** Remplace le mot en cours par [t] en ne corrigeant que la fin. */
    private fun replace(t: String) {
        val same = composing.commonPrefixWith(t)
        val del = composing.codePointCount(same.length, composing.length)
        repeat(del) { onKey(VK_BACK) }
        if (t.length > same.length) type(t.substring(same.length))
        composing = t
    }
    private fun type(t: String) {
        t.split('\n').forEachIndexed { i, s ->
            if (i > 0) onKey(VK_RETURN)
            if (s.isNotEmpty()) onText(s)
        }
    }

    override fun onCreateInputConnection(e: EditorInfo): InputConnection {
        // Champ « mot de passe visible » : pas de correction automatique ni d'apprentissage des mots tapés.
        e.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        e.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        composing = ""
        return object : BaseInputConnection(this, false) {
            override fun commitText(t: CharSequence, p: Int): Boolean { replace(t.toString()); composing = ""; return true }
            override fun setComposingText(t: CharSequence, p: Int): Boolean { replace(t.toString()); return true }
            override fun finishComposingText(): Boolean { composing = ""; return true }
            override fun deleteSurroundingText(b: Int, a: Int): Boolean {
                repeat(b) { onKey(VK_BACK) }
                repeat(a) { onKey(VK_DELETE) }
                return true
            }
            // Fait croire au clavier qu'il y a du texte avant : sinon certains n'envoient plus « Effacer ».
            override fun getTextBeforeCursor(n: Int, f: Int): CharSequence = " ".repeat(n.coerceIn(0, 16))
            override fun performEditorAction(a: Int): Boolean { onKey(VK_RETURN); return true }
            override fun sendKeyEvent(ev: KeyEvent): Boolean { if (ev.action == KeyEvent.ACTION_DOWN) hard(ev); return true }
        }
    }

    override fun onKeyDown(code: Int, ev: KeyEvent) = hard(ev) || super.onKeyDown(code, ev)

    /** Clavier physique (Bluetooth, USB) ou touches envoyées telles quelles. */
    private fun hard(ev: KeyEvent): Boolean {
        val vk = when (ev.keyCode) {
            KeyEvent.KEYCODE_DEL -> VK_BACK
            KeyEvent.KEYCODE_FORWARD_DEL -> VK_DELETE
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> VK_RETURN
            KeyEvent.KEYCODE_TAB -> 0x09
            KeyEvent.KEYCODE_ESCAPE -> 0x1B
            KeyEvent.KEYCODE_DPAD_LEFT -> 0x25
            KeyEvent.KEYCODE_DPAD_UP -> 0x26
            KeyEvent.KEYCODE_DPAD_RIGHT -> 0x27
            KeyEvent.KEYCODE_DPAD_DOWN -> 0x28
            KeyEvent.KEYCODE_MOVE_HOME -> 0x24
            KeyEvent.KEYCODE_MOVE_END -> 0x23
            KeyEvent.KEYCODE_PAGE_UP -> 0x21
            KeyEvent.KEYCODE_PAGE_DOWN -> 0x22
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> 0x70 + ev.keyCode - KeyEvent.KEYCODE_F1
            else -> 0
        }
        if (vk != 0) { onKey(vk); return true }
        val c = ev.unicodeChar
        if (c == 0 || c and android.view.KeyCharacterMap.COMBINING_ACCENT != 0) return false
        onText(String(Character.toChars(c)))
        return true
    }

    companion object {
        const val VK_BACK = 0x08
        const val VK_RETURN = 0x0D
        const val VK_DELETE = 0x2E
    }
}
