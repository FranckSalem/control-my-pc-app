package com.francksalem.controlmypc.ui

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.francksalem.controlmypc.net.Hub
import com.francksalem.controlmypc.net.Link
import com.francksalem.controlmypc.net.Pc
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

@Composable
fun LockScreen(onUnlock: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(32.dp), Arrangement.Center, Alignment.CenterHorizontally) {
        Icon(Icons.Rounded.Lock, null, Modifier.size(44.dp), tint = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.height(18.dp))
        Text("Control My PC est verrouillé", style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(24.dp))
        Button(onUnlock) { Text("Déverrouiller") }
    }
}

/** Écran affiché : "home", "settings", "help" ou "<outil>|<pc>". */
@Composable
fun Main(hub: Hub, theme: String, onTheme: (String) -> Unit, testCode: String?) {
    var route by rememberSaveable { mutableStateOf("home") }
    val snack = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val say: (String) -> Unit = { scope.launch { snack.currentSnackbarData?.dismiss(); snack.showSnackbar(it) } }
    LaunchedEffect(testCode) {
        testCode?.let { runCatching { hub.pair(it) }.onFailure { e -> say(e.message ?: "") } }
    }
    val pcs by hub.pcs.collectAsState()
    val tool = route.substringBefore('|')
    val pc = pcs.find { it.id == route.substringAfter('|', "") }
    LaunchedEffect(route, pcs) { if ('|' in route && pc == null) route = "home" }
    BackHandler(route != "home") {
        route = if (tool in listOf("home", "settings", "help", "pc")) "home" else "pc|${pc?.id}"
    }
    val back = { route = if (tool == "pc" || pc == null) "home" else "pc|${pc.id}" }
    Box(Modifier.fillMaxSize()) {
        when {
            pc == null -> when (tool) {
                "settings" -> SettingsScreen(hub, theme, onTheme, back)
                "help" -> HelpScreen(back)
                else -> HomeScreen(hub, pcs, say) { route = it }
            }
            tool == "screen" -> RemoteScreen(hub, pc, { route = "screen|$it" }, back)
            tool == "files" -> FilesScreen(hub, pc, say, back)
            tool == "shell" -> ShellScreen(hub, pc, back)
            tool == "tasks" -> TasksScreen(hub, pc, say, back)
            else -> PcScreen(hub, pc, say, back) { route = "$it|${pc.id}" }
        }
        SnackbarHost(snack, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().imePadding())
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Page(title: String, sub: String? = null, back: (() -> Unit)? = null, actions: @Composable RowScope.() -> Unit = {}, content: @Composable (PaddingValues) -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        sub?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                    }
                },
                navigationIcon = { back?.let { IconButton(it) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Retour") } } },
                actions = actions,
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background, scrolledContainerColor = MaterialTheme.colorScheme.background),
            )
        },
        content = content,
    )
}

@Composable
fun Panel(modifier: Modifier = Modifier, onClick: (() -> Unit)? = null, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(MaterialTheme.colorScheme.surfaceContainer)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(18.dp),
        content = content,
    )
}

@Composable
fun Confirm(title: String, text: String, action: String, danger: Boolean = true, onNo: () -> Unit, onYes: () -> Unit) = AlertDialog(
    onDismissRequest = onNo,
    title = { Text(title) },
    text = { Text(text) },
    confirmButton = {
        TextButton({ onNo(); onYes() }, colors = if (danger) ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.textButtonColors()) { Text(action) }
    },
    dismissButton = { TextButton(onNo) { Text("Annuler") } },
)

@Composable
fun Ask(title: String, initial: String, label: String, action: String, single: Boolean = true, onNo: () -> Unit, onYes: (String) -> Unit) {
    var t by rememberSaveable { mutableStateOf(initial) }
    AlertDialog(
        onDismissRequest = onNo,
        title = { Text(title) },
        text = { OutlinedTextField(t, { t = it }, Modifier.fillMaxWidth(), label = { Text(label) }, singleLine = single, maxLines = 6) },
        confirmButton = { TextButton({ onNo(); onYes(t) }, enabled = t.isNotBlank()) { Text(action) } },
        dismissButton = { TextButton(onNo) { Text("Annuler") } },
    )
}

fun status(l: Link?): Pair<String, Color> = when (l) {
    is Link.Online -> when {
        l.direct -> "En ligne, liaison directe, ${l.ms} ms" to Go
        else -> "En ligne, par relais, ${l.ms} ms" to Go
    }
    Link.Connecting -> "Connexion…" to Warn
    is Link.Off -> l.why to Color(0xFF8A9B91)
    else -> "En attente" to Color(0xFF8A9B91)
}

@Composable
fun StatusLine(l: Link?) {
    val (t, c) = status(l)
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(8.dp).background(c, CircleShape))
        Spacer(Modifier.width(8.dp))
        Text(t, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
    }
}

@Composable
private fun HomeScreen(hub: Hub, pcs: List<Pc>, say: (String) -> Unit, go: (String) -> Unit) {
    val links by hub.links.collectAsState()
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var paste by remember { mutableStateOf(false) }
    val add: (String) -> Unit = { code ->
        scope.launch {
            busy = true
            try {
                val pc = hub.pair(code)
                say("${pc.name} est ajouté")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say(e.message ?: "Ajout impossible")
            }
            busy = false
        }
    }
    val scan = rememberLauncherForActivityResult(ScanContract()) { r -> r.contents?.let(add) }
    val doScan = {
        scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt("Vise le QR code affiché sur le PC").setBeepEnabled(false).setOrientationLocked(false))
    }
    if (paste) Ask("Coller le code du PC", "", "Code commençant par CMPC1", "Ajouter", false, { paste = false }, add)
    Page("Mes PC", back = null, actions = {
        IconButton({ go("help") }) { Icon(Icons.Rounded.HelpOutline, "Aide") }
        IconButton({ go("settings") }) { Icon(Icons.Rounded.Settings, "Réglages") }
    }) { pad ->
        LazyColumn(
            Modifier.fillMaxSize().padding(pad),
            contentPadding = PaddingValues(16.dp, 8.dp, 16.dp, 32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            items(pcs, key = { it.id }) { pc -> PcCard(hub, pc, links[pc.id], say, go) }
            item {
                Panel {
                    Text(if (pcs.isEmpty()) "Ajoute ton premier PC" else "Ajouter un autre PC", style = MaterialTheme.typography.titleMedium)
                    Spacer(Modifier.height(6.dp))
                    Text(
                        "Sur le PC, ouvre Control My PC et clique sur « Afficher le QR code ». Tu peux ajouter autant de PC que tu veux.",
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Spacer(Modifier.height(16.dp))
                    if (busy) Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(12.dp))
                        Text("Connexion au PC…")
                    } else Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Button(doScan) {
                            Icon(Icons.Rounded.QrCodeScanner, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(8.dp))
                            Text("Scanner")
                        }
                        OutlinedButton({ paste = true }) { Text("Coller le code") }
                    }
                }
            }
        }
    }
}

@Composable
private fun PcCard(hub: Hub, pc: Pc, link: Link?, say: (String) -> Unit, go: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    val on = link is Link.Online
    Panel(onClick = { go("pc|${pc.id}") }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(44.dp).clip(MaterialTheme.shapes.small).background(MaterialTheme.colorScheme.primaryContainer), Alignment.Center) {
                Icon(Icons.Rounded.Computer, null, tint = MaterialTheme.colorScheme.onPrimaryContainer)
            }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(pc.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                StatusLine(link)
            }
            if (on) FilledIconButton({ go("screen|${pc.id}") }) { Icon(Icons.Rounded.PlayArrow, "Voir l'écran de ${pc.name}") }
            else if (link !is Link.Connecting) IconButton({ hub.retry(pc.id) }) { Icon(Icons.Rounded.Refresh, "Réessayer") }
        }
        if (link is Link.Off && pc.macs.isNotEmpty()) {
            Spacer(Modifier.height(10.dp))
            TextButton({
                scope.launch {
                    val n = hub.wake(pc)
                    say(if (n > 0) "Signal de réveil envoyé, aussi par un autre PC du réseau" else "Signal de réveil envoyé sur ce Wi-Fi")
                }
            }) { Icon(Icons.Rounded.PowerSettingsNew, null, Modifier.size(18.dp)); Spacer(Modifier.width(8.dp)); Text("Réveiller ce PC") }
        }
    }
}

@Composable
fun Section(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(title, Modifier.padding(4.dp, 14.dp, 4.dp, 8.dp), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
    Panel(content = content)
}

@Composable
private fun Toggle(title: String, sub: String, v: Boolean, set: (Boolean) -> Unit) = Row(
    Modifier.fillMaxWidth().clickable { set(!v) }.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
) {
    Column(Modifier.weight(1f).padding(end = 12.dp)) {
        Text(title)
        Text(sub, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Switch(v, set)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Choice(options: List<Pair<String, String>>, v: String, set: (String) -> Unit) = SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
    options.forEachIndexed { i, (k, label) ->
        SegmentedButton(v == k, { set(k) }, SegmentedButtonDefaults.itemShape(i, options.size)) { Text(label, maxLines = 1) }
    }
}

@Composable
private fun SettingsScreen(hub: Hub, theme: String, onTheme: (String) -> Unit, back: () -> Unit) {
    val s = hub.store
    var lock by remember { mutableStateOf(s.lock) }
    var land by remember { mutableStateOf(s.landscape) }
    var speed by remember { mutableFloatStateOf(s.speed) }
    var quality by remember { mutableStateOf(s.quality) }
    var relay by remember { mutableStateOf(s.relay) }
    var editRelay by remember { mutableStateOf(false) }
    if (editRelay) Ask("Relais personnel", relay.ifEmpty { "https://" }, "Adresse du relais iroh", "Enregistrer", onNo = { editRelay = false }) {
        relay = it.trim().takeIf { r -> r.startsWith("https://") && r.length > 10 } ?: ""
        s.relay = relay
        hub.restart()
    }
    Page("Réglages", back = back) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp, 0.dp, 16.dp, 32.dp)) {
            Section("Sécurité") {
                Toggle("Verrouiller l'application", "Empreinte, visage ou code du téléphone à l'ouverture et après une minute d'absence", lock) { lock = it; s.lock = it }
            }
            Section("Écran du PC") {
                Text("Qualité de l'image")
                Spacer(Modifier.height(8.dp))
                Choice(listOf("eco" to "Économe", "auto" to "Auto", "hd" to "Haute"), quality) { quality = it; s.quality = it }
                Text("Économe consomme le moins de données mobiles.", Modifier.padding(top = 6.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(16.dp))
                Text("Vitesse de la souris")
                Slider(speed, { speed = it }, valueRange = 0.4f..2.5f, onValueChangeFinished = { s.speed = speed })
                Toggle("Ouvrir en paysage", "Tourne l'écran à l'ouverture", land) { land = it; s.landscape = it }
            }
            Section("Apparence") { Choice(listOf("auto" to "Système", "clair" to "Clair", "sombre" to "Sombre"), theme, onTheme) }
            Section("Réseau") {
                Text("Relais")
                Text(
                    relay.ifEmpty { "Relais publics iroh. Ils ne voient passer que des données chiffrées." },
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                TextButton({ if (relay.isEmpty()) editRelay = true else { relay = ""; s.relay = ""; hub.restart() } }) {
                    Text(if (relay.isEmpty()) "Utiliser mon propre relais" else "Revenir aux relais publics")
                }
            }
            Section("À propos") {
                Text("Control My PC ${com.francksalem.controlmypc.BuildConfig.VERSION_NAME}")
                Text("Conçu par Franck Salem", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun HelpScreen(back: () -> Unit) = Page("Aide", back = back) { pad ->
    Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp, 0.dp, 16.dp, 32.dp)) {
        Section("Gestes sur l'écran du PC") {
            Tip(Icons.Rounded.TouchApp, "Toucher", "Clic gauche. Deux fois de suite : double-clic.")
            Tip(Icons.Rounded.Mouse, "Toucher à deux doigts", "Clic droit. À trois doigts : clic du milieu.")
            Tip(Icons.Rounded.SwapVert, "Glisser à deux doigts", "Faire défiler la page.")
            Tip(Icons.Rounded.ZoomIn, "Pincer", "Agrandir l'image. La vue suit la souris.")
            Tip(Icons.Rounded.PanTool, "Rester appuyé puis glisser", "Déplacer une fenêtre ou sélectionner du texte.")
            Tip(Icons.Rounded.AdsClick, "Mode tactile", "Dans la barre d'outils : le clic se fait là où tu poses le doigt. Rester appuyé fait un clic droit.")
        }
        Section("Pour que le PC reste joignable") {
            Tip(Icons.Rounded.Power, "Laisse-le branché", "Sur secteur, le programme empêche la mise en veille.")
            Tip(Icons.Rounded.LaptopWindows, "PC portable", "Dans Windows, cherche « capot » et choisis « Ne rien faire » à la fermeture sur secteur.")
            Tip(Icons.Rounded.RestartAlt, "Après un redémarrage", "Le PC redevient joignable tout seul. Tu peux taper ton mot de passe Windows depuis le téléphone.")
            Tip(Icons.Rounded.PowerSettingsNew, "Réveil à distance", "Marche en veille, sur le même réseau, ou par un autre de tes PC allumé. Il faut activer « Wake on LAN » dans le BIOS.")
        }
        Section("Réglages du téléphone") {
            Tip(Icons.Rounded.CameraAlt, "Caméra", "Demandée une seule fois, pour lire le QR code.")
            Tip(Icons.Rounded.DataUsage, "Données mobiles", "Si l'économiseur de données est actif, autorise Control My PC dans Paramètres, Connexions, Utilisation des données.")
            Tip(Icons.Rounded.PhonelinkErase, "Téléphone perdu", "Sur le PC, ouvre Control My PC et clique sur « Retirer ». L'accès est coupé tout de suite.")
        }
    }
}

@Composable
private fun Tip(i: ImageVector, t: String, d: String) = Row(Modifier.padding(vertical = 8.dp)) {
    Icon(i, null, Modifier.padding(top = 2.dp).size(22.dp), tint = MaterialTheme.colorScheme.primary)
    Spacer(Modifier.width(14.dp))
    Column {
        Text(t)
        Text(d, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
