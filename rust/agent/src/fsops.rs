//! Explorateur de fichiers et transferts.

use std::{fs, path::{Path, PathBuf}, time::UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use cmpc_core::{hex, iroh::endpoint::{RecvStream, SendStream}, random_bytes, read_frame, write_frame};
use serde_json::{Value, json};

use crate::plat;

const CHUNK: usize = 128 * 1024;

/// Chemin reçu du téléphone : toujours absolu.
fn path(v: &Value, k: &str) -> Result<PathBuf> {
    let p = PathBuf::from(v[k].as_str().context("chemin manquant")?);
    if !p.is_absolute() {
        bail!("chemin incomplet");
    }
    Ok(p)
}

/// Un nom simple, sans séparateur ni caractère interdit par Windows.
fn name(v: &Value, k: &str) -> Result<String> {
    let n = v[k].as_str().context("nom manquant")?.trim();
    if n.is_empty() || n == "." || n == ".." || n.chars().any(|c| "/\\:*?\"<>|".contains(c) || c.is_control()) {
        bail!("nom de fichier invalide");
    }
    Ok(n.to_string())
}

fn is_root(p: &Path) -> bool {
    p.parent().is_none()
}

pub fn places() -> Value {
    let mut v = vec![];
    if let Some(h) = plat::home_dir() {
        v.push(json!({"name": "Dossier personnel", "path": h, "kind": "home"}));
        for (dir, label, kind) in [
            ("Desktop", "Bureau", "desktop"),
            ("Documents", "Documents", "documents"),
            ("Downloads", "Téléchargements", "downloads"),
            ("Pictures", "Images", "pictures"),
            ("Music", "Musique", "music"),
            ("Videos", "Vidéos", "videos"),
        ] {
            // OneDrive déplace parfois le Bureau, les Documents et les Images.
            let p = [h.join("OneDrive").join(dir), h.join("OneDrive").join(label), h.join(dir)];
            if let Some(p) = p.into_iter().find(|p| p.is_dir()) {
                v.push(json!({"name": label, "path": p, "kind": kind}));
            }
        }
    }
    for d in sysinfo::Disks::new_with_refreshed_list().iter() {
        let label = d.name().to_string_lossy();
        let mp = d.mount_point();
        let name = if cfg!(windows) && !label.is_empty() {
            format!("{} ({})", label, mp.display().to_string().trim_end_matches('\\'))
        } else {
            mp.display().to_string()
        };
        v.push(json!({"name": name, "path": mp, "kind": "drive", "total": d.total_space(), "free": d.available_space()}));
    }
    json!({ "places": v })
}

fn list(v: &Value) -> Result<Value> {
    let dir = path(v, "path")?;
    let mut items = vec![];
    for e in fs::read_dir(&dir)? {
        let Ok(e) = e else { continue };
        // `metadata` suit les raccourcis de dossier ; à défaut on prend l'entrée elle-même.
        let Ok(m) = fs::metadata(e.path()).or_else(|_| e.metadata()) else { continue };
        let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
        items.push(json!({
            "name": e.file_name().to_string_lossy(), "dir": m.is_dir(),
            "size": if m.is_dir() { 0 } else { m.len() }, "time": t.unwrap_or(0), "hidden": plat::is_hidden(&e.path(), &m),
        }));
        if items.len() >= 20_000 {
            break;
        }
    }
    Ok(json!({ "path": dir, "parent": dir.parent(), "items": items }))
}

pub fn request(op: &str, v: &Value) -> Result<Value> {
    match op {
        "fs.places" => return Ok(places()),
        "fs.list" => return list(v),
        "fs.mkdir" => fs::create_dir(path(v, "path")?.join(name(v, "name")?))?,
        "fs.rename" => {
            let p = path(v, "path")?;
            let to = p.parent().context("impossible de renommer un disque")?.join(name(v, "name")?);
            if to.exists() && !to.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy()) {
                bail!("ce nom existe déjà");
            }
            fs::rename(&p, to)?;
        }
        "fs.delete" => {
            let p = path(v, "path")?;
            if is_root(&p) {
                bail!("impossible de supprimer un disque");
            }
            let m = fs::symlink_metadata(&p)?;
            if m.is_dir() { fs::remove_dir_all(&p)? } else { fs::remove_file(&p)? }
        }
        _ => return Err(anyhow!("commande inconnue")),
    }
    Ok(json!({}))
}

/// PC -> téléphone : une trame JSON puis le contenu par morceaux.
pub async fn download(v: &Value, send: &mut SendStream) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let p = path(v, "path")?;
    let mut f = tokio::fs::File::open(&p).await?;
    let m = f.metadata().await?;
    if m.is_dir() {
        bail!("un dossier ne peut pas être téléchargé");
    }
    write_frame(send, json!({"ok": true, "size": m.len()}).to_string().as_bytes()).await?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        write_frame(send, &buf[..n]).await?;
    }
    write_frame(send, &[]).await?; // trame vide = fichier complet
    Ok(())
}

/// Téléphone -> PC : écrit à côté puis renomme, pour ne jamais laisser un fichier à moitié copié.
pub async fn upload(v: &Value, send: &mut SendStream, recv: &mut RecvStream) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let dir = path(v, "path")?;
    let n = name(v, "name")?;
    if !dir.is_dir() {
        bail!("dossier introuvable");
    }
    let tmp = dir.join(format!(".{}.cmpc-part", hex(&random_bytes::<6>())));
    let mut f = tokio::fs::File::create(&tmp).await?;
    let copy = async {
        write_frame(send, br#"{"ok":true}"#).await?;
        let mut total = 0u64;
        loop {
            match read_frame(recv, 4 * 1024 * 1024).await? {
                Some(d) if d.is_empty() => break,
                Some(d) => {
                    f.write_all(&d).await?;
                    total += d.len() as u64;
                }
                None => bail!("envoi interrompu"),
            }
        }
        f.flush().await?;
        f.sync_all().await?;
        Ok(total)
    };
    let done = copy.await;
    drop(f);
    let total = match done {
        Ok(t) => t,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let dest = free_name(&dir, &n);
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    let last = dest.file_name().unwrap_or_default().to_string_lossy().to_string();
    write_frame(send, json!({"ok": true, "name": last, "size": total}).to_string().as_bytes()).await
}

/// `photo.jpg` -> `photo (2).jpg` si le nom est pris : on n'écrase jamais.
fn free_name(dir: &Path, n: &str) -> PathBuf {
    let p = Path::new(n);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut dest = dir.join(n);
    let mut i = 2;
    while dest.exists() {
        dest = dir.join(format!("{stem} ({i}){ext}"));
        i += 1;
    }
    dest
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_names_and_paths() {
        for n in ["", "..", "a/b", "a\\b", "C:x", "a\u{0}"] {
            assert!(name(&json!({ "n": n }), "n").is_err(), "{n:?}");
        }
        assert!(name(&json!({"n": "été 2026.pdf"}), "n").is_ok());
        assert!(path(&json!({"p": "relatif"}), "p").is_err());
    }
}
