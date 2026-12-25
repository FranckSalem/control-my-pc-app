#![cfg_attr(windows, windows_subsystem = "windows")]

mod fsops;
mod input;
mod panel;
#[cfg_attr(windows, path = "plat_windows.rs")]
#[cfg_attr(not(windows), path = "plat_linux.rs")]
mod plat;
mod server;
mod state;
mod video;

#[cfg(windows)]
mod install;
#[cfg(windows)]
mod service;

use std::path::PathBuf;

use anyhow::Result;
use state::Store;

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CMPC_DIR") {
        return d.into();
    }
    if cfg!(windows) {
        PathBuf::from(std::env::var_os("ProgramData").unwrap_or("C:\\ProgramData".into())).join("ControlMyPC")
    } else {
        PathBuf::from(std::env::var_os("HOME").unwrap_or("/tmp".into())).join(".control-my-pc")
    }
}

fn serve() -> Result<()> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let store = Store::new(data_dir())?;
    let s = store.clone();
    std::panic::set_hook(Box::new(move |i| s.log(&format!("Erreur interne : {i}"))));
    let r = tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(server::run(store.clone()));
    if let Err(e) = &r {
        store.log(&format!("Agent arrêté : {e}"));
    }
    r
}

/// Écrit le code d'appairage dans un fichier (usage en ligne de commande et essais automatiques).
fn pair_to_file(out: &str) -> Result<()> {
    let store = Store::new(data_dir())?;
    let (code, _) = panel::pair_code(&store)?;
    std::fs::write(out, code)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        #[cfg(windows)]
        Some("--service") => service::start(),
        #[cfg(windows)]
        Some("--install") => install::install(),
        #[cfg(windows)]
        Some("--uninstall") => install::uninstall(),
        Some("--worker") | Some("--serve") => serve(),
        Some("--pair") => pair_to_file(args.get(1).map(String::as_str).unwrap_or("code.txt")),
        _ => panel::run(),
    };
    if let Err(e) = r {
        if let Ok(s) = Store::new(data_dir()) {
            s.log(&format!("Erreur : {e:#}"));
        }
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}
