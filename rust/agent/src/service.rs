//! Service Windows : garde l'agent en marche, dès le démarrage du PC, dans la session visible.

use std::{ffi::OsString, sync::mpsc, time::Duration};

use anyhow::Result;
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

use crate::{data_dir, plat, state::Store};

pub const NAME: &str = "ControlMyPC";

define_windows_service!(ffi_main, service_main);

pub fn start() -> Result<()> {
    Ok(service_dispatcher::start(NAME, ffi_main)?)
}

fn service_main(_: Vec<OsString>) {
    if let Err(e) = run() {
        if let Ok(s) = Store::new(data_dir()) {
            s.log(&format!("Erreur du service : {e}"));
        }
    }
}

fn run() -> Result<()> {
    let store = Store::new(data_dir())?;
    let (tx, rx) = mpsc::channel();
    let h = service_control_handler::register(NAME, move |c| match c {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let status = |st, accept| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: st,
        controls_accepted: accept,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    };
    h.set_service_status(status(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN))?;

    let mut worker: Option<plat::Worker> = None;
    let mut pause = 0u32;
    while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_secs(1)) {
        let session = plat::active_session();
        if let Some(w) = &worker {
            if w.alive() && session == Some(w.session) {
                continue;
            }
            // Autre session affichée, ou agent arrêté : on le relance.
            if !w.alive() {
                store.log(&format!("Agent arrêté (code {:#x}), relance", w.exit_code()));
            }
            w.kill();
            worker = None;
            pause = 1;
        }
        if pause > 0 {
            pause -= 1;
            continue;
        }
        if let Some(s) = session {
            match plat::spawn_worker(s) {
                Ok(w) => worker = Some(w),
                Err(e) => {
                    store.log(&format!("Lancement impossible dans la session {s} : {e}"));
                    pause = 5;
                }
            }
        }
    }
    if let Some(w) = worker {
        w.kill();
    }
    h.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()))?;
    Ok(())
}
