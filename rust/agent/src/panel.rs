//! Fenêtre du PC : installation, QR code, téléphones autorisés, réglages et activité.

use std::{cell::RefCell, rc::Rc, time::Duration};

use anyhow::{Result, anyhow};
use cmpc_core::{DEFAULT_PORT, PairCode, iroh::SecretKey, parse_addrs};
use slint::{ComponentHandle, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};

use crate::{data_dir, plat, state::{Store, now}};

slint::include_modules!();

/// Crée un code d'appairage neuf avec les adresses actuelles du PC.
pub fn pair_code(store: &Store) -> Result<(String, u64)> {
    let mut addrs = parse_addrs(&store.status().addrs);
    if addrs.is_empty() {
        addrs = sysinfo::Networks::new_with_refreshed_list()
            .iter()
            .flat_map(|(_, d)| d.ip_networks().iter().map(|i| i.addr).collect::<Vec<_>>())
            .filter(|a| a.is_ipv4() && !a.is_loopback())
            .map(|a| (a, DEFAULT_PORT).into())
            .collect();
    }
    addrs.truncate(4);
    let id = SecretKey::from_bytes(&store.key()?).public();
    let (secret, expires) = store.start_pairing()?;
    Ok((PairCode { id, secret, addrs }.encode(), expires))
}

fn qr(code: &str) -> Result<Image> {
    let q = qrcode::QrCode::with_error_correction_level(code, qrcode::EcLevel::L).map_err(|e| anyhow!("{e}"))?;
    let w = q.width();
    let mut b = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, w as u32);
    for (p, c) in b.make_mut_slice().iter_mut().zip(q.to_colors()) {
        let v = if c == qrcode::Color::Dark { 0 } else { 255 };
        *p = Rgb8Pixel::new(v, v, v);
    }
    Ok(Image::from_rgb8(b))
}

fn ago(t: u64) -> String {
    match now().saturating_sub(t) {
        0..60 => "à l'instant".into(),
        s @ 60..3600 => format!("il y a {} min", s / 60),
        s @ 3600..86400 => format!("il y a {} h", s / 3600),
        s => format!("il y a {} j", s / 86400),
    }
}

fn refresh(p: &Panel, store: &Store) {
    let st = store.status();
    let alive = now().saturating_sub(st.updated) < 8;
    let allow = store.config().allow;
    p.set_online(alive && allow);
    p.set_state_text(
        if !alive {
            "Démarrage du service…"
        } else if !allow {
            "Contrôle à distance désactivé"
        } else if st.online {
            "Joignable partout, par internet et en Wi-Fi local"
        } else {
            "Joignable en Wi-Fi local (pas d'accès au relais internet)"
        }
        .into(),
    );
    let phones: Vec<Phone> = store
        .devices()
        .into_iter()
        .map(|d| Phone {
            connected: alive && st.sessions.contains(&d.name),
            id: d.id.into(),
            name: d.name.into(),
            last: format!("Vu {}", ago(d.last)).into(),
        })
        .collect();
    p.set_phones(ModelRc::new(VecModel::from(phones)));
    let j: Vec<Entry> =
        store.journal(60).into_iter().map(|(t, w)| Entry { when: ago(t).into(), what: w.into() }).collect();
    p.set_journal(ModelRc::new(VecModel::from(j)));
}

#[cfg(windows)]
fn install_state() -> (bool, bool) {
    let i = crate::install::is_installed();
    (i, i && crate::install::needs_update())
}
#[cfg(not(windows))]
fn install_state() -> (bool, bool) {
    (std::env::var_os("CMPC_NOT_INSTALLED").is_none(), false)
}

fn do_install() -> Result<()> {
    #[cfg(windows)]
    return crate::install::install();
    #[cfg(not(windows))]
    Err(anyhow!("disponible sous Windows"))
}

pub fn run() -> Result<()> {
    // Rendu logiciel : fonctionne sur tous les PC, sans dépendre de la carte graphique.
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let p = Panel::new()?;
    p.set_pc_name(sysinfo::System::host_name().unwrap_or("Ce PC".into()).into());
    let (inst, upd) = install_state();
    p.set_installed(inst);
    p.set_update(upd);
    // Sans installation, on n'écrit rien sur le disque.
    let store = Rc::new(Store { dir: data_dir() });
    let current = Rc::new(RefCell::new((String::new(), 0u64)));

    let load = {
        let (w, store) = (p.as_weak(), store.clone());
        move || {
            let p = w.unwrap();
            let c = store.config();
            p.set_allow(c.allow);
            p.set_awake(c.keep_awake);
            refresh(&p, &store);
        }
    };
    load();

    p.on_install({
        let w = p.as_weak();
        move || {
            let p = w.unwrap();
            p.set_busy(true);
            p.set_error("".into());
            let w = w.clone();
            std::thread::spawn(move || {
                let r = do_install();
                let _ = slint::invoke_from_event_loop(move || {
                    let p = w.unwrap();
                    p.set_busy(false);
                    match r {
                        Ok(()) => {
                            p.set_installed(true);
                            p.set_update(false);
                            p.set_allow(true);
                            p.set_awake(true);
                        }
                        Err(e) => p.set_error(format!("L'installation a échoué. {e:#}").into()),
                    }
                });
            });
        }
    });
    p.on_start_pairing({
        let (w, store, cur) = (p.as_weak(), store.clone(), current.clone());
        move || {
            let p = w.unwrap();
            match pair_code(&store).and_then(|(c, x)| Ok((qr(&c)?, c, x))) {
                Ok((img, code, exp)) => {
                    p.set_qr(img);
                    p.set_countdown("Valable 10 minutes".into());
                    p.set_pairing(true);
                    p.set_error("".into());
                    *cur.borrow_mut() = (code, exp);
                }
                Err(e) => p.set_error(format!("{e:#}").into()),
            }
        }
    });
    p.on_stop_pairing({
        let (w, store) = (p.as_weak(), store.clone());
        move || {
            store.stop_pairing();
            w.unwrap().set_pairing(false);
        }
    });
    p.on_copy_code({
        let (w, cur) = (p.as_weak(), current.clone());
        move || {
            let r = plat::clip_set(&cur.borrow().0);
            w.unwrap().set_countdown(if r.is_ok() { "Code copié" } else { "Copie impossible, réessaie" }.into());
        }
    });
    p.on_remove({
        let (w, store) = (p.as_weak(), store.clone());
        move |id| {
            let name = store.device_name(&id);
            if store.remove_device(&id).is_ok() {
                store.log(&format!("Téléphone retiré : {name}"));
            }
            refresh(&w.unwrap(), &store);
        }
    });
    p.on_settings_changed({
        let (w, store) = (p.as_weak(), store.clone());
        move || {
            let p = w.unwrap();
            let mut c = store.config();
            (c.allow, c.keep_awake) = (p.get_allow(), p.get_awake());
            if let Err(e) = store.save_config(&c) {
                p.set_error(format!("Réglage non enregistré : {e}").into());
            }
            refresh(&p, &store);
        }
    });

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), {
        let (w, store, cur) = (p.as_weak(), store.clone(), current.clone());
        move || {
            let p = w.unwrap();
            if !p.get_installed() || p.get_update() {
                return;
            }
            if p.get_pairing() {
                if store.pairing_open() {
                    let left = cur.borrow().1.saturating_sub(now());
                    p.set_countdown(format!("Expire dans {}:{:02}", left / 60, left % 60).into());
                } else {
                    p.set_pairing(false);
                }
            }
            refresh(&p, &store);
        }
    });
    p.run()?;
    store.stop_pairing();
    Ok(())
}
