package com.francksalem.controlmypc.ui

import android.app.Activity
import android.content.pm.ActivityInfo
import android.graphics.SurfaceTexture
import android.view.HapticFeedbackConstants
import android.view.Surface
import android.view.TextureView
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.francksalem.controlmypc.net.Hub
import com.francksalem.controlmypc.net.Link
import com.francksalem.controlmypc.net.Pc
import com.francksalem.controlmypc.net.Remote
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

private const val CTRL = 0x11
private const val ALT = 0x12
private const val SHIFT = 0x10
private const val WIN = 0x5B

/** Position de l'image dans la vue : cadrage, zoom et décalage. */
private class Viewport {
    var view by mutableStateOf(Size.Zero)
    var image by mutableStateOf(Size(16f, 9f))
    var zoom by mutableFloatStateOf(1f)
    var center by mutableStateOf(Offset(0.5f, 0.5f)) // point de l'écran du PC placé au centre

    /** Clavier ouvert en paysage : on remplit la largeur et la vue suit la souris, sinon l'image serait minuscule. */
    val strip get() = view.height > 0 && view.height < view.width * 0.42f
    val fit get() = when {
        view.width <= 0 || image.width <= 0 -> 1f
        strip -> view.width / image.width
        else -> minOf(view.width / image.width, view.height / image.height)
    }
    val w get() = image.width * fit * zoom
    val h get() = image.height * fit * zoom
    val left get() = view.width / 2 - center.x * w
    val top get() = view.height / 2 - center.y * h

    fun toView(x: Float, y: Float) = Offset(left + x * w, top + y * h)
    fun toPc(p: Offset) = Offset((p.x - left) / w, (p.y - top) / h)

    /** Garde l'image collée aux bords, ou centrée si elle est plus petite que la vue. */
    fun clamp() {
        fun c(v: Float, img: Float, vw: Float) = if (img <= vw) 0.5f else v.coerceIn(vw / 2 / img, 1 - vw / 2 / img)
        center = Offset(c(center.x, w, view.width), c(center.y, h, view.height))
    }
    fun zoomBy(f: Float, around: Offset) {
        val p = toPc(around)
        zoom = (zoom * f).coerceIn(1f, 6f)
        val q = toView(p.x, p.y)
        center += Offset((q.x - around.x) / w, (q.y - around.y) / h)
        clamp()
    }
    /** Fait défiler la vue pour que la souris reste visible, avec une marge. */
    fun follow(x: Float, y: Float) {
        val p = toView(x, y)
        val m = minOf(view.width, view.height) * 0.18f
        val dx = when { p.x < m -> p.x - m; p.x > view.width - m -> p.x - view.width + m; else -> 0f }
        val dy = when { p.y < m -> p.y - m; p.y > view.height - m -> p.y - view.height + m; else -> 0f }
        if (dx != 0f || dy != 0f) { center += Offset(dx / w, dy / h); clamp() }
    }
}

@Composable
fun RemoteScreen(hub: Hub, pc: Pc, switchTo: (String) -> Unit, back: () -> Unit) {
    val view = LocalView.current
    val act = view.context as Activity
    val links by hub.links.collectAsState()
    val pcs by hub.pcs.collectAsState()
    var quality by remember { mutableStateOf(hub.store.quality) }
    val remote = remember(pc.id) { Remote(hub, pc.id, quality) }
    val vp = remember(pc.id) { Viewport() }
    val size by remote.size.collectAsState()
    val ready by remote.ready.collectAsState()
    val error by remote.error.collectAsState()
    var touch by remember { mutableStateOf(hub.store.touchMode) }
    var land by rememberSaveable { mutableStateOf(hub.store.landscape) }
    var keys by rememberSaveable { mutableStateOf(false) }
    var bar by rememberSaveable { mutableStateOf(true) }
    var menu by remember { mutableStateOf("") }
    var monitors by remember(pc.id) { mutableIntStateOf(1) }
    var hint by remember { mutableStateOf(hub.store.hints) }
    val mods = remember(pc.id) { mutableStateListOf<Int>() }
    val kb = remember { KeyboardView(act) }
    val ime = WindowInsets.ime.getBottom(LocalDensity.current) > 0

    // Une touche spéciale combinée (Ctrl, Alt…) s'applique à la touche suivante puis se relâche.
    val press: (Int) -> Unit = { vk -> remote.tap(*mods.toIntArray(), vk); mods.clear() }
    SideEffect {
        kb.onKey = press
        kb.onText = { t ->
            val c = t.singleOrNull()?.uppercaseChar()
            if (mods.isNotEmpty() && c != null && (c in 'A'..'Z' || c in '0'..'9')) press(c.code)
            else if (mods.isNotEmpty() && c == ' ') press(0x20)
            else { mods.clear(); remote.text(t) }
        }
    }

    DisposableEffect(remote) { onDispose { remote.close() } }
    DisposableEffect(Unit) {
        val w = act.window
        val c = WindowCompat.getInsetsController(w, view)
        w.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        c.hide(WindowInsetsCompat.Type.systemBars())
        onDispose {
            kb.hide()
            w.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            c.show(WindowInsetsCompat.Type.systemBars())
            act.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }
    LaunchedEffect(land) {
        act.requestedOrientation = if (land) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    }
    LaunchedEffect(pc.id) { runCatching { monitors = hub.ask(pc.id, "info").getJSONArray("monitors").length() } }
    LaunchedEffect(size) { size?.let { vp.image = Size(it.first.toFloat(), it.second.toFloat()); vp.clamp() } }
    LaunchedEffect(touch, vp) {
        if (!touch) remote.cursor.collect { if (vp.zoom > 1.01f || vp.strip) vp.follow(it.x, it.y) }
    }
    BackHandler { if (menu.isNotEmpty()) menu = "" else if (ime) kb.hide() else back() }

    Column(Modifier.fillMaxSize().background(Color.Black).imePadding()) {
        Box(Modifier.weight(1f).fillMaxWidth().clipToBounds()) {
            Screen(remote, vp, touch, hub.store.speed)
            AndroidView({ kb }, Modifier.size(1.dp))
            if (!ready) Column(Modifier.align(Alignment.Center).padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                CircularProgressIndicator(color = Go)
                Spacer(Modifier.height(16.dp))
                Text(error ?: "Connexion à l'écran de ${pc.name}…", color = Color.White)
            }
            if (hint && ready) Column(
                Modifier.align(Alignment.TopCenter).padding(16.dp).clip(RoundedCornerShape(16.dp)).background(Color(0xE617221C)).padding(18.dp).widthIn(max = 420.dp),
            ) {
                Text("L'image est ton pavé tactile", color = Color.White, style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(6.dp))
                Text("Glisse un doigt pour bouger la souris, touche pour cliquer. Deux doigts : clic droit, défilement ou zoom.", color = Color(0xFFC5D3CB))
                TextButton({ hint = false; hub.store.hints = false }, Modifier.align(Alignment.End)) { Text("Compris", color = Go) }
            }
            Column(Modifier.align(Alignment.BottomEnd).padding(10.dp), horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                when (menu) {
                    "pcs" -> Options(pcs.map { p -> Triple(p.id, p.name + if (links[p.id] !is Link.Online && p.id != pc.id) " (hors ligne)" else "", p.id == pc.id) }) {
                        menu = ""; if (it != pc.id) switchTo(it)
                    }
                    "quality" -> Options(listOf("eco" to "Économe", "auto" to "Auto", "hd" to "Haute qualité").map { Triple(it.first, it.second, it.first == quality) }) {
                        menu = ""; quality = it; hub.store.quality = it; remote.setQuality(it)
                    }
                    "monitor" -> Options((0 until monitors).map { Triple("$it", "Écran ${it + 1}", it == remote.monitor) }) { menu = ""; remote.setMonitor(it.toInt()) }
                }
                val small = ime && land
                if (bar && !small) Row(
                    Modifier.clip(RoundedCornerShape(26.dp)).background(Color(0xD917221C)).horizontalScroll(rememberScrollState()).padding(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Tool(Icons.AutoMirrored.Rounded.ArrowBack, "Quitter l'écran") { back() }
                    if (pcs.size > 1) Tool(Icons.Rounded.Devices, "Changer de PC", menu == "pcs") { menu = if (menu == "pcs") "" else "pcs" }
                    if (monitors > 1) Tool(Icons.Rounded.Monitor, "Changer d'écran", menu == "monitor") { menu = if (menu == "monitor") "" else "monitor" }
                    Tool(if (touch) Icons.Rounded.TouchApp else Icons.Rounded.Mouse, if (touch) "Mode tactile actif, passer en souris" else "Mode souris actif, passer en tactile") {
                        touch = !touch; hub.store.touchMode = touch
                    }
                    Tool(Icons.Rounded.HighQuality, "Qualité de l'image", menu == "quality") { menu = if (menu == "quality") "" else "quality" }
                    Tool(Icons.Rounded.ScreenRotation, "Tourner") { land = !land }
                    Tool(Icons.Rounded.KeyboardCommandKey, "Touches spéciales", keys) { keys = !keys }
                    Tool(Icons.Rounded.Keyboard, "Clavier", ime) { if (ime) kb.hide() else kb.show() }
                    Tool(Icons.Rounded.KeyboardArrowDown, "Réduire la barre") { bar = false; menu = "" }
                } else if (!small) Box(Modifier.clip(CircleShape).background(Color(0x9917221C))) { Tool(Icons.Rounded.KeyboardArrowUp, "Afficher la barre") { bar = true } }
            }
        }
        if (keys || (ime && land)) KeyPanel(mods, press, ime && land, { kb.hide() }) { remote.tap(*it) }
    }
}

@Composable
private fun Tool(i: ImageVector, d: String, on: Boolean = false, f: () -> Unit) = IconButton(f) { Icon(i, d, tint = if (on) Go else Color.White) }

@Composable
private fun Options(l: List<Triple<String, String, Boolean>>, pick: (String) -> Unit) = Column(
    Modifier.width(IntrinsicSize.Max).clip(RoundedCornerShape(16.dp)).background(Color(0xF217221C)).padding(vertical = 6.dp),
) {
    l.forEach { (k, t, on) ->
        Text(t, Modifier.fillMaxWidth().clickable { pick(k) }.padding(20.dp, 13.dp), color = if (on) Go else Color.White, maxLines = 1)
    }
}

@Composable
private fun KeyPanel(mods: MutableList<Int>, press: (Int) -> Unit, oneRow: Boolean, hide: () -> Unit, combo: (IntArray) -> Unit) {
    var fn by remember { mutableStateOf(false) }
    @Composable fun Key(t: String, on: Boolean = false, f: () -> Unit) = Box(
        Modifier.height(40.dp).widthIn(min = 46.dp).clip(RoundedCornerShape(9.dp)).background(if (on) Go else Color(0xFF26352C)).clickable(onClick = f).padding(horizontal = 11.dp),
        Alignment.Center,
    ) { Text(t, color = if (on) Color(0xFF06210F) else Color.White, fontSize = 14.sp, maxLines = 1) }
    Column(Modifier.fillMaxWidth().background(Color(0xFF17221C)).padding(vertical = 6.dp), Arrangement.spacedBy(6.dp)) {
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp), Arrangement.spacedBy(6.dp)) {
            if (oneRow) Key("Fermer le clavier", f = hide)
            Key("Échap") { press(0x1B) }
            Key("Tab") { press(0x09) }
            for ((t, vk) in listOf("Ctrl" to CTRL, "Alt" to ALT, "Maj" to SHIFT, "Win" to WIN))
                Key(t, vk in mods) { if (vk in mods) { mods.remove(vk); if (vk == WIN) combo(intArrayOf(WIN)) } else mods.add(vk) }
            Key("←") { press(0x25) }; Key("↑") { press(0x26) }; Key("↓") { press(0x28) }; Key("→") { press(0x27) }
            Key("Suppr") { press(0x2E) }
            Key("Début") { press(0x24) }; Key("Fin") { press(0x23) }
            Key("Pg ↑") { press(0x21) }; Key("Pg ↓") { press(0x22) }
            Key("F1-F12", fn) { fn = !fn }
        }
        if (!oneRow || fn) Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp), Arrangement.spacedBy(6.dp)) {
            if (fn) (1..12).forEach { Key("F$it") { press(0x6F + it) } }
            else {
                Key("Copier") { combo(intArrayOf(CTRL, 'C'.code)) }
                Key("Coller") { combo(intArrayOf(CTRL, 'V'.code)) }
                Key("Couper") { combo(intArrayOf(CTRL, 'X'.code)) }
                Key("Annuler") { combo(intArrayOf(CTRL, 'Z'.code)) }
                Key("Tout sélect.") { combo(intArrayOf(CTRL, 'A'.code)) }
                Key("Enregistrer") { combo(intArrayOf(CTRL, 'S'.code)) }
                Key("Alt+Tab") { combo(intArrayOf(ALT, 0x09)) }
                Key("Bureau") { combo(intArrayOf(WIN, 'D'.code)) }
                Key("Explorateur") { combo(intArrayOf(WIN, 'E'.code)) }
                Key("Alt+F4") { combo(intArrayOf(ALT, 0x73)) }
                Key("Gestionnaire") { combo(intArrayOf(CTRL, SHIFT, 0x1B)) }
                Key("Capture") { combo(intArrayOf(WIN, SHIFT, 'S'.code)) }
                Key("Son −") { combo(intArrayOf(0xAE)) }
                Key("Muet") { combo(intArrayOf(0xAD)) }
                Key("Son +") { combo(intArrayOf(0xAF)) }
                Key("Lecture") { combo(intArrayOf(0xB3)) }
            }
        }
    }
}

@Composable
private fun Screen(remote: Remote, vp: Viewport, touch: Boolean, speed: Float) {
    val view = LocalView.current
    val d = LocalDensity.current.density
    val cur by remote.cursor.collectAsState()
    BoxWithConstraints(
        Modifier.fillMaxSize().pointerInput(remote, touch) {
            var lastTap = 0L
            var lastTapAt = Offset.Zero
            val slop = 9 * d
            awaitEachGesture {
                val first = awaitFirstDown(false)
                val start = first.position
                val t0 = first.uptimeMillis
                val again = t0 - lastTap < 280 && (start - lastTapAt).getDistance() < 60 * d
                var fingers = 1
                var moved = false
                var dragging = false
                var held = false
                var mode = 0 // 1 = défilement, 2 = zoom
                var wheel = Offset.Zero
                var total = Offset.Zero
                var spread0 = 0f
                val at: (Offset) -> Unit = { p -> vp.toPc(p).let { remote.moveTo(it.x, it.y) } }
                var up = t0
                while (true) {
                    // Appui long : attend au plus jusqu'à 450 ms sans mouvement.
                    val ev = if (fingers == 1 && !moved && !held) {
                        withTimeoutOrNull((450 - (up - t0)).coerceAtLeast(1)) { awaitPointerEvent() }
                    } else awaitPointerEvent()
                    if (ev == null) {
                        held = true
                        view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                        continue
                    }
                    up = ev.changes.first().uptimeMillis
                    val down = ev.changes.filter { it.pressed }
                    if (down.isEmpty()) break
                    if (down.size > fingers) {
                        fingers = down.size
                        total = Offset.Zero
                        spread0 = 0f
                    }
                    ev.changes.forEach { it.consume() }
                    if (fingers == 1) {
                        val c = down[0]
                        total += c.positionChange()
                        if (!moved && total.getDistance() > slop) {
                            moved = true
                            if (held || (again && !touch)) {
                                if (touch) at(start)
                                remote.button(0, true)
                                dragging = true
                            }
                        }
                        if (moved) {
                            val delta = c.positionChange()
                            if (touch) {
                                if (dragging) at(c.position) else wheel = scroll(remote, wheel + delta, d)
                            } else {
                                // Déplacement relatif, un peu plus rapide sur les grands gestes.
                                val dt = (c.uptimeMillis - c.previousUptimeMillis).coerceAtLeast(1)
                                val v = delta.getDistance() / d / dt
                                val k = speed * (0.75f + (v * 0.9f).coerceAtMost(1.6f)) / vp.zoom.coerceAtMost(2f)
                                val p = remote.cursor.value
                                remote.moveTo(p.x + delta.x * k / (vp.w / vp.zoom), p.y + delta.y * k / (vp.h / vp.zoom))
                            }
                        }
                    } else if (down.size >= 2 && !dragging) {
                        val (a, b) = down
                        val pan = (a.positionChange() + b.positionChange()) / 2f
                        val spread = (a.position - b.position).getDistance()
                        val before = (a.previousPosition - b.previousPosition).getDistance()
                        if (spread0 == 0f) spread0 = spread
                        total += pan
                        if (mode == 0) {
                            if (abs(spread - spread0) > slop * 2.2f) mode = 2 else if (total.getDistance() > slop) mode = 1
                            if (mode != 0) moved = true
                        }
                        val mid = (a.position + b.position) / 2f
                        when (mode) {
                            1 -> if (touch && vp.zoom > 1.01f) { vp.center -= Offset(pan.x / vp.w, pan.y / vp.h); vp.clamp() }
                                else wheel = scroll(remote, wheel + pan, d)
                            2 -> {
                                if (before > 1) vp.zoomBy(spread / before, mid)
                                vp.center -= Offset(pan.x / vp.w, pan.y / vp.h)
                                vp.clamp()
                            }
                        }
                    }
                }
                if (dragging) remote.button(0, false)
                else if (!moved) when (fingers) {
                    1 -> {
                        if (touch) at(start)
                        remote.click(if (held) 1 else 0)
                        lastTap = up
                        lastTapAt = start
                    }
                    2 -> { if (touch) at(start); remote.click(1) }
                    3 -> remote.click(2)
                }
            }
        },
    ) {
        val px = Size(constraints.maxWidth.toFloat(), constraints.maxHeight.toFloat())
        LaunchedEffect(px) {
            vp.view = px
            vp.clamp()
            if (vp.strip) remote.cursor.value.let { vp.follow(it.x, it.y) }
        }
        val w = with(LocalDensity.current) { (vp.image.width * vp.fit).toDp() }
        val h = with(LocalDensity.current) { (vp.image.height * vp.fit).toDp() }
        AndroidView(
            { ctx ->
                TextureView(ctx).apply {
                    surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                        var s: Surface? = null
                        override fun onSurfaceTextureAvailable(t: SurfaceTexture, w: Int, h: Int) { s = Surface(t); remote.setSurface(s) }
                        override fun onSurfaceTextureSizeChanged(t: SurfaceTexture, w: Int, h: Int) {}
                        override fun onSurfaceTextureUpdated(t: SurfaceTexture) {}
                        override fun onSurfaceTextureDestroyed(t: SurfaceTexture): Boolean { remote.setSurface(null); s?.release(); return true }
                    }
                }
            },
            Modifier.requiredSize(w, h).align(Alignment.Center).graphicsLayer {
                scaleX = vp.zoom
                scaleY = vp.zoom
                translationX = (0.5f - vp.center.x) * vp.w
                translationY = (0.5f - vp.center.y) * vp.h
            },
        )
        Canvas(Modifier.fillMaxSize()) { if (cur.visible) pointer(vp.toView(cur.x, cur.y), cur.shape, density) }
    }
}

/** Convertit un glissement en crans de molette ; renvoie le reste non envoyé. */
private fun scroll(r: Remote, acc: Offset, d: Float): Offset {
    val k = 2.6f / d // 120 unités (un cran) pour environ 46 dp
    val x = (acc.x * k).roundToInt()
    val y = (acc.y * k).roundToInt()
    if (hypot(x.toFloat(), y.toFloat()) < 12) return acc
    if (abs(y) >= abs(x)) r.wheel(0, y) else r.wheel(-x, 0)
    return Offset.Zero
}

/** Le curseur est dessiné par le téléphone : il répond sans attendre le réseau. */
private fun androidx.compose.ui.graphics.drawscope.DrawScope.pointer(p: Offset, shape: Int, d: Float) = translate(p.x, p.y) {
    val s = d * 0.95f
    fun path(vararg v: Float, close: Boolean = true) = Path().apply {
        moveTo(v[0] * s, v[1] * s)
        for (i in 2 until v.size step 2) lineTo(v[i] * s, v[i + 1] * s)
        if (close) close()
    }
    fun double(q: Path) {
        drawPath(q, Color.Black, style = Stroke(4.5f * s))
        drawPath(q, Color.White, style = Stroke(1.8f * s))
    }
    when (shape) {
        1 -> { // texte
            double(path(-4f, -9f, 4f, -9f, close = false)); double(path(-4f, 9f, 4f, 9f, close = false)); double(path(0f, -9f, 0f, 9f, close = false))
        }
        3 -> double(path(-10f, 0f, 10f, 0f, close = false))
        4 -> double(path(0f, -10f, 0f, 10f, close = false))
        5 -> double(path(-8f, -8f, 8f, 8f, close = false))
        6 -> double(path(8f, -8f, -8f, 8f, close = false))
        7 -> { double(path(-10f, 0f, 10f, 0f, close = false)); double(path(0f, -10f, 0f, 10f, close = false)) }
        else -> {
            val a = path(0f, 0f, 0f, 17f, 4.2f, 13.2f, 7f, 19.4f, 9.8f, 18.2f, 7.1f, 12.2f, 12.6f, 12.2f)
            drawPath(a, if (shape == 2) Go else Color.White)
            drawPath(a, Color.Black, style = Stroke(1.3f * s))
        }
    }
}
