package com.francksalem.controlmypc.ui

import android.content.Intent
import android.net.Uri
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.*
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.francksalem.controlmypc.net.Hub
import com.francksalem.controlmypc.net.Link
import com.francksalem.controlmypc.net.Native
import com.francksalem.controlmypc.net.Pc
import com.francksalem.controlmypc.net.Transfer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** Exécute une action et affiche l'erreur éventuelle, sans avaler les annulations. */
suspend fun attempt(say: (String) -> Unit, f: suspend () -> Unit) {
    try { f() } catch (e: CancellationException) { throw e } catch (e: Exception) { say(e.message ?: "Action impossible") }
}

@Composable
fun PcScreen(hub: Hub, pc: Pc, say: (String) -> Unit, back: () -> Unit, go: (String) -> Unit) {
    val links by hub.links.collectAsState()
    val link = links[pc.id]
    val on = link is Link.Online
    val scope = rememberCoroutineScope()
    var stats by remember(pc.id) { mutableStateOf<JSONObject?>(null) }
    var menu by remember { mutableStateOf(false) }
    var rename by remember { mutableStateOf(false) }
    var forget by remember { mutableStateOf(false) }
    var ask by remember { mutableStateOf<Triple<String, String, String>?>(null) }
    var url by remember { mutableStateOf(false) }
    val clip = LocalClipboardManager.current
    LaunchedEffect(pc.id, on) {
        while (on) {
            runCatching { stats = hub.ask(pc.id, "stats") }
            delay(3000)
        }
        stats = null
    }
    val power: (String) -> Unit = { a ->
        scope.launch {
            attempt(say) {
                hub.ask(pc.id, "power", "action" to a)
                say(when (a) {
                    "shutdown" -> "Le PC s'éteint dans 15 secondes"
                    "restart" -> "Le PC redémarre dans 15 secondes"
                    "cancel" -> "Arrêt annulé"
                    "lock" -> "PC verrouillé"
                    "sleep" -> "Le PC se met en veille"
                    else -> "Session fermée"
                })
            }
        }
    }
    if (rename) Ask("Renommer", pc.name, "Nom", "Enregistrer", onNo = { rename = false }) { hub.rename(pc.id, it.trim()) }
    if (forget) Confirm("Oublier ${pc.name} ?", "Il faudra un nouveau QR code pour le contrôler à nouveau.", "Oublier", onNo = { forget = false }) { hub.forget(pc.id) }
    if (url) Ask("Ouvrir sur le PC", "https://", "Adresse web, fichier ou dossier", "Ouvrir", onNo = { url = false }) { t ->
        scope.launch { attempt(say) { hub.ask(pc.id, "open", "target" to t.trim()); say("Ouvert sur ${pc.name}") } }
    }
    ask?.let { (a, t, d) -> Confirm(t, d, t.removeSuffix(" ?"), onNo = { ask = null }) { power(a) } }

    Page(pc.name, pc.os.ifEmpty { null }, back, {
        IconButton({ menu = true }) { Icon(Icons.Rounded.MoreVert, "Plus") }
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem({ Text("Renommer") }, { menu = false; rename = true })
            DropdownMenuItem({ Text("Oublier ce PC") }, { menu = false; forget = true })
        }
    }) { pad ->
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(16.dp, 4.dp, 16.dp, 32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.padding(horizontal = 4.dp)) { StatusLine(link) }
            Button({ go("screen") }, Modifier.fillMaxWidth().height(60.dp), enabled = on, shape = MaterialTheme.shapes.medium) {
                Icon(Icons.Rounded.DesktopWindows, null)
                Spacer(Modifier.width(12.dp))
                Text("Contrôler l'écran", style = MaterialTheme.typography.titleMedium)
            }
            if (!on && link !is Link.Connecting) OutlinedButton({ hub.retry(pc.id) }, Modifier.fillMaxWidth()) { Text("Réessayer la connexion") }
            stats?.let { Stats(it) }
            Panel(Modifier) {
                Tool(Icons.Rounded.Folder, "Fichiers", "Parcourir, envoyer et recevoir", on) { go("files") }
                Tool(Icons.Rounded.Terminal, "Terminal", "Commandes PowerShell", on) { go("shell") }
                Tool(Icons.Rounded.Memory, "Programmes ouverts", "Voir et fermer", on) { go("tasks") }
                Tool(Icons.AutoMirrored.Rounded.OpenInNew, "Ouvrir sur le PC", "Site web, fichier ou dossier", on) { url = true }
                Tool(Icons.Rounded.ContentPasteGo, "Envoyer mon presse-papiers", "Le texte copié ici sera à coller sur le PC", on) {
                    scope.launch {
                        attempt(say) {
                            val t = clip.getText()?.text
                            if (t.isNullOrEmpty()) say("Ton presse-papiers est vide") else {
                                hub.ask(pc.id, "clip.set", "text" to t); say("Texte envoyé au PC")
                            }
                        }
                    }
                }
                Tool(Icons.Rounded.ContentCopy, "Récupérer le presse-papiers du PC", "Le texte copié sur le PC arrive ici", on) {
                    scope.launch {
                        attempt(say) {
                            val t = hub.ask(pc.id, "clip.get").getString("text")
                            if (t.isEmpty()) say("Pas de texte copié sur le PC") else { clip.setText(AnnotatedString(t)); say("Texte copié sur le téléphone") }
                        }
                    }
                }
            }
            Panel {
                Text("Alimentation", style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(8.dp))
                Tool(Icons.Rounded.Lock, "Verrouiller", null, on) { power("lock") }
                Tool(Icons.Rounded.Bedtime, "Mettre en veille", null, on) {
                    ask = Triple("sleep", "Mettre en veille ?", "Le PC ne sera plus joignable à distance tant qu'il n'est pas réveillé.")
                }
                Tool(Icons.Rounded.RestartAlt, "Redémarrer", null, on) {
                    ask = Triple("restart", "Redémarrer ?", "Les documents non enregistrés seront perdus. Le PC redeviendra joignable tout seul.")
                }
                Tool(Icons.Rounded.PowerSettingsNew, "Éteindre", null, on) {
                    ask = Triple("shutdown", "Éteindre ?", "Tu ne pourras plus contrôler ce PC tant que personne ne l'a rallumé.")
                }
                Tool(Icons.AutoMirrored.Rounded.Logout, "Fermer la session", null, on) {
                    ask = Triple("logoff", "Fermer la session ?", "Tous les programmes ouverts seront fermés.")
                }
                Tool(Icons.Rounded.Cancel, "Annuler l'arrêt en cours", null, on) { power("cancel") }
            }
        }
    }
}

@Composable
private fun Tool(i: ImageVector, t: String, d: String?, on: Boolean, f: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(on, onClick = f).heightIn(min = 48.dp).padding(vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
) {
    val a = if (on) 1f else 0.4f
    Icon(i, null, tint = MaterialTheme.colorScheme.primary.copy(alpha = a))
    Spacer(Modifier.width(16.dp))
    Column {
        Text(t, color = MaterialTheme.colorScheme.onSurface.copy(alpha = a))
        d?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = a)) }
    }
}

@Composable
private fun Stats(s: JSONObject) {
    val ctx = LocalContext.current
    fun gb(v: Long) = Formatter.formatShortFileSize(ctx, v)
    Panel {
        val cpu = s.optDouble("cpu").toFloat()
        Meter("Processeur", "${cpu.toInt()} %", cpu / 100)
        val mt = s.optLong("mem_total")
        val mu = s.optLong("mem_used")
        Meter("Mémoire", "${gb(mu)} sur ${gb(mt)}", if (mt > 0) mu.toFloat() / mt else 0f)
        val dt = s.optLong("disk_total")
        if (dt > 0) Meter("Disque", "${gb(s.optLong("disk_free"))} libres", 1 - s.optLong("disk_free").toFloat() / dt)
        s.optJSONObject("battery")?.let {
            val p = it.optInt("percent")
            Meter("Batterie", "$p %" + if (it.optBoolean("plugged")) ", branché" else ", sur batterie", p / 100f)
        }
        if (s.optBoolean("locked")) Text("Écran verrouillé", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Meter(l: String, v: String, f: Float) = Column(Modifier.padding(vertical = 6.dp)) {
    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
        Text(l, style = MaterialTheme.typography.bodyMedium)
        Text(v, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Spacer(Modifier.height(6.dp))
    LinearProgressIndicator({ f.coerceIn(0f, 1f) }, Modifier.fillMaxWidth(), drawStopIndicator = {}, trackColor = MaterialTheme.colorScheme.surfaceContainerHighest)
}

// ---------------------------------------------------------------- fichiers

private data class Item(val name: String, val dir: Boolean, val size: Long, val time: Long, val hidden: Boolean)

@Composable
fun FilesScreen(hub: Hub, pc: Pc, say: (String) -> Unit, back: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val tr = remember { Transfer(ctx.applicationContext, hub) }
    var path by rememberSaveable { mutableStateOf("") }
    var parent by rememberSaveable { mutableStateOf("") }
    var places by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var items by remember { mutableStateOf<List<Item>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    var hidden by rememberSaveable { mutableStateOf(false) }
    var sort by rememberSaveable { mutableStateOf("nom") }
    var find by rememberSaveable { mutableStateOf("") }
    var menu by remember { mutableStateOf(false) }
    var sel by remember { mutableStateOf<Item?>(null) }
    var dialog by remember { mutableStateOf("") }
    var job by remember { mutableStateOf<Job?>(null) }
    var moving by remember { mutableStateOf("" to 0f) }

    val sep = if (path.contains('\\')) "\\" else "/"
    fun full(n: String) = if (path.endsWith(sep)) path + n else path + sep + n
    val open: (String) -> Unit = { find = ""; items = null; path = it }
    val up = { if (parent.isEmpty()) open("") else open(parent) }
    BackHandler(path.isNotEmpty()) { up() }

    LaunchedEffect(path, reload) {
        error = null
        try {
            if (path.isEmpty()) {
                val a = hub.ask(pc.id, "fs.places").getJSONArray("places")
                places = List(a.length()) { a.getJSONObject(it) }
            } else {
                val r = hub.ask(pc.id, "fs.list", "path" to path)
                parent = if (r.isNull("parent")) "" else r.optString("parent")
                val a = r.getJSONArray("items")
                items = withContext(Dispatchers.Default) {
                    List(a.length()) { i -> a.getJSONObject(i).run { Item(getString("name"), getBoolean("dir"), getLong("size"), getLong("time"), getBoolean("hidden")) } }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message
        }
    }
    val transfer: (String, suspend ((Float) -> Unit) -> Unit) -> Unit = { label, f ->
        job = scope.launch {
            moving = label to 0f
            try { attempt(say) { f { moving = label to it } } } finally { job = null; reload++ }
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { l ->
        if (l.isNotEmpty()) {
            val dir = path
            transfer("Envoi") { p ->
                var last = ""
                l.forEachIndexed { i, u -> last = tr.upload(pc.id, dir, u) { p((i + it) / l.size) } }
                say(if (l.size == 1) "$last est sur le PC" else "${l.size} fichiers envoyés")
            }
        }
    }
    val op: (String, Array<Pair<String, Any>>, String) -> Unit = { o, a, ok ->
        scope.launch { attempt(say) { hub.ask(pc.id, o, *a); say(ok) }; reload++ }
    }
    val get: (Item, Boolean) -> Unit = { it, share ->
        val p = full(it.name)
        transfer(it.name) { pr ->
            val u: Uri = tr.download(pc.id, p, it.name, pr)
            if (!share) say("Enregistré dans Téléchargements, Control My PC") else {
                val i = Intent(Intent.ACTION_VIEW).setDataAndType(u, ctx.contentResolver.getType(u)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                try { ctx.startActivity(i) } catch (_: Exception) { say("Aucune application ne peut ouvrir ce fichier. Il est dans Téléchargements.") }
            }
        }
    }
    when (dialog) {
        "mkdir" -> Ask("Nouveau dossier", "", "Nom", "Créer", onNo = { dialog = "" }) { op("fs.mkdir", arrayOf("path" to path, "name" to it), "Dossier créé") }
        "rename" -> sel?.let { s -> Ask("Renommer", s.name, "Nouveau nom", "Renommer", onNo = { dialog = "" }) { op("fs.rename", arrayOf("path" to full(s.name), "name" to it), "Renommé") } }
        "delete" -> sel?.let { s ->
            Confirm("Supprimer ${s.name} ?", if (s.dir) "Le dossier et tout son contenu seront supprimés du PC définitivement, sans passer par la corbeille." else "Le fichier sera supprimé du PC définitivement, sans passer par la corbeille.", "Supprimer", onNo = { dialog = "" }) {
                op("fs.delete", arrayOf("path" to full(s.name)), "Supprimé")
            }
        }
    }

    Page(if (path.isEmpty()) "Fichiers" else path.trimEnd('/', '\\').substringAfterLast('\\').substringAfterLast('/').ifEmpty { path }, path.ifEmpty { pc.name }, { if (path.isEmpty()) back() else up() }, {
        if (path.isNotEmpty()) {
            IconButton({ pick.launch(arrayOf("*/*")) }, enabled = job == null) { Icon(Icons.Rounded.UploadFile, "Envoyer des fichiers ici") }
            IconButton({ menu = true }) { Icon(Icons.Rounded.MoreVert, "Plus") }
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem({ Text("Nouveau dossier") }, { menu = false; dialog = "mkdir" })
                DropdownMenuItem({ Text("Actualiser") }, { menu = false; reload++ })
                for ((k, l) in listOf("nom" to "Trier par nom", "date" to "Trier par date", "taille" to "Trier par taille"))
                    DropdownMenuItem({ Text(l) }, { menu = false; sort = k }, trailingIcon = { if (sort == k) Icon(Icons.Rounded.Check, null) })
                DropdownMenuItem({ Text("Fichiers cachés") }, { menu = false; hidden = !hidden }, trailingIcon = { if (hidden) Icon(Icons.Rounded.Check, null) })
            }
        }
    }) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            job?.let { j ->
                Row(Modifier.fillMaxWidth().padding(16.dp, 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("${moving.first}, ${(moving.second * 100).toInt()} %", maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                        Spacer(Modifier.height(6.dp))
                        LinearProgressIndicator({ moving.second }, Modifier.fillMaxWidth(), drawStopIndicator = {})
                    }
                    IconButton({ j.cancel() }) { Icon(Icons.Rounded.Close, "Annuler le transfert") }
                }
            }
            error?.let {
                Column(Modifier.padding(24.dp)) {
                    Text(it)
                    Spacer(Modifier.height(12.dp))
                    OutlinedButton({ reload++ }) { Text("Réessayer") }
                }
                return@Column
            }
            if (path.isEmpty()) {
                LazyColumn(contentPadding = PaddingValues(bottom = 32.dp)) {
                    items(places) { p ->
                        val total = p.optLong("total")
                        Line(
                            when (p.optString("kind")) {
                                "drive" -> Icons.Rounded.Storage
                                "home" -> Icons.Rounded.Home
                                "desktop" -> Icons.Rounded.DesktopWindows
                                "downloads" -> Icons.Rounded.Download
                                "pictures" -> Icons.Rounded.Image
                                "music" -> Icons.Rounded.MusicNote
                                "videos" -> Icons.Rounded.Movie
                                else -> Icons.Rounded.Folder
                            },
                            p.getString("name"),
                            if (total > 0) "${Formatter.formatShortFileSize(ctx, p.optLong("free"))} libres sur ${Formatter.formatShortFileSize(ctx, total)}" else p.getString("path"),
                        ) { open(p.getString("path")) }
                    }
                }
                return@Column
            }
            val list = items
            if (list == null) { LinearProgressIndicator(Modifier.fillMaxWidth()); return@Column }
            val shown = remember(list, hidden, sort, find) {
                val c: Comparator<Item> = when (sort) {
                    "date" -> compareByDescending { it.time }
                    "taille" -> compareByDescending { it.size }
                    else -> compareBy(String.CASE_INSENSITIVE_ORDER) { it.name }
                }
                list.filter { (hidden || !it.hidden) && it.name.contains(find, true) }.sortedWith(compareByDescending<Item> { it.dir }.then(c))
            }
            if (list.size > 12) OutlinedTextField(find, { find = it }, Modifier.fillMaxWidth().padding(16.dp, 4.dp), placeholder = { Text("Chercher dans ce dossier") }, singleLine = true, leadingIcon = { Icon(Icons.Rounded.Search, null) })
            if (shown.isEmpty()) Text(if (find.isEmpty()) "Ce dossier est vide." else "Aucun résultat.", Modifier.padding(24.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            LazyColumn(contentPadding = PaddingValues(bottom = 32.dp)) {
                items(shown, key = { it.name }) { f ->
                    var m by remember { mutableStateOf(false) }
                    val date = if (f.time > 0) DateUtils.formatDateTime(ctx, f.time * 1000, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_NUMERIC_DATE or DateUtils.FORMAT_SHOW_YEAR) else ""
                    Line(icon(f), f.name, if (f.dir) date else "${Formatter.formatShortFileSize(ctx, f.size)}, $date", trailing = {
                        Box {
                            IconButton({ m = true }) { Icon(Icons.Rounded.MoreVert, "Actions sur ${f.name}") }
                            DropdownMenu(m, { m = false }) {
                                if (!f.dir) DropdownMenuItem({ Text("Télécharger") }, { m = false; get(f, false) }, enabled = job == null)
                                if (!f.dir) DropdownMenuItem({ Text("Ouvrir sur le téléphone") }, { m = false; get(f, true) }, enabled = job == null)
                                DropdownMenuItem({ Text("Ouvrir sur le PC") }, { m = false; op("open", arrayOf("target" to full(f.name)), "Ouvert sur le PC") })
                                DropdownMenuItem({ Text("Renommer") }, { m = false; sel = f; dialog = "rename" })
                                DropdownMenuItem({ Text("Supprimer", color = MaterialTheme.colorScheme.error) }, { m = false; sel = f; dialog = "delete" })
                            }
                        }
                    }) { if (f.dir) open(full(f.name)) else m = true }
                }
            }
        }
    }
}

private fun icon(f: Item): ImageVector = if (f.dir) Icons.Rounded.Folder else when (f.name.substringAfterLast('.', "").lowercase()) {
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic" -> Icons.Rounded.Image
    "mp4", "mkv", "avi", "mov", "webm" -> Icons.Rounded.Movie
    "mp3", "wav", "flac", "m4a", "ogg" -> Icons.Rounded.MusicNote
    "pdf" -> Icons.Rounded.PictureAsPdf
    "zip", "rar", "7z" -> Icons.Rounded.FolderZip
    "xls", "xlsx", "csv" -> Icons.Rounded.TableChart
    "doc", "docx", "txt", "md" -> Icons.Rounded.Description
    else -> Icons.AutoMirrored.Rounded.InsertDriveFile
}

@Composable
private fun Line(i: ImageVector, t: String, d: String, trailing: @Composable () -> Unit = {}, f: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(onClick = f).heightIn(min = 64.dp).padding(20.dp, 6.dp, 8.dp, 6.dp), verticalAlignment = Alignment.CenterVertically,
) {
    Icon(i, null, tint = MaterialTheme.colorScheme.primary)
    Spacer(Modifier.width(18.dp))
    Column(Modifier.weight(1f)) {
        Text(t, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(d, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
    trailing()
}

// ---------------------------------------------------------------- terminal

@Composable
fun ShellScreen(hub: Hub, pc: Pc, back: () -> Unit) {
    var admin by rememberSaveable { mutableStateOf(false) }
    var session by remember { mutableIntStateOf(0) }
    val lines = remember(admin, session) { mutableStateListOf<String>() }
    var cwd by remember(admin, session) { mutableStateOf("") }
    var ready by remember(admin, session) { mutableStateOf(false) }
    var dead by remember(admin, session) { mutableStateOf<String?>(null) }
    var stream by remember(admin, session) { mutableIntStateOf(0) }
    var cmd by rememberSaveable { mutableStateOf("") }
    val history = remember { mutableStateListOf<String>() }
    var hi by remember { mutableIntStateOf(0) }
    val scope = rememberCoroutineScope()
    val list = rememberLazyListState()

    LaunchedEffect(admin, session) {
        var s = 0
        try {
            withContext(Dispatchers.IO) {
                s = Native.open(hub.conn(pc.id), JSONObject().put("op", "shell").put("admin", admin).toString().toByteArray())
                withContext(Dispatchers.Main) { stream = s }
                hub.reply(Native.recv(s))
            }
            var rest = ByteArray(0)
            while (true) {
                val d = withContext(Dispatchers.IO) { Native.recv(s) } ?: break
                // On ne décode que des lignes entières : un accent peut être coupé en deux.
                val all = rest + d
                val cut = all.lastIndexOf('\n'.code.toByte())
                rest = all.copyOfRange(cut + 1, all.size)
                if (cut < 0) continue
                for (l in String(all, 0, cut).split('\n').map { it.trimEnd('\r') }) {
                    if (l.startsWith('\u0001')) { cwd = l.drop(1); ready = true } else lines += l
                }
                while (lines.size > 3000) lines.removeRange(0, 500)
            }
            dead = "Terminal fermé"
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            dead = e.message
        } finally {
            Native.closeStream(s)
        }
    }
    LaunchedEffect(lines.size) { if (lines.isNotEmpty()) list.scrollToItem(lines.size - 1) }
    val run = {
        val c = cmd
        if (c.isNotBlank() && ready) {
            lines += "> $c"
            if (history.lastOrNull() != c) history += c
            hi = history.size
            cmd = ""
            if (c.trim().lowercase() in listOf("cls", "clear")) lines.clear() else {
                ready = false
                scope.launch(Dispatchers.IO) { runCatching { Native.send(stream, c.toByteArray()) }.onFailure { dead = it.message } }
            }
        }
    }
    Page("Terminal", if (admin) "Administrateur sur ${pc.name}" else pc.name, back, {
        TextButton({ admin = !admin }) { Text(if (admin) "Mode normal" else "Administrateur") }
        IconButton({ session++ }) { Icon(Icons.Rounded.RestartAlt, "Redémarrer le terminal") }
    }) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).consumeWindowInsets(pad).imePadding()) {
            // Le conteneur de sélection ignore « weight » : c'est la boîte qui fixe la hauteur.
            Box(Modifier.weight(1f)) { SelectionContainer {
                LazyColumn(Modifier.fillMaxSize().horizontalScroll(rememberScrollState()), list, contentPadding = PaddingValues(16.dp, 8.dp)) {
                    items(lines) {
                        Text(it, fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 18.sp, softWrap = false,
                            color = if (it.startsWith("> ")) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
                    }
                }
            } }
            if (!ready && dead == null) LinearProgressIndicator(Modifier.fillMaxWidth())
            dead?.let {
                Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(it, Modifier.weight(1f))
                    TextButton({ session++ }) { Text("Rouvrir") }
                }
            }
            Text(cwd, Modifier.padding(16.dp, 4.dp), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                    cmd, { cmd = it },
                    // Entrée d'un clavier physique : exécute au lieu d'aller à la ligne.
                    Modifier.weight(1f).onPreviewKeyEvent { e ->
                        (e.key == Key.Enter && !e.isShiftPressed).also { if (it && e.type == KeyEventType.KeyDown) run() }
                    }, placeholder = { Text("Commande") }, maxLines = 4,
                    textStyle = LocalTextStyle.current.copy(fontFamily = FontFamily.Monospace, fontSize = 14.sp),
                    keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, false, KeyboardType.Ascii, ImeAction.Send),
                    keyboardActions = KeyboardActions(onSend = { run() }),
                )
                IconButton({ if (hi > 0) { hi--; cmd = history[hi] } }, enabled = hi > 0) { Icon(Icons.Rounded.History, "Commande précédente") }
                IconButton(run, enabled = ready && cmd.isNotBlank()) { Icon(Icons.AutoMirrored.Rounded.Send, "Exécuter") }
            }
        }
    }
}

// ---------------------------------------------------------------- programmes

@Composable
fun TasksScreen(hub: Hub, pc: Pc, say: (String) -> Unit, back: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var all by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var find by rememberSaveable { mutableStateOf("") }
    var by by rememberSaveable { mutableStateOf("mem") }
    var kill by remember { mutableStateOf<JSONObject?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(pc.id) {
        while (true) {
            try {
                val a = hub.ask(pc.id, "proc.list").getJSONArray("items")
                all = List(a.length()) { a.getJSONObject(it) }
                error = null
            } catch (e: CancellationException) { throw e } catch (e: Exception) { error = e.message }
            delay(3000)
        }
    }
    kill?.let { p ->
        Confirm("Fermer ${p.getString("name")} ?", "Le programme s'arrête immédiatement. Ce qui n'est pas enregistré sera perdu.", "Fermer", onNo = { kill = null }) {
            scope.launch { attempt(say) { hub.ask(pc.id, "proc.kill", "pid" to p.getLong("pid"), "name" to p.getString("name")); say("${p.getString("name")} est fermé") } }
        }
    }
    Page("Programmes ouverts", pc.name, back) { pad ->
        Column(Modifier.fillMaxSize().padding(pad)) {
            OutlinedTextField(find, { find = it }, Modifier.fillMaxWidth().padding(16.dp, 4.dp), placeholder = { Text("Chercher un programme") }, singleLine = true, leadingIcon = { Icon(Icons.Rounded.Search, null) })
            Box(Modifier.padding(16.dp, 8.dp)) { Choice(listOf("mem" to "Mémoire", "cpu" to "Processeur"), by) { by = it } }
            error?.let { Text(it, Modifier.padding(20.dp, 8.dp), color = MaterialTheme.colorScheme.error) }
            LazyColumn(contentPadding = PaddingValues(bottom = 32.dp)) {
                items(all.filter { it.getString("name").contains(find, true) }.sortedByDescending { it.optDouble(by) }, key = { it.getLong("pid") }) { p ->
                    Line(Icons.Rounded.Apps, p.getString("name"), "${Formatter.formatShortFileSize(ctx, p.getLong("mem"))}, processeur ${"%.1f".format(p.optDouble("cpu"))} %", trailing = {
                        IconButton({ kill = p }) { Icon(Icons.Rounded.Close, "Fermer ${p.getString("name")}") }
                    }) { kill = p }
                }
            }
        }
    }
}
