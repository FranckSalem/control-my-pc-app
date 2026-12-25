//! Réglages, appareils autorisés, appairage et journal. Tout est stocké dans un dossier réservé à
//! SYSTEM et aux administrateurs (voir `install`).

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use cmpc_core::{ct_eq, hex, random_bytes, unhex};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const PAIRING_SECONDS: u64 = 600;
const MAX_PAIRING_FAILURES: u32 = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Interrupteur général : faux = aucun téléphone ne peut se connecter.
    pub allow: bool,
    /// Empêche la mise en veille quand le PC est branché au secteur.
    pub keep_awake: bool,
    /// Relais personnel (facultatif).
    pub relay: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow: true, keep_awake: true, relay: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub added: u64,
    pub last: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pairing {
    secret: String,
    expires: u64,
    failures: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub id: String,
    pub addrs: String,
    pub online: bool,
    pub sessions: Vec<String>,
    pub version: String,
    pub updated: u64,
}

#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Store {
    pub fn new(dir: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir: dir.as_ref().to_path_buf() })
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&fs::read(self.dir.join(name)).ok()?).ok()
    }

    fn write<T: Serialize>(&self, name: &str, v: &T) -> Result<()> {
        let tmp = self.dir.join(format!("{name}.{}.tmp", hex(&random_bytes::<4>())));
        fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
        fs::rename(&tmp, self.dir.join(name)).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        Ok(())
    }

    /// Clé privée du PC, créée au premier démarrage.
    pub fn key(&self) -> Result<[u8; 32]> {
        let p = self.dir.join("pc.key");
        if let Ok(s) = fs::read_to_string(&p) {
            return unhex(s.trim())?.try_into().ok().context("clé du PC abîmée");
        }
        let k = random_bytes::<32>();
        fs::write(&p, hex(&k))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
        }
        Ok(k)
    }

    pub fn config(&self) -> Config {
        self.read("config.json").unwrap_or_default()
    }
    pub fn save_config(&self, c: &Config) -> Result<()> {
        self.write("config.json", c)
    }

    pub fn devices(&self) -> Vec<Device> {
        self.read("devices.json").unwrap_or_default()
    }
    pub fn is_allowed(&self, id: &str) -> bool {
        self.devices().iter().any(|d| d.id == id)
    }
    pub fn device_name(&self, id: &str) -> String {
        self.devices().into_iter().find(|d| d.id == id).map(|d| d.name).unwrap_or_default()
    }
    pub fn add_device(&self, id: &str, name: &str) -> Result<()> {
        let mut l = self.devices();
        l.retain(|d| d.id != id);
        let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
        l.push(Device { id: id.into(), name, added: now(), last: now() });
        self.write("devices.json", &l)
    }
    pub fn remove_device(&self, id: &str) -> Result<()> {
        let mut l = self.devices();
        l.retain(|d| d.id != id);
        self.write("devices.json", &l)
    }
    pub fn touch_device(&self, id: &str) {
        let mut l = self.devices();
        if let Some(d) = l.iter_mut().find(|d| d.id == id) {
            d.last = now();
            let _ = self.write("devices.json", &l);
        }
    }

    /// Ouvre un appairage : secret de 128 bits, valable dix minutes, une seule fois.
    pub fn start_pairing(&self) -> Result<([u8; 16], u64)> {
        let secret = random_bytes::<16>();
        let expires = now() + PAIRING_SECONDS;
        self.write("pairing.json", &Pairing { secret: hex(&secret), expires, failures: 0 })?;
        Ok((secret, expires))
    }
    pub fn stop_pairing(&self) {
        let _ = fs::remove_file(self.dir.join("pairing.json"));
    }
    pub fn pairing_open(&self) -> bool {
        self.read::<Pairing>("pairing.json").is_some_and(|p| p.expires > now())
    }
    /// Vérifie et consomme le secret d'appairage.
    pub fn try_pair(&self, secret_hex: &str) -> bool {
        let Some(mut p) = self.read::<Pairing>("pairing.json") else { return false };
        if p.expires <= now() {
            self.stop_pairing();
            return false;
        }
        if ct_eq(p.secret.as_bytes(), secret_hex.as_bytes()) {
            self.stop_pairing();
            return true;
        }
        p.failures += 1;
        if p.failures >= MAX_PAIRING_FAILURES {
            self.stop_pairing();
        } else {
            let _ = self.write("pairing.json", &p);
        }
        false
    }

    pub fn status(&self) -> Status {
        self.read("status.json").unwrap_or_default()
    }
    pub fn save_status(&self, s: &Status) {
        let _ = self.write("status.json", s);
    }

    pub fn log(&self, line: &str) {
        let p = self.dir.join("journal.log");
        if fs::metadata(&p).is_ok_and(|m| m.len() > 512 * 1024) {
            let _ = fs::rename(&p, self.dir.join("journal.ancien.log"));
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{}\t{}", now(), line.replace(['\n', '\r', '\t'], " "));
        }
    }
    /// Dernières lignes du journal, la plus récente en premier.
    pub fn journal(&self, n: usize) -> Vec<(u64, String)> {
        let s = fs::read_to_string(self.dir.join("journal.log")).unwrap_or_default();
        s.lines()
            .rev()
            .take(n)
            .filter_map(|l| l.split_once('\t').and_then(|(t, m)| Some((t.parse().ok()?, m.to_string()))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(n: &str) -> Store {
        let d = std::env::temp_dir().join(format!("cmpc-test-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        Store::new(d).unwrap()
    }

    #[test]
    fn pairing_is_single_use() {
        let s = store("once");
        assert!(!s.try_pair("00"));
        let (sec, _) = s.start_pairing().unwrap();
        assert!(s.try_pair(&hex(&sec)));
        assert!(!s.try_pair(&hex(&sec)), "un code ne sert qu'une fois");
    }

    #[test]
    fn pairing_closes_after_failures() {
        let s = store("fail");
        let (sec, _) = s.start_pairing().unwrap();
        for _ in 0..MAX_PAIRING_FAILURES {
            assert!(!s.try_pair("00112233445566778899aabbccddeeff"));
        }
        assert!(!s.try_pair(&hex(&sec)));
    }

    #[test]
    fn pairing_expires() {
        let s = store("exp");
        let (sec, _) = s.start_pairing().unwrap();
        s.write("pairing.json", &Pairing { secret: hex(&sec), expires: now() - 1, failures: 0 }).unwrap();
        assert!(!s.try_pair(&hex(&sec)));
    }

    #[test]
    fn devices_and_key() {
        let s = store("dev");
        assert_eq!(s.key().unwrap(), s.key().unwrap());
        s.add_device("a", "Tel\u{7} 1").unwrap();
        s.add_device("b", "Tel 2").unwrap();
        assert!(s.is_allowed("a") && s.device_name("a") == "Tel 1");
        s.remove_device("a").unwrap();
        assert!(!s.is_allowed("a") && s.is_allowed("b"));
    }
}
