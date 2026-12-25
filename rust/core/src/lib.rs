//! Couche réseau commune au PC (agent) et au téléphone.
//!
//! Chaque appareil possède une clé Ed25519. Une connexion est un canal QUIC / TLS 1.3 où les deux
//! côtés prouvent leur clé : l'identité ne dépend ni d'une adresse IP, ni d'un serveur, ni d'un
//! mot de passe. Les relais éventuels ne transportent que des octets déjà chiffrés.

use std::{net::SocketAddr, str::FromStr, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey,
    endpoint::{QuicTransportConfig, RecvStream, SendStream, presets},
};

pub use iroh;

pub const ALPN: &[u8] = b"control-my-pc/1";
/// Port UDP local par défaut du PC.
pub const DEFAULT_PORT: u16 = 47800;
/// Taille maximale d'une trame reçue.
pub const MAX_FRAME: usize = 8 * 1024 * 1024;
/// Codes de fermeture de connexion.
pub const CLOSE_OK: u32 = 0;
pub const CLOSE_UNAUTHORIZED: u32 = 401;
pub const CLOSE_PAUSED: u32 = 423;

pub async fn write_frame(s: &mut SendStream, data: &[u8]) -> Result<()> {
    if data.len() > MAX_FRAME {
        bail!("trame trop grande");
    }
    s.write_all(&(data.len() as u32).to_be_bytes()).await?;
    s.write_all(data).await?;
    Ok(())
}

/// Lit une trame ; `None` si l'autre côté a terminé proprement le flux.
pub async fn read_frame(r: &mut RecvStream, max: usize) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len[got..]).await? {
            Some(n) => got += n,
            None if got == 0 => return Ok(None),
            None => bail!("flux interrompu"),
        }
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > max.min(MAX_FRAME) {
        bail!("trame trop grande ({len} octets)");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.map_err(|e| anyhow!("{e}"))?;
    Ok(Some(buf))
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    use rand::TryRngCore;
    let mut b = [0u8; N];
    rand::rngs::OsRng.try_fill_bytes(&mut b).expect("générateur aléatoire du système");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Result<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        bail!("hexadécimal invalide");
    }
    (0..s.len()).step_by(2).map(|i| Ok(u8::from_str_radix(&s[i..i + 2], 16)?)).collect()
}

/// Comparaison en temps constant.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Contenu du QR code affiché par le PC : `CMPC1/<id>/<secret>/<ip:port,...>`.
#[derive(Debug, Clone, PartialEq)]
pub struct PairCode {
    pub id: EndpointId,
    pub secret: [u8; 16],
    pub addrs: Vec<SocketAddr>,
}

impl PairCode {
    pub fn encode(&self) -> String {
        let addrs: Vec<_> = self.addrs.iter().map(|a| a.to_string()).collect();
        format!("CMPC1/{}/{}/{}", self.id, hex(&self.secret), addrs.join(","))
    }

    pub fn decode(s: &str) -> Result<Self> {
        let p: Vec<&str> = s.trim().split('/').collect();
        if p.len() != 4 || p[0] != "CMPC1" {
            bail!("ce code n'est pas un code Control My PC");
        }
        Ok(Self {
            id: EndpointId::from_str(p[1]).map_err(|_| anyhow!("code incomplet ou abîmé"))?,
            secret: unhex(p[2])?.try_into().map_err(|_| anyhow!("code incomplet ou abîmé"))?,
            addrs: parse_addrs(p[3]),
        })
    }
}

pub fn parse_addrs(s: &str) -> Vec<SocketAddr> {
    s.split(',').filter_map(|a| a.trim().parse().ok()).collect()
}

/// Ouvre le point d'accès réseau. `port` = 0 : port libre.
pub async fn bind(key: [u8; 32], port: u16, relay: Option<&str>, accept: bool) -> Result<Endpoint> {
    let transport = QuicTransportConfig::builder()
        .keep_alive_interval(Duration::from_secs(4))
        .max_idle_timeout(Some(Duration::from_secs(20).try_into().unwrap()))
        .build();
    let make = |port: u16| -> Result<_> {
        let mut b = Endpoint::builder(presets::N0)
            .secret_key(SecretKey::from_bytes(&key))
            .transport_config(transport.clone());
        if accept {
            b = b.alpns(vec![ALPN.to_vec()]);
        }
        if let Some(r) = relay.filter(|r| !r.trim().is_empty()) {
            let url: RelayUrl = r.trim().parse().context("adresse de relais invalide")?;
            b = b.relay_mode(RelayMode::custom([url]));
        }
        // Essais : interdit toute liaison directe, comme entre deux réseaux fermés.
        if std::env::var_os("CMPC_RELAY_ONLY").is_some() {
            return Ok(b.clear_ip_transports());
        }
        if port != 0 {
            b = b.bind_addr(format!("0.0.0.0:{port}"))?;
        }
        Ok(b)
    };
    match make(port)?.bind().await {
        Ok(ep) => Ok(ep),
        Err(_) if port != 0 => Ok(make(0)?.bind().await?),
        Err(e) => Err(e.into()),
    }
}

pub fn endpoint_addr(id: EndpointId, addrs: &[SocketAddr]) -> EndpointAddr {
    addrs.iter().fold(EndpointAddr::new(id), |a, s| a.with_ip_addr(*s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_code_roundtrip() {
        let c = PairCode {
            id: SecretKey::from_bytes(&random_bytes()).public(),
            secret: random_bytes(),
            addrs: vec!["192.168.1.5:47800".parse().unwrap(), "[fe80::1]:47800".parse().unwrap()],
        };
        assert_eq!(PairCode::decode(&c.encode()).unwrap(), c);
        assert!(PairCode::decode("bonjour").is_err());
        assert!(PairCode::decode(&c.encode().replace("CMPC1", "CMPC9")).is_err());
        assert!(PairCode::decode(&c.encode()[..60]).is_err());
    }

    #[test]
    fn constant_time_eq() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}
