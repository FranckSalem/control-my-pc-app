//! Installation et désinstallation (droits administrateur requis).

use std::{ffi::OsString, fs, path::PathBuf, process::Command, time::Duration};

use anyhow::{Context, Result, bail};
use windows_service::{
    service::{
        ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl, ServiceFailureActions,
        ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceType,
    },
    service_manager::{ServiceManager, ServiceManagerAccess},
};

use crate::{data_dir, plat::NoWindow, service::NAME, state::Store};

const TITLE: &str = "Control My PC";
const UNINSTALL_KEY: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\ControlMyPC";

fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or("C:\\Program Files".into())).join("ControlMyPC")
}
pub fn exe() -> PathBuf {
    dir().join("ControlMyPC.exe")
}
fn shortcut() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or("C:\\ProgramData".into()))
        .join("Microsoft\\Windows\\Start Menu\\Programs\\Control My PC.lnk")
}

fn cmd(p: &str, a: &[&str]) -> Result<()> {
    let o = Command::new(p).args(a).no_window().output().with_context(|| p.to_string())?;
    if !o.status.success() {
        bail!("{p} : {}{}", String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

pub fn is_installed() -> bool {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| m.open_service(NAME, ServiceAccess::QUERY_STATUS))
        .is_ok()
}

/// Vrai si le programme lancé est une autre version que celle installée.
pub fn needs_update() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let same = |a: &PathBuf, b: &PathBuf| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy());
    !same(&me, &exe()) && fs::read(&me).ok() != fs::read(exe()).ok()
}

fn stop() -> Result<()> {
    let m = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let Ok(s) = m.open_service(NAME, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS) else { return Ok(()) };
    let _ = s.stop();
    for _ in 0..50 {
        if s.query_status()?.current_state == ServiceState::Stopped {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    bail!("le service ne s'arrête pas")
}

pub fn install() -> Result<()> {
    // Dossier de données réservé à SYSTEM (S-1-5-18) et aux administrateurs (S-1-5-32-544).
    let store = Store::new(data_dir())?;
    let data = data_dir().to_string_lossy().to_string();
    cmd("icacls", &[&data, "/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/T", "/Q"])?;
    store.key()?;

    fs::create_dir_all(dir())?;
    let me = std::env::current_exe()?;
    if !me.to_string_lossy().eq_ignore_ascii_case(&exe().to_string_lossy()) {
        stop()?;
        let mut last = Ok(0);
        for _ in 0..25 {
            last = fs::copy(&me, exe());
            if last.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        last.context("copie du programme (ferme les autres fenêtres Control My PC)")?;
    }

    let m = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let access = ServiceAccess::START | ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_STATUS;
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: TITLE.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe(),
        launch_arguments: vec![OsString::from("--service")],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let s = match m.open_service(NAME, access) {
        Ok(s) => {
            s.change_config(&info)?;
            s
        }
        Err(_) => m.create_service(&info, access)?,
    };
    s.set_description("Permet à tes téléphones autorisés de contrôler ce PC par une liaison chiffrée.")?;
    s.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(3600)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(5) }; 3]),
    })?;

    let e = exe().to_string_lossy().to_string();
    let prog = format!("program={e}");
    let _ = cmd("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Control My PC"]);
    cmd("netsh", &["advfirewall", "firewall", "add", "rule", "name=Control My PC", "dir=in", "action=allow", &prog, "protocol=udp", "profile=any"])?;

    let q = |s: &str| s.replace('\'', "''");
    let _ = cmd("powershell", &["-NoProfile", "-Command", &format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.Description='{TITLE}';$s.Save()",
        q(&shortcut().to_string_lossy()), q(&e))]);
    for (k, v) in [
        ("DisplayName", TITLE.to_string()),
        ("DisplayVersion", env!("CARGO_PKG_VERSION").into()),
        ("DisplayIcon", e.clone()),
        ("Publisher", "Franck Salem".into()),
        ("UninstallString", format!("\"{e}\" --uninstall")),
    ] {
        let _ = cmd("reg", &["add", UNINSTALL_KEY, "/v", k, "/t", "REG_SZ", "/d", &v, "/f"]);
    }
    if s.query_status()?.current_state != ServiceState::Running {
        s.start::<&str>(&[])?;
    }
    store.log(&format!("Installation de la version {}", env!("CARGO_PKG_VERSION")));
    Ok(())
}

pub fn uninstall() -> Result<()> {
    stop()?;
    let m = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    if let Ok(s) = m.open_service(NAME, ServiceAccess::DELETE) {
        s.delete()?;
    }
    let _ = cmd("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Control My PC"]);
    let _ = cmd("reg", &["delete", UNINSTALL_KEY, "/f"]);
    let _ = fs::remove_file(shortcut());
    let _ = fs::remove_dir_all(data_dir());
    // Le programme ne peut pas s'effacer lui-même pendant qu'il tourne.
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &format!(
            "Start-Sleep 3; Remove-Item -Recurse -Force -LiteralPath '{}'", dir().to_string_lossy().replace('\'', "''"))])
        .no_window()
        .spawn();
    Ok(())
}
