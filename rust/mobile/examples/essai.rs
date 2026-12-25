//! Essai de bout en bout contre un agent en marche : `essai <fichier-code> [image.ppm] [--windows]`.
//! Vérifie l'appairage, le refus des inconnus, l'écran, la souris, les fichiers et le terminal.

use std::time::{Duration, Instant};

use cmpc::client::*;
use cmpc_core::{PairCode, hex, random_bytes};
use openh264::formats::YUVSource;
use serde_json::{Value, json};

fn req(h: i32, v: Value) -> Value {
    let s = open(h, v.to_string().as_bytes()).unwrap();
    let r = recv(s).unwrap().expect("réponse");
    close_stream(s);
    serde_json::from_slice(&r).unwrap()
}
fn ok(h: i32, v: Value) -> Value {
    let r = req(h, v.clone());
    assert_eq!(r["ok"], true, "{v} -> {r}");
    r
}
fn check(name: &str) {
    println!("OK  {name}");
}

fn shell(h: i32, admin: bool, cmd: &str) -> String {
    let s = open(h, json!({"op": "shell", "admin": admin}).to_string().as_bytes()).unwrap();
    let r: Value = serde_json::from_slice(&recv(s).unwrap().unwrap()).unwrap();
    if r["ok"] != true {
        return r.to_string();
    }
    send(s, cmd.as_bytes()).unwrap();
    let mut o = String::new();
    while o.matches('\u{1}').count() < 2 {
        o += &String::from_utf8_lossy(&recv(s).unwrap().unwrap());
    }
    close_stream(s);
    o.lines().filter(|l| !l.starts_with('\u{1}')).collect::<Vec<_>>().join(" | ")
}

/// Réseaux différents : on ne connaît que l'identifiant du PC, et tout passe par le relais.
fn internet(c: &PairCode) {
    start(random_bytes(), None).unwrap();
    let t = Instant::now();
    let h = connect(&c.id.to_string(), "", 40000).unwrap();
    println!("    PC trouvé par internet en {} ms : {:?}", t.elapsed().as_millis(), path(h));
    ok(h, json!({"op": "pair", "secret": hex(&c.secret), "name": "Téléphone loin"}));
    let v = open(h, json!({"op": "video", "monitor": 0, "quality": "eco"}).to_string().as_bytes()).unwrap();
    let inp = open(h, json!({"op": "input"}).to_string().as_bytes()).unwrap();
    let (mut n, mut b, t) = (0, 0, Instant::now());
    while t.elapsed() < Duration::from_secs(10) {
        let f = recv(v).unwrap().unwrap();
        if f[0] == 1 {
            n += 1;
            b += f.len();
            send(v, &[0, f[2], f[3], f[4], f[5]]).unwrap();
        }
        send(inp, &[1, 0, (t.elapsed().as_millis() / 40) as u8, 0, 0x40, 0]).unwrap();
    }
    let p = path(h).unwrap();
    println!("    {n} images, {} Ko, chemin {p:?}", b / 1024);
    assert!(!p.0 && n >= 1, "devait passer par le relais");
    check("contrôle entre réseaux différents, par relais chiffré");
    close(h);
}

fn main() {
    if let Some(c) = std::env::args().position(|a| a == "--internet").and_then(|i| std::env::args().nth(i + 1)) {
        return internet(&PairCode::decode(&std::fs::read_to_string(c).unwrap()).unwrap());
    }
    let a: Vec<String> = std::env::args().collect();
    let c = PairCode::decode(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    let (id, addrs) = (c.id.to_string(), c.addrs.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(","));
    let windows = a.iter().any(|a| a == "--windows");

    // Un inconnu : tout sauf l'appairage est refusé, et un mauvais code aussi.
    start(random_bytes(), None).unwrap();
    for q in [json!({"op": "info"}), json!({"op": "pair", "secret": "00", "name": "Intrus"})] {
        let h = connect(&id, &addrs, 15000).unwrap();
        let r = open(h, q.to_string().as_bytes()).and_then(recv);
        let refused = match r {
            Ok(Some(d)) => serde_json::from_slice::<Value>(&d).unwrap()["ok"] == false,
            _ => true,
        };
        assert!(refused, "un inconnu a obtenu une réponse à {q}");
        std::thread::sleep(Duration::from_millis(600));
        assert!(path(h).is_none(), "connexion non coupée");
        assert!(close_reason(h).contains("pas autorisé"), "{}", close_reason(h));
    }
    check("appareils inconnus refusés");

    // Appairage, puis reconnexion sans code.
    let key = random_bytes();
    start(key, None).unwrap();
    let h = connect(&id, &addrs, 15000).unwrap();
    println!("    {}", ok(h, json!({"op": "pair", "secret": hex(&c.secret), "name": "Téléphone d'essai"})));
    close(h);
    let h = connect(&id, &addrs, 15000).unwrap();
    ok(h, json!({"op": "info"}));
    check("appairage et reconnexion par clé");
    start(random_bytes(), None).unwrap();
    let h2 = connect(&id, &addrs, 15000).unwrap();
    let r = open(h2, json!({"op": "pair", "secret": hex(&c.secret), "name": "Rejeu"}).to_string().as_bytes()).and_then(recv);
    let accepted = matches!(&r, Ok(Some(d)) if serde_json::from_slice::<Value>(d).unwrap()["ok"] == true);
    assert!(!accepted, "code réutilisé");
    check("un code ne sert qu'une fois");
    start(key, None).unwrap();
    let h = connect(&id, &addrs, 15000).unwrap();

    // Écran et souris en même temps.
    let v = open(h, json!({"op": "video", "monitor": 0, "quality": "auto"}).to_string().as_bytes()).unwrap();
    let inp = open(h, json!({"op": "input"}).to_string().as_bytes()).unwrap();
    recv(inp).unwrap();
    let mut dec = openh264::decoder::Decoder::new().unwrap();
    let (mut frames, mut bytes, mut cursor, mut size) = (0, 0usize, (0u16, 0u16), (0, 0));
    let mut rgb = vec![];
    let t = Instant::now();
    let mut step = 0u32;
    while t.elapsed() < Duration::from_secs(6) {
        let f = recv(v).unwrap().expect("flux vidéo coupé");
        match f[0] {
            1 => {
                frames += 1;
                bytes += f.len();
                let mut ack = vec![0u8];
                ack.extend(&f[2..6]);
                send(v, &ack).unwrap();
                size = (u16::from_be_bytes([f[6], f[7]]), u16::from_be_bytes([f[8], f[9]]));
                if frames == 1 {
                    assert_eq!(f[1], 1, "la première image doit être complète");
                    println!("    première image en {} ms", t.elapsed().as_millis());
                }
                if let Some(y) = dec.decode(&f[10..]).unwrap() {
                    let (w, h) = y.dimensions();
                    rgb.resize(w * h * 3, 0);
                    y.write_rgb8(&mut rgb);
                }
            }
            2 => cursor = (u16::from_be_bytes([f[1], f[2]]), u16::from_be_bytes([f[3], f[4]])),
            c => {
                assert_eq!(c, b'{', "message inconnu");
                panic!("{}", String::from_utf8_lossy(&f));
            }
        }
        // Une position différente à chaque message : le PC renvoie toujours quelque chose.
        step += 1;
        let x = 20000u16 + (step % 40) as u16 * 200;
        send(inp, &[1, 0, (x >> 8) as u8, x as u8, 0x60, 0]).unwrap();
    }
    println!("    {frames} images {size:?}, {} Ko en {:.1} s", bytes / 1024, t.elapsed().as_secs_f32());
    assert!(frames >= 1 && !rgb.is_empty());
    let colors: std::collections::HashSet<_> = rgb.chunks(3).map(|p| (p[0] / 16, p[1] / 16, p[2] / 16)).collect();
    println!("    couleurs distinctes : {}", colors.len());
    if let Some(p) = a.iter().find(|a| a.ends_with(".ppm")) {
        let mut o = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
        o.extend(&rgb);
        std::fs::write(p, o).unwrap();
    }
    check("diffusion de l'écran en H.264");
    assert!(cursor.0.abs_diff(24000) < 5000 && cursor.1.abs_diff(0x6000) < 200, "souris en {cursor:?}");
    check("souris");
    close_stream(v);
    close_stream(inp);

    // Terminal.
    let sh = open(h, json!({"op": "shell"}).to_string().as_bytes()).unwrap();
    let r: Value = serde_json::from_slice(&recv(sh).unwrap().unwrap()).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let cmd = if windows { "$x = 'é' + (20+22)\n\"résultat=$x\"" } else { "x=é$((20+22))\necho \"résultat=$x\"" };
    send(sh, cmd.as_bytes()).unwrap();
    let mut out = vec![];
    let t = Instant::now();
    loop {
        let s = String::from_utf8_lossy(&out).to_string();
        if s.find("résultat=é42").is_some_and(|i| s[i..].contains('\u{1}')) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(40), "terminal : {s:?}");
        out.extend(recv(sh).unwrap().unwrap_or_else(|| panic!("terminal fermé : {s:?}")));
    }
    close_stream(sh);
    check("terminal (accents, plusieurs lignes)");

    // Fichiers.
    let places = ok(h, json!({"op": "fs.places"}));
    println!("    {}", places.to_string().chars().take(300).collect::<String>());
    let base = std::env::temp_dir().canonicalize().unwrap().display().to_string().replace("\\\\?\\", "");
    let dir = format!("cmpc é {}", hex(&random_bytes::<3>()));
    ok(h, json!({"op": "fs.mkdir", "path": base, "name": dir}));
    let dp = std::path::Path::new(&base).join(&dir).display().to_string();
    let data: Vec<u8> = (0..5_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    for want in ["photo été.bin", "photo été (2).bin"] {
        let s = open(h, json!({"op": "fs.put", "path": dp, "name": "photo été.bin"}).to_string().as_bytes()).unwrap();
        recv(s).unwrap();
        for c in data.chunks(100_000) {
            send(s, c).unwrap();
        }
        send(s, &[]).unwrap();
        let r: Value = serde_json::from_slice(&recv(s).unwrap().unwrap()).unwrap();
        assert_eq!(r["name"], want);
        close_stream(s);
    }
    let sep = std::path::MAIN_SEPARATOR;
    let s = open(h, json!({"op": "fs.get", "path": format!("{dp}{sep}photo été.bin")}).to_string().as_bytes()).unwrap();
    let hd: Value = serde_json::from_slice(&recv(s).unwrap().unwrap()).unwrap();
    assert_eq!(hd["size"], data.len());
    let mut got = vec![];
    while let Some(d) = recv(s).unwrap() {
        if d.is_empty() {
            break;
        }
        got.extend(d);
    }
    assert!(got == data, "contenu différent");
    ok(h, json!({"op": "fs.rename", "path": format!("{dp}{sep}photo été.bin"), "name": "a.bin"}));
    assert_eq!(req(h, json!({"op": "fs.rename", "path": format!("{dp}{sep}a.bin"), "name": "../x"}))["ok"], false);
    assert_eq!(ok(h, json!({"op": "fs.list", "path": dp}))["items"].as_array().unwrap().len(), 2);
    ok(h, json!({"op": "fs.delete", "path": dp}));
    assert_eq!(req(h, json!({"op": "fs.list", "path": dp}))["ok"], false);
    check("fichiers : envoi, réception, renommage, suppression");

    ok(h, json!({"op": "clip.set", "text": "Bonjour é\n2e ligne"}));
    assert_eq!(ok(h, json!({"op": "clip.get"}))["text"].as_str().unwrap().replace("\r\n", "\n"), "Bonjour é\n2e ligne");
    check("presse-papiers");
    println!("    {}", ok(h, json!({"op": "stats"})));
    assert!(!ok(h, json!({"op": "proc.list"}))["items"].as_array().unwrap().is_empty());
    check("état du PC et processus");
    println!("    chemin réseau : {:?}", path(h));

    if windows {
        // Le terminal normal tourne dans le compte de la personne, jamais en SYSTEM.
        let who = shell(h, false, "whoami; ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')");
        println!("    terminal normal : {who:?}");
        assert!(!who.to_lowercase().contains("system"), "{who}");
        println!("    terminal administrateur : {:?}", shell(h, true, "whoami"));
        check("comptes du terminal");

        // Clavier : tape dans le Bloc-notes puis récupère le texte par Ctrl+A, Ctrl+C.
        ok(h, json!({"op": "clip.set", "text": "vide"}));
        let f = std::env::temp_dir().join("essai clavier.txt");
        std::fs::write(&f, "").unwrap();
        ok(h, json!({"op": "open", "target": f.display().to_string()}));
        std::thread::sleep(Duration::from_secs(6));
        let inp = open(h, json!({"op": "input"}).to_string().as_bytes()).unwrap();
        recv(inp).unwrap();
        let key = |vk: u8, d: u8| send(inp, &[5, 0, vk, d]).unwrap();
        send(inp, "\u{6}Été à Kinshasa, 25 € 😀".as_bytes()).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        for vk in [b'A', b'C'] {
            key(0x11, 1);
            key(vk, 1);
            key(vk, 0);
            key(0x11, 0);
            std::thread::sleep(Duration::from_millis(700));
        }
        let t = ok(h, json!({"op": "clip.get"}))["text"].as_str().unwrap().to_string();
        assert_eq!(t, "Été à Kinshasa, 25 € 😀");
        check("clavier (accents, symboles, raccourcis)");

        // Écran verrouillé : l'image doit continuer d'arriver.
        ok(h, json!({"op": "power", "action": "lock"}));
        std::thread::sleep(Duration::from_secs(5));
        println!("    verrouillé : {}", ok(h, json!({"op": "stats"}))["locked"]);
        let v = open(h, json!({"op": "video", "monitor": 0, "quality": "hd"}).to_string().as_bytes()).unwrap();
        let t = Instant::now();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        while t.elapsed() < Duration::from_secs(5) {
            let f = recv(v).unwrap().unwrap();
            if f[0] == 1 {
                if let Some(y) = dec.decode(&f[10..]).unwrap() {
                    let (w, h) = y.dimensions();
                    rgb.resize(w * h * 3, 0);
                    y.write_rgb8(&mut rgb);
                    let mut o = format!("P6 {w} {h} 255\n").into_bytes();
                    o.extend(&rgb);
                    std::fs::write("verrou.ppm", o).unwrap();
                }
                send(v, &[0, f[2], f[3], f[4], f[5]]).unwrap();
            } else {
                send(inp, &[1, 0, (t.elapsed().subsec_millis() / 4) as u8, 0, 0x40, 0]).unwrap();
            }
            send(inp, &[1, 0, 0x20 + (t.elapsed().subsec_millis() / 10) as u8, 0, 0x40, 0]).unwrap();
        }
        assert!(std::path::Path::new("verrou.ppm").exists());
        check("image de l'écran verrouillé");
    }
    close(h);
    println!("TOUT EST BON");
}
