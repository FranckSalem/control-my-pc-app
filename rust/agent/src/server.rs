//! Accepte les téléphones autorisés et répond à leurs demandes.
//! Chaque fonction = un flux ouvert par le téléphone, dont la première trame est `{"op": ...}`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}, mpsc as smpsc},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use cmpc_core::{
    CLOSE_PAUSED, CLOSE_UNAUTHORIZED, DEFAULT_PORT,
    iroh::{Endpoint, Watcher, endpoint::{Connection, Incoming, RecvStream, SendStream}},
    read_frame, write_frame,
};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

use crate::{fsops, input, plat, state::{Status, Store, now}, video};

pub struct Server {
    pub store: Store,
    pub ep: Endpoint,
    sessions: Mutex<HashMap<u64, String>>,
    sys: Mutex<sysinfo::System>,
    next: AtomicU64,
}

/// Adresses locales utiles (IPv4 privées d'abord), avec le port.
pub fn local_addrs(ep: &Endpoint) -> String {
    let mut v: Vec<_> = ep.addr().ip_addrs().copied().filter(|a| a.is_ipv4() && !a.ip().is_loopback()).collect();
    v.sort_by_key(|a| match a.ip() {
        std::net::IpAddr::V4(i) => !i.is_private(),
        _ => true,
    });
    v.iter().take(6).map(|a| a.to_string()).collect::<Vec<_>>().join(",")
}

pub async fn run(store: Store) -> Result<()> {
    let cfg = store.config();
    let port = std::env::var("CMPC_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let ep = cmpc_core::bind(store.key()?, port, cfg.relay.as_deref(), true).await?;
    store.log("Service démarré");
    let srv = Arc::new(Server {
        store,
        ep: ep.clone(),
        sessions: Default::default(),
        sys: Mutex::new(sysinfo::System::new()),
        next: AtomicU64::new(1),
    });
    tokio::spawn(srv.clone().housekeeping(cfg.relay));
    let strangers = Arc::new(Semaphore::new(8));
    while let Some(inc) = ep.accept().await {
        let srv = srv.clone();
        let strangers = strangers.clone();
        tokio::spawn(async move {
            // L'échange de clés est borné en nombre et en durée : un inconnu ne peut pas saturer le PC.
            let Ok(permit) = strangers.try_acquire_owned() else { return inc.refuse() };
            if let Ok(Some((conn, name))) = tokio::time::timeout(Duration::from_secs(20), srv.admit(inc)).await {
                drop(permit);
                srv.session(conn, name).await;
            }
        });
    }
    Ok(())
}

impl Server {
    async fn housekeeping(self: Arc<Self>, relay: Option<String>) {
        loop {
            let cfg = self.store.config();
            if cfg.relay != relay {
                self.store.log("Relais modifié : redémarrage");
                std::process::exit(3); // le service relance aussitôt
            }
            let sessions: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
            plat::keep_awake(cfg.keep_awake, !sessions.is_empty());
            plat::banner(&sessions);
            self.store.save_status(&Status {
                id: self.ep.id().to_string(),
                addrs: local_addrs(&self.ep),
                online: self.ep.home_relay_status().get().iter().any(|r| r.is_connected()),
                sessions,
                version: env!("CARGO_PKG_VERSION").into(),
                updated: now(),
            });
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Vérifie l'identité. Un appareil inconnu n'a droit qu'à une seule chose : présenter le code.
    async fn admit(&self, inc: Incoming) -> Option<(Connection, String)> {
        let conn = inc.await.ok()?;
        let id = conn.remote_id().to_string();
        if !self.store.config().allow {
            conn.close(CLOSE_PAUSED.into(), b"pause");
            return None;
        }
        if self.store.is_allowed(&id) {
            self.store.touch_device(&id);
            return Some((conn, self.store.device_name(&id)));
        }
        if self.store.pairing_open() {
            if let Ok(name) = self.pair(&conn, &id).await {
                return Some((conn, name));
            }
        }
        self.store.log(&format!("Connexion refusée : appareil inconnu {}", &id[..10]));
        // Laisse partir la réponse d'erreur avant de fermer.
        tokio::time::sleep(Duration::from_millis(300)).await;
        conn.close(CLOSE_UNAUTHORIZED.into(), b"non autorise");
        None
    }

    async fn pair(&self, conn: &Connection, id: &str) -> Result<String> {
        let (mut send, mut recv) = conn.accept_bi().await?;
        let f = read_frame(&mut recv, 4096).await?.context("vide")?;
        let v: Value = serde_json::from_slice(&f)?;
        if v["op"] != "pair" || !self.store.try_pair(v["secret"].as_str().unwrap_or("")) {
            let _ = write_frame(&mut send, br#"{"ok":false,"error":"Code invalide ou expir\u00e9. Affiche un nouveau QR code sur le PC."}"#).await;
            let _ = send.finish();
            bail!("code refusé");
        }
        let name = v["name"].as_str().unwrap_or("Téléphone").to_string();
        self.store.add_device(id, &name)?;
        self.store.log(&format!("Téléphone ajouté : {name}"));
        let mut r = self.info();
        r["ok"] = true.into();
        write_frame(&mut send, r.to_string().as_bytes()).await?;
        let _ = send.finish();
        Ok(name)
    }

    async fn session(self: Arc<Self>, conn: Connection, name: String) {
        let sid = self.next.fetch_add(1, Ordering::Relaxed);
        let id = conn.remote_id().to_string();
        self.sessions.lock().unwrap().insert(sid, name.clone());
        self.store.log(&format!("{name} : connecté"));
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                s = conn.accept_bi() => {
                    let Ok((send, recv)) = s else { break };
                    let (srv, name) = (self.clone(), name.clone());
                    tokio::spawn(async move { srv.stream(send, recv, &name).await });
                }
                _ = tick.tick() => {
                    // Un téléphone retiré ou un PC mis en pause coupe la session en cours.
                    if !self.store.config().allow {
                        conn.close(CLOSE_PAUSED.into(), b"pause");
                        break;
                    }
                    if !self.store.is_allowed(&id) {
                        conn.close(CLOSE_UNAUTHORIZED.into(), b"retire");
                        break;
                    }
                }
            }
        }
        self.sessions.lock().unwrap().remove(&sid);
        self.store.log(&format!("{name} : déconnecté"));
    }

    async fn stream(&self, mut send: SendStream, mut recv: RecvStream, who: &str) {
        let r = self.dispatch(&mut send, &mut recv, who).await;
        if let Err(e) = r {
            let _ = write_frame(&mut send, json!({"ok": false, "error": message(&e)}).to_string().as_bytes()).await;
        }
        let _ = send.finish();
    }

    async fn dispatch(&self, send: &mut SendStream, recv: &mut RecvStream, who: &str) -> Result<()> {
        let Some(f) = tokio::time::timeout(Duration::from_secs(20), read_frame(recv, 1024 * 1024)).await?? else {
            return Ok(());
        };
        let v: Value = serde_json::from_slice(&f)?;
        let op = v["op"].as_str().unwrap_or("").to_string();
        match op.as_str() {
            "video" => return video_stream(&v, send, recv).await,
            "input" => return input_stream(send, recv).await,
            "shell" => {
                let admin = v["admin"].as_bool().unwrap_or(false);
                self.store.log(&format!("{who} : terminal ouvert{}", if admin { " (administrateur)" } else { "" }));
                return shell_stream(admin, send, recv).await;
            }
            "fs.get" => {
                self.store.log(&format!("{who} : téléchargement de {}", v["path"].as_str().unwrap_or("")));
                return fsops::download(&v, send).await;
            }
            "fs.put" => {
                self.store.log(&format!("{who} : envoi de {}", v["name"].as_str().unwrap_or("")));
                return fsops::upload(&v, send, recv).await;
            }
            _ => {}
        }
        if matches!(op.as_str(), "fs.delete" | "fs.rename" | "power" | "proc.kill" | "open") {
            let what = ["path", "action", "name", "target"].iter().find_map(|k| v[*k].as_str()).unwrap_or("");
            self.store.log(&format!("{who} : {op} {what}"));
        }
        let mut out = tokio::task::block_in_place(|| self.request(&op, &v))?;
        out["ok"] = true.into();
        write_frame(send, out.to_string().as_bytes()).await
    }

    fn info(&self) -> Value {
        json!({
            "id": self.ep.id().to_string(),
            "name": sysinfo::System::host_name().unwrap_or_else(|| "PC".into()),
            "os": sysinfo::System::long_os_version().unwrap_or_default(),
            "user": plat::user_name(),
            "locked": plat::is_locked(),
            "version": env!("CARGO_PKG_VERSION"),
            "addrs": local_addrs(&self.ep),
            "macs": macs(),
            "monitors": plat::monitors().iter().map(|m| json!({"w": m.w, "h": m.h, "primary": m.primary})).collect::<Vec<_>>(),
        })
    }

    fn stats(&self) -> Value {
        let mut s = self.sys.lock().unwrap();
        s.refresh_cpu_usage();
        s.refresh_memory();
        let disk = sysinfo::Disks::new_with_refreshed_list();
        let sys = disk.iter().find(|d| ["C:\\", "/"].iter().any(|r| d.mount_point().to_string_lossy() == *r));
        json!({
            "cpu": s.global_cpu_usage(), "mem_used": s.used_memory(), "mem_total": s.total_memory(),
            "disk_free": sys.map(|d| d.available_space()), "disk_total": sys.map(|d| d.total_space()),
            "battery": plat::battery(), "uptime": sysinfo::System::uptime(), "locked": plat::is_locked(),
        })
    }

    fn processes(&self) -> Value {
        let mut s = self.sys.lock().unwrap();
        s.refresh_cpu_usage();
        s.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        let n = s.cpus().len().max(1) as f32;
        let mut l: Vec<_> = s.processes().values().filter(|p| p.thread_kind().is_none()).collect();
        l.sort_by_key(|p| std::cmp::Reverse(p.memory()));
        json!({"items": l.iter().take(400).map(|p| json!({
            "pid": p.pid().as_u32(), "name": p.name().to_string_lossy(), "cpu": p.cpu_usage() / n, "mem": p.memory(),
        })).collect::<Vec<_>>()})
    }

    fn request(&self, op: &str, v: &Value) -> Result<Value> {
        Ok(match op {
            "info" => self.info(),
            "stats" => self.stats(),
            "proc.list" => self.processes(),
            "proc.kill" => {
                let pid = v["pid"].as_u64().context("processus manquant")? as u32;
                if pid == std::process::id() {
                    bail!("ce processus est Control My PC lui-même");
                }
                let mut s = self.sys.lock().unwrap();
                s.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
                let p = s.process(sysinfo::Pid::from_u32(pid)).context("ce programme est déjà fermé")?;
                if !p.kill() {
                    bail!("Windows refuse de fermer ce programme");
                }
                json!({})
            }
            "power" => {
                plat::power(v["action"].as_str().unwrap_or(""))?;
                json!({})
            }
            "wake" => {
                wake(v["mac"].as_str().context("adresse manquante")?)?;
                json!({})
            }
            "clip.get" => json!({"text": plat::clip_get()?}),
            "clip.set" => {
                plat::clip_set(v["text"].as_str().context("texte manquant")?)?;
                json!({})
            }
            "open" => {
                plat::open(v["target"].as_str().context("cible manquante")?)?;
                json!({})
            }
            _ if op.starts_with("fs.") => fsops::request(op, v)?,
            _ => return Err(anyhow!("commande inconnue : mets à jour le programme du PC")),
        })
    }
}

fn message(e: &anyhow::Error) -> String {
    use std::io::ErrorKind::*;
    match e.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
        Some(PermissionDenied) => "Accès refusé par le PC (fichier protégé ou utilisé)".into(),
        Some(NotFound) => "Introuvable : il a peut-être été déplacé ou supprimé".into(),
        Some(AlreadyExists) => "Ce nom existe déjà".into(),
        Some(StorageFull) => "Le disque du PC est plein".into(),
        _ => {
            let s = e.to_string();
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// Réveille un autre PC du même réseau (paquet Wake-on-LAN).
fn wake(mac: &str) -> Result<()> {
    let m = cmpc_core::unhex(&mac.replace([':', '-'], ""))?;
    if m.len() != 6 {
        bail!("adresse réseau invalide");
    }
    let mut p = vec![0xffu8; 6];
    (0..16).for_each(|_| p.extend(&m));
    let nets = sysinfo::Networks::new_with_refreshed_list();
    let ips: Vec<_> = nets.iter().flat_map(|(_, d)| d.ip_networks().to_vec()).map(|n| n.addr).filter(|a| a.is_ipv4() && !a.is_loopback()).collect();
    for ip in ips {
        if let Ok(s) = std::net::UdpSocket::bind((ip, 0)) {
            let _ = s.set_broadcast(true);
            let _ = s.send_to(&p, "255.255.255.255:9");
        }
    }
    Ok(())
}

fn macs() -> Vec<String> {
    let n = sysinfo::Networks::new_with_refreshed_list();
    let mut v: Vec<_> = n
        .iter()
        .filter(|(_, d)| d.ip_networks().iter().any(|i| i.addr.is_ipv4() && !i.addr.is_loopback()))
        .map(|(_, d)| d.mac_address().to_string())
        .filter(|m| m != "00:00:00:00:00:00")
        .collect();
    v.sort();
    v.dedup();
    v
}

async fn video_stream(v: &Value, send: &mut SendStream, recv: &mut RecvStream) -> Result<()> {
    let monitor = v["monitor"].as_u64().unwrap_or(0) as usize;
    let quality = v["quality"].as_str().unwrap_or("auto").to_string();
    let (ctl_tx, ctl_rx) = smpsc::channel();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
    let _ = send.set_priority(-1); // la souris et le clavier passent avant l'image
    let th = std::thread::spawn(move || video::run(monitor, quality, ctl_rx, |m| tx.blocking_send(m).is_ok()));
    let writer = async {
        while let Some(m) = rx.recv().await {
            write_frame(send, &m).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let reader = async {
        while let Some(f) = read_frame(recv, 4096).await? {
            let m = match f.first() {
                Some(b'{') => {
                    let v: Value = serde_json::from_slice(&f)?;
                    if v["key"] == true {
                        video::Ctl::Key
                    } else {
                        video::Ctl::Set {
                            monitor: v["monitor"].as_u64().map(|m| m as usize),
                            quality: v["quality"].as_str().map(Into::into),
                        }
                    }
                }
                Some(0) if f.len() == 5 => video::Ctl::Ack(u32::from_be_bytes(f[1..5].try_into()?)),
                _ => continue,
            };
            if ctl_tx.send(m).is_err() {
                break;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        r = writer => { r?; }
        r = reader => { r?; }
    }
    drop(rx);
    drop(ctl_tx);
    match tokio::task::spawn_blocking(move || th.join()).await? {
        Ok(r) => r,
        Err(_) => bail!("la capture de l'écran s'est arrêtée"),
    }
}

async fn input_stream(send: &mut SendStream, recv: &mut RecvStream) -> Result<()> {
    let (tx, rx) = smpsc::channel::<input::Input>();
    std::thread::spawn(move || {
        let mut inj = plat::Injector::new();
        let mut held = input::Held::default();
        while let Ok(i) = rx.recv() {
            held.track(&i);
            inj.apply(&i);
        }
        for i in held.release() {
            inj.apply(&i);
        }
    });
    write_frame(send, br#"{"ok":true}"#).await?;
    while let Some(f) = read_frame(recv, 64 * 1024).await? {
        if let Some(i) = input::parse(&f) {
            if tx.send(i).is_err() {
                break;
            }
        }
    }
    Ok(())
}

/// Terminal : chaque trame reçue est une commande ; la sortie est renvoyée au fil de l'eau.
/// Après chaque commande, une ligne `\u{1}<dossier courant>` indique que le PC est prêt.
async fn shell_stream(admin: bool, send: &mut SendStream, recv: &mut RecvStream) -> Result<()> {
    use std::io::{Read, Write};
    let sh = plat::spawn_shell(admin)?;
    let kill = sh.kill;
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(32);
    let mut stdout = sh.stdout;
    std::thread::spawn(move || {
        let mut b = [0u8; 16 * 1024];
        while let Ok(n) = stdout.read(&mut b) {
            if n == 0 || tx.blocking_send(b[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let (itx, irx) = smpsc::channel::<String>();
    let mut stdin = sh.stdin;
    std::thread::spawn(move || {
        let _ = stdin.write_all(plat::shell_line("").as_bytes()).and_then(|_| stdin.flush());
        while let Ok(l) = irx.recv() {
            if stdin.write_all(plat::shell_line(&l).as_bytes()).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    let writer = async {
        write_frame(send, br#"{"ok":true}"#).await?;
        while let Some(m) = rx.recv().await {
            write_frame(send, &m).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let reader = async {
        while let Some(f) = read_frame(recv, 1024 * 1024).await? {
            if itx.send(String::from_utf8(f)?).is_err() {
                break;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let r = tokio::select! { r = writer => r, r = reader => r };
    kill();
    r
}
