//! Interface simple et bloquante : l'application l'appelle depuis ses fils de travail.

use std::{
    collections::HashMap,
    str::FromStr,
    sync::{Arc, LazyLock, Mutex, atomic::{AtomicI32, Ordering}},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use cmpc_core::{
    ALPN, CLOSE_PAUSED, CLOSE_UNAUTHORIZED, bind, endpoint_addr,
    iroh::{Endpoint, EndpointId, endpoint::{Connection, ConnectionError, RecvStream, SendStream}},
    parse_addrs, read_frame, write_frame,
};
use tokio::{runtime::Runtime, sync::{Mutex as AMutex, watch}};

pub struct Stream {
    send: AMutex<SendStream>,
    recv: AMutex<RecvStream>,
    closed: watch::Sender<bool>,
    conn: Connection,
}

static RT: LazyLock<Runtime> =
    LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build().unwrap());
static EP: Mutex<Option<Endpoint>> = Mutex::new(None);
static CONNS: LazyLock<Mutex<HashMap<i32, Connection>>> = LazyLock::new(Default::default);
static STREAMS: LazyLock<Mutex<HashMap<i32, Arc<Stream>>>> = LazyLock::new(Default::default);
static NEXT: AtomicI32 = AtomicI32::new(1);

/// (Re)démarre le point d'accès réseau du téléphone.
pub fn start(key: [u8; 32], relay: Option<&str>) -> Result<String> {
    let _g = RT.enter();
    if let Some(old) = EP.lock().unwrap().take() {
        CONNS.lock().unwrap().clear();
        RT.spawn(async move { old.close().await });
    }
    let ep = RT.block_on(bind(key, 0, relay, false))?;
    let id = ep.id().to_string();
    *EP.lock().unwrap() = Some(ep);
    Ok(id)
}

fn endpoint() -> Result<Endpoint> {
    EP.lock().unwrap().clone().context("réseau non démarré")
}

/// À appeler quand le téléphone change de réseau (Wi-Fi <-> données mobiles).
pub fn network_changed() {
    if let Ok(ep) = endpoint() {
        RT.spawn(async move { ep.network_change().await });
    }
}

pub fn connect(id: &str, addrs: &str, timeout_ms: u64) -> Result<i32> {
    let ep = endpoint()?;
    let id = EndpointId::from_str(id).map_err(|_| anyhow!("identifiant du PC invalide"))?;
    let addr = endpoint_addr(id, &parse_addrs(addrs));
    let conn = RT.block_on(async {
        match tokio::time::timeout(Duration::from_millis(timeout_ms), ep.connect(addr, ALPN)).await {
            Ok(Ok(c)) => Ok(c),
            _ => bail!("PC injoignable. Vérifie qu'il est allumé et connecté à internet."),
        }
    })?;
    let h = NEXT.fetch_add(1, Ordering::Relaxed);
    CONNS.lock().unwrap().insert(h, conn);
    Ok(h)
}

fn conn(h: i32) -> Result<Connection> {
    CONNS.lock().unwrap().get(&h).cloned().context("non connecté")
}

/// Raison lisible d'une coupure.
fn why(c: &Connection) -> anyhow::Error {
    match c.close_reason() {
        Some(ConnectionError::ApplicationClosed(a)) => {
            let code: u64 = a.error_code.into();
            if code == CLOSE_UNAUTHORIZED as u64 {
                return anyhow!("Ce téléphone n'est pas autorisé sur ce PC. Scanne un nouveau QR code.");
            }
            if code == CLOSE_PAUSED as u64 {
                return anyhow!("Le contrôle à distance est désactivé sur ce PC.");
            }
            anyhow!("Le PC a fermé la connexion")
        }
        Some(_) => anyhow!("Connexion perdue"),
        None => anyhow!("Canal fermé"),
    }
}

/// Ouvre un canal et envoie sa première trame (la demande).
pub fn open(h: i32, first: &[u8]) -> Result<i32> {
    let c = conn(h)?;
    let r = RT.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let (mut s, r) = c.open_bi().await?;
            write_frame(&mut s, first).await?;
            Ok::<_, anyhow::Error>((s, r))
        })
        .await?
    });
    let Ok((send, recv)) = r else { return Err(why(&c)) };
    let s = NEXT.fetch_add(1, Ordering::Relaxed);
    let st = Stream { send: AMutex::new(send), recv: AMutex::new(recv), closed: watch::channel(false).0, conn: c };
    STREAMS.lock().unwrap().insert(s, Arc::new(st));
    Ok(s)
}

fn stream(s: i32) -> Result<Arc<Stream>> {
    STREAMS.lock().unwrap().get(&s).cloned().context("Canal fermé")
}

pub fn send(s: i32, data: &[u8]) -> Result<()> {
    let st = stream(s)?;
    let mut closed = st.closed.subscribe();
    RT.block_on(async {
        let mut w = st.send.lock().await;
        tokio::select! {
            r = write_frame(&mut w, data) => r.map_err(|_| why(&st.conn)),
            _ = closed.wait_for(|c| *c) => bail!("Canal fermé"),
        }
    })
}

/// Trame suivante ; `None` quand le PC a terminé.
pub fn recv(s: i32) -> Result<Option<Vec<u8>>> {
    let st = stream(s)?;
    let mut closed = st.closed.subscribe();
    RT.block_on(async {
        let mut r = st.recv.lock().await;
        tokio::select! {
            f = read_frame(&mut r, cmpc_core::MAX_FRAME) => f.map_err(|_| why(&st.conn)),
            _ = closed.wait_for(|c| *c) => bail!("Canal fermé"),
        }
    })
}

pub fn close_stream(s: i32) {
    if let Some(st) = STREAMS.lock().unwrap().remove(&s) {
        let _ = st.closed.send(true);
        RT.spawn(async move {
            let _ = st.send.lock().await.finish();
            let _ = st.recv.lock().await.stop(0u32.into());
        });
    }
}

pub fn close(h: i32) {
    if let Some(c) = CONNS.lock().unwrap().remove(&h) {
        c.close(cmpc_core::CLOSE_OK.into(), b"fin");
    }
}

/// `None` si la connexion est tombée, sinon (direct ?, latence en ms, adresse).
pub fn path(h: i32) -> Option<(bool, u64, String)> {
    let c = conn(h).ok()?;
    if c.close_reason().is_some() {
        return None;
    }
    let paths = c.paths();
    let p = paths.iter().find(|p| p.is_selected()).or(paths.iter().next())?;
    Some((p.is_ip(), p.rtt().as_millis() as u64, format!("{:?}", p.remote_addr())))
}

pub fn close_reason(h: i32) -> String {
    conn(h).map(|c| why(&c).to_string()).unwrap_or_else(|e| e.to_string())
}
