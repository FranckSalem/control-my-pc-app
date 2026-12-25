//! Écran, souris, clavier, presse-papiers et sessions Windows.

use std::{
    ffi::c_void,
    fs::{self, File},
    io::{Read, Write},
    mem::{size_of, zeroed},
    os::windows::{fs::MetadataExt, io::FromRawHandle},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    sync::{Mutex, OnceLock, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, *}, Gdi::*},
        Security::*,
        Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN,
        System::{
            DataExchange::*, Environment::*, LibraryLoader::GetModuleHandleW, Memory::*, Pipes::CreatePipe, Power::*,
            RemoteDesktop::*, StationsAndDesktops::*, Threading::*,
        },
        UI::{Input::KeyboardAndMouse::*, Shell::GetUserProfileDirectoryW, WindowsAndMessaging::*},
    },
    core::{BOOL, Interface, PCWSTR, PWSTR, w},
};

use crate::input::Input;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

// ---------------------------------------------------------------- bureaux et écrans

fn input_desktop() -> Option<(HDESK, String)> {
    unsafe {
        let d = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0)).ok()?;
        let mut b = [0u16; 128];
        let ok = GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(b.as_mut_ptr() as _), 256, None);
        if ok.is_err() {
            let _ = CloseDesktop(d);
            return None;
        }
        Some((d, from_wide(&b)))
    }
}

/// Fait suivre au fil courant le bureau visible : normal, verrouillage ou autorisation (UAC).
#[derive(Default)]
pub struct DesktopGuard {
    cur: Option<(isize, String)>,
}
impl DesktopGuard {
    /// Vrai si le bureau visible vient de changer.
    pub fn attach(&mut self) -> bool {
        let Some((d, name)) = input_desktop() else { return false };
        unsafe {
            if self.cur.as_ref().is_some_and(|c| c.1 == name) || SetThreadDesktop(d).is_err() {
                let _ = CloseDesktop(d);
                return false;
            }
            if let Some((old, _)) = self.cur.replace((d.0 as isize, name)) {
                let _ = CloseDesktop(HDESK(old as _));
            }
        }
        true
    }
}

pub fn is_locked() -> bool {
    match input_desktop() {
        Some((d, n)) => {
            let _ = unsafe { CloseDesktop(d) };
            !n.eq_ignore_ascii_case("Default")
        }
        None => true,
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub primary: bool,
    device: String,
}

/// Écrans connectés, le principal en premier.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        unsafe {
            let mut i: MONITORINFOEXW = zeroed();
            i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(m, &mut i as *mut _ as *mut MONITORINFO).as_bool() {
                let r = i.monitorInfo.rcMonitor;
                (*(out.0 as *mut Vec<Monitor>)).push(Monitor {
                    x: r.left,
                    y: r.top,
                    w: (r.right - r.left) as u32,
                    h: (r.bottom - r.top) as u32,
                    primary: i.monitorInfo.dwFlags & 1 != 0,
                    device: from_wide(&i.szDevice),
                });
            }
        }
        true.into()
    }
    let mut v: Vec<Monitor> = vec![];
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize)) };
    v.sort_by_key(|m| (!m.primary, m.x, m.y));
    v
}

// ---------------------------------------------------------------- capture

#[derive(Default)]
pub struct Frame {
    pub data: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

struct Gdi {
    screen: HDC,
    mem: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}
impl Gdi {
    fn new(m: &Monitor) -> Result<Self> {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                bail!("écran indisponible");
            }
            let mem = CreateCompatibleDC(Some(screen));
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: m.w as i32,
                biHeight: -(m.h as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut bits: *mut c_void = null_mut();
            let bmp = match CreateDIBSection(Some(mem), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    return Err(e.into());
                }
            };
            let old = SelectObject(mem, bmp.into());
            Ok(Self { screen, mem, bmp, old, bits: bits as _ })
        }
    }
    fn grab(&mut self, m: &Monitor, f: &mut Frame) -> Result<bool> {
        unsafe {
            BitBlt(self.mem, 0, 0, m.w as i32, m.h as i32, Some(self.screen), m.x, m.y, SRCCOPY)?;
            let _ = GdiFlush();
            let src = std::slice::from_raw_parts(self.bits, (m.w * m.h * 4) as usize);
            if f.w == m.w && f.h == m.h && f.data == src {
                return Ok(false);
            }
            f.data.clear();
            f.data.extend_from_slice(src);
            (f.w, f.h) = (m.w, m.h);
            Ok(true)
        }
    }
}
impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}

struct Dxgi {
    ctx: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
}
impl Dxgi {
    fn new(m: &Monitor) -> Result<Self> {
        unsafe {
            let fac: IDXGIFactory1 = CreateDXGIFactory1()?;
            for a in 0.. {
                let ad = fac.EnumAdapters1(a)?; // erreur = plus de carte graphique : on passe à GDI
                for o in 0.. {
                    let Ok(out) = ad.EnumOutputs(o) else { break };
                    let d = out.GetDesc()?;
                    if from_wide(&d.DeviceName) != m.device {
                        continue;
                    }
                    if d.Rotation != DXGI_MODE_ROTATION_IDENTITY && d.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                        bail!("écran pivoté");
                    }
                    let (mut dev, mut ctx) = (None, None);
                    D3D11CreateDevice(
                        &ad.cast::<IDXGIAdapter>()?,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut dev),
                        None,
                        Some(&mut ctx),
                    )?;
                    let (dev, ctx) = (dev.context("D3D11")?, ctx.context("D3D11")?);
                    let dup = out.cast::<IDXGIOutput1>()?.DuplicateOutput(&dev)?;
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: m.w,
                        Height: m.h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut t = None;
                    dev.CreateTexture2D(&desc, None, Some(&mut t))?;
                    return Ok(Self { ctx, dup, staging: t.context("D3D11")? });
                }
            }
            bail!("écran introuvable")
        }
    }
    fn grab(&mut self, m: &Monitor, f: &mut Frame) -> Result<bool> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match self.dup.AcquireNextFrame(0, &mut info, &mut res) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                r => r?,
            }
            let done = (|| -> Result<bool> {
                if info.LastPresentTime == 0 {
                    return Ok(false); // seul le curseur a bougé
                }
                let tex: ID3D11Texture2D = res.context("image vide")?.cast()?;
                self.ctx.CopyResource(&self.staging, &tex);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let row = m.w as usize * 4;
                f.data.resize(row * m.h as usize, 0);
                for (y, d) in f.data.chunks_exact_mut(row).enumerate() {
                    let s = (map.pData as *const u8).add(y * map.RowPitch as usize);
                    d.copy_from_slice(std::slice::from_raw_parts(s, row));
                }
                self.ctx.Unmap(&self.staging, 0);
                (f.w, f.h) = (m.w, m.h);
                Ok(true)
            })();
            let _ = self.dup.ReleaseFrame();
            done
        }
    }
}

pub struct Capturer {
    m: Monitor,
    dxgi: Option<Dxgi>,
    gdi: Option<Gdi>,
    first: bool,
    polls: u32,
}
impl Capturer {
    pub fn new(i: usize) -> Result<Self> {
        let l = monitors();
        let m = l.get(i).or(l.first()).cloned().context("aucun écran détecté")?;
        let dxgi = Dxgi::new(&m).ok();
        Ok(Self { gdi: Some(Gdi::new(&m)?), m, dxgi, first: true, polls: 0 })
    }
    pub fn monitor(&self) -> &Monitor {
        &self.m
    }
    pub fn grab(&mut self, f: &mut Frame) -> Result<bool> {
        self.polls += 1;
        // Définition ou disposition modifiée : on repart de zéro.
        if self.polls % 30 == 0 && !monitors().iter().any(|n| (n.x, n.y, n.w, n.h) == (self.m.x, self.m.y, self.m.w, self.m.h)) {
            bail!("disposition des écrans modifiée");
        }
        // GDI garantit une première image complète, même si rien ne bouge.
        if std::mem::take(&mut self.first) || self.dxgi.is_none() {
            let r = self.gdi.as_mut().context("GDI")?.grab(&self.m, f)?;
            if self.dxgi.is_some() {
                self.gdi = None;
                return Ok(true);
            }
            return Ok(r);
        }
        self.dxgi.as_mut().unwrap().grab(&self.m, f)
    }
    pub fn kind(&self) -> &'static str {
        if self.dxgi.is_some() { "DXGI" } else { "GDI" }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub shape: u8,
    pub visible: bool,
}

pub fn cursor(m: &Monitor) -> Cursor {
    static SHAPES: OnceLock<Vec<isize>> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| unsafe {
        [IDC_ARROW, IDC_IBEAM, IDC_HAND, IDC_SIZEWE, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZENESW, IDC_SIZEALL, IDC_WAIT]
            .iter()
            .map(|i| LoadCursorW(None, *i).map(|c| c.0 as isize).unwrap_or(0))
            .collect()
    });
    let mut i = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    let ok = unsafe { GetCursorInfo(&mut i) }.is_ok();
    let (dx, dy) = (i.ptScreenPos.x - m.x, i.ptScreenPos.y - m.y);
    let inside = dx >= 0 && dy >= 0 && dx < m.w as i32 && dy < m.h as i32;
    let n = |v: i32, t: u32| (v.clamp(0, t as i32 - 1) as i64 * 65535 / (t as i64 - 1).max(1)) as u16;
    Cursor {
        x: n(dx, m.w),
        y: n(dy, m.h),
        shape: shapes.iter().position(|s| *s == i.hCursor.0 as isize).unwrap_or(0) as u8,
        visible: ok && inside && i.flags == CURSOR_SHOWING,
    }
}

// ---------------------------------------------------------------- souris et clavier

pub struct Injector {
    desk: DesktopGuard,
    mons: Vec<Monitor>,
    age: u32,
}
impl Injector {
    pub fn new() -> Self {
        Self { desk: Default::default(), mons: monitors(), age: 0 }
    }
    pub fn apply(&mut self, i: &Input) {
        self.desk.attach();
        self.age += 1;
        if self.age % 200 == 0 {
            self.mons = monitors();
        }
        let mut v: Vec<INPUT> = vec![];
        match i {
            Input::Move { monitor, x, y } => {
                let Some(m) = self.mons.get(*monitor as usize).or(self.mons.first()) else { return };
                let (vx, vy, vw, vh) = unsafe {
                    (
                        GetSystemMetrics(SM_XVIRTUALSCREEN) as i64,
                        GetSystemMetrics(SM_YVIRTUALSCREEN) as i64,
                        GetSystemMetrics(SM_CXVIRTUALSCREEN) as i64,
                        GetSystemMetrics(SM_CYVIRTUALSCREEN) as i64,
                    )
                };
                let px = m.x as i64 + (*x as i64 * (m.w as i64 - 1) + 32767) / 65535;
                let py = m.y as i64 + (*y as i64 * (m.h as i64 - 1) + 32767) / 65535;
                // Vise le centre du pixel pour ne pas dériver d'un point à l'arrondi.
                let ax = ((px - vx) * 65536 + 32768) / vw.max(1);
                let ay = ((py - vy) * 65536 + 32768) / vh.max(1);
                v.push(mouse(ax as i32, ay as i32, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK));
            }
            Input::Button { button, down } => {
                let f = match (button, down) {
                    (0, true) => MOUSEEVENTF_LEFTDOWN,
                    (0, false) => MOUSEEVENTF_LEFTUP,
                    (1, true) => MOUSEEVENTF_RIGHTDOWN,
                    (1, false) => MOUSEEVENTF_RIGHTUP,
                    (_, true) => MOUSEEVENTF_MIDDLEDOWN,
                    (_, false) => MOUSEEVENTF_MIDDLEUP,
                };
                v.push(mouse(0, 0, 0, f));
            }
            Input::Wheel { dx, dy } => {
                if *dy != 0 {
                    v.push(mouse(0, 0, *dy as i32, MOUSEEVENTF_WHEEL));
                }
                if *dx != 0 {
                    v.push(mouse(0, 0, *dx as i32, MOUSEEVENTF_HWHEEL));
                }
            }
            Input::Key { vk, down } => v.push(key(*vk, *down)),
            Input::Text(t) => {
                for c in t.chars() {
                    match c {
                        '\r' => {}
                        '\n' => v.extend([key(0x0d, true), key(0x0d, false)]),
                        '\t' => v.extend([key(0x09, true), key(0x09, false)]),
                        c => {
                            for u in c.encode_utf16(&mut [0; 2]) {
                                v.extend([kbd(0, *u, KEYEVENTF_UNICODE), kbd(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
                            }
                        }
                    }
                }
            }
        }
        unsafe { SendInput(&v, size_of::<INPUT>() as i32) };
    }
}
fn mouse(dx: i32, dy: i32, data: i32, f: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: f, time: 0, dwExtraInfo: 0 } },
    }
}
fn kbd(vk: u16, scan: u16, f: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: f, time: 0, dwExtraInfo: 0 } },
    }
}
fn key(vk: u16, down: bool) -> INPUT {
    let mut f = KEYBD_EVENT_FLAGS(0);
    // Touches « étendues » : flèches, Inser..Suppr, Windows, menu, Ctrl/Alt droits, multimédia.
    if matches!(vk, 0x21..=0x28 | 0x2c..=0x2e | 0x5b..=0x5d | 0x6f | 0x90 | 0xa3 | 0xa5 | 0xa6..=0xb7) {
        f |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        f |= KEYEVENTF_KEYUP;
    }
    kbd(vk, unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16, f)
}

// ---------------------------------------------------------------- presse-papiers

const CF_UNICODETEXT: u32 = 13;

fn with_clipboard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    for _ in 0..20 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            let r = f();
            let _ = unsafe { CloseClipboard() };
            return r;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    bail!("le presse-papiers du PC est occupé, réessaie")
}
pub fn clip_get() -> Result<String> {
    with_clipboard(|| unsafe {
        let Ok(h) = GetClipboardData(CF_UNICODETEXT) else { return Ok(String::new()) };
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return Ok(String::new());
        }
        let s = from_wide(std::slice::from_raw_parts(p, GlobalSize(g) / 2));
        let _ = GlobalUnlock(g);
        Ok(s)
    })
}
pub fn clip_set(t: &str) -> Result<()> {
    let d = wide(&t.replace("\r\n", "\n").replace('\n', "\r\n"));
    with_clipboard(|| unsafe {
        EmptyClipboard()?;
        let g = GlobalAlloc(GMEM_MOVEABLE, d.len() * 2)?;
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            bail!("mémoire insuffisante");
        }
        p.copy_from_nonoverlapping(d.as_ptr(), d.len());
        let _ = GlobalUnlock(g);
        SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0)))?;
        Ok(())
    })
}

// ---------------------------------------------------------------- session et utilisateur

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

fn session() -> u32 {
    unsafe { WTSGetActiveConsoleSessionId() }
}

fn user_token() -> Option<Handle> {
    let mut t = HANDLE::default();
    unsafe { WTSQueryUserToken(session(), &mut t) }.ok()?;
    Some(Handle(t))
}

fn token_info<T: Default>(t: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Option<T> {
    let mut v = T::default();
    let mut n = 0;
    unsafe { GetTokenInformation(t, class, Some(&mut v as *mut _ as _), size_of::<T>() as u32, &mut n) }.ok()?;
    Some(v)
}

fn admin_token() -> Result<Handle> {
    let t = user_token().context("aucune session Windows n'est ouverte")?;
    if token_info::<TOKEN_ELEVATION>(t.0, TokenElevation).is_some_and(|e| e.TokenIsElevated != 0) {
        return Ok(t);
    }
    let l: TOKEN_LINKED_TOKEN =
        token_info(t.0, TokenLinkedToken).context("ce compte Windows n'est pas administrateur")?;
    let l = Handle(l.LinkedToken);
    if !token_info::<TOKEN_ELEVATION>(l.0, TokenElevation).is_some_and(|e| e.TokenIsElevated != 0) {
        bail!("ce compte Windows n'est pas administrateur");
    }
    Ok(l)
}

/// Vrai quand on tourne sous le compte SYSTEM (cas normal, lancé par le service).
fn is_system() -> bool {
    std::env::var("USERPROFILE").is_ok_and(|p| p.to_lowercase().contains("systemprofile"))
}

struct Spawned {
    process: Handle,
    pid: u32,
}

fn create(token: Option<&Handle>, cmd: &str, si: &mut STARTUPINFOW, inherit: bool, cwd: Option<&Path>) -> Result<Spawned> {
    unsafe {
        let mut desk = wide("winsta0\\default");
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = PWSTR(desk.as_mut_ptr());
        let mut env: *mut c_void = null_mut();
        if let Some(t) = token {
            CreateEnvironmentBlock(&mut env, Some(t.0), false)?;
        }
        let mut c = wide(cmd);
        let dir = cwd.map(|d| wide(&d.to_string_lossy()));
        let mut pi = PROCESS_INFORMATION::default();
        let r = CreateProcessAsUserW(
            token.map(|t| t.0),
            PCWSTR::null(),
            Some(PWSTR(c.as_mut_ptr())),
            None,
            None,
            inherit,
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            (!env.is_null()).then_some(env as *const c_void),
            dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
            si,
            &mut pi,
        );
        if !env.is_null() {
            let _ = DestroyEnvironmentBlock(env);
        }
        r?;
        let _ = CloseHandle(pi.hThread);
        Ok(Spawned { process: Handle(pi.hProcess), pid: pi.dwProcessId })
    }
}

/// Jeton à utiliser pour agir au nom de la personne connectée. `None` = déjà dans son compte.
fn acting_token() -> Result<Option<Handle>> {
    match user_token() {
        Some(t) => Ok(Some(t)),
        None if is_system() => bail!("aucune session Windows n'est ouverte : connecte-toi d'abord depuis l'écran"),
        None => Ok(None),
    }
}

pub fn home_dir() -> Option<PathBuf> {
    let Some(t) = user_token() else {
        return if is_system() { None } else { std::env::var_os("USERPROFILE").map(Into::into) };
    };
    let mut b = [0u16; 520];
    let mut n = b.len() as u32;
    unsafe { GetUserProfileDirectoryW(t.0, Some(PWSTR(b.as_mut_ptr())), &mut n) }.ok()?;
    Some(from_wide(&b).into())
}

pub fn user_name() -> String {
    unsafe {
        let mut p = PWSTR::null();
        let mut n = 0;
        if WTSQuerySessionInformationW(None, session(), WTSUserName, &mut p, &mut n).is_err() || p.is_null() {
            return String::new();
        }
        let s = p.to_string().unwrap_or_default();
        WTSFreeMemory(p.0 as _);
        s
    }
}

// ---------------------------------------------------------------- terminal, ouverture, alimentation

pub struct Shell {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub kill: Box<dyn Fn() + Send + Sync>,
}

pub fn spawn_shell(admin: bool) -> Result<Shell> {
    let token = if admin { Some(admin_token()?) } else { acting_token()? };
    unsafe {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: true.into(),
        };
        let (mut in_r, mut in_w, mut out_r, mut out_w) = Default::default();
        CreatePipe(&mut in_r, &mut in_w, Some(&sa), 0)?;
        CreatePipe(&mut out_r, &mut out_w, Some(&sa), 0)?;
        let (in_r, out_w) = (Handle(in_r), Handle(out_w));
        let (stdin, stdout) = (File::from_raw_handle(in_w.0), File::from_raw_handle(out_r.0));
        SetHandleInformation(in_w, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
        SetHandleInformation(out_r, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
        let mut si = STARTUPINFOW {
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: in_r.0,
            hStdOutput: out_w.0,
            hStdError: out_w.0,
            ..Default::default()
        };
        let p = create(token.as_ref(), "powershell.exe -NoLogo -NoProfile -Command -", &mut si, true, home_dir().as_deref())?;
        Ok(Shell {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            kill: Box::new(move || {
                let p = &p; // capture l'ensemble, pas le pointeur seul
                let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &p.pid.to_string()]).no_window().output();
                let _ = TerminateProcess(p.process.0, 1);
            }),
        })
    }
}

/// La commande voyage en base64 : accents et lignes multiples arrivent intacts.
pub fn shell_line(l: &str) -> String {
    let run = if l.is_empty() {
        "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);$ProgressPreference='SilentlyContinue'".to_string()
    } else {
        format!("Invoke-Expression ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))) | Out-Default", b64(l.as_bytes()))
    };
    format!("{run}\r\n[Console]::Out.WriteLine([char]1 + (Get-Location).Path)\r\n")
}

fn b64(d: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

/// Ouvre un fichier, un dossier ou une adresse web dans la session de la personne.
pub fn open(t: &str) -> Result<()> {
    let web = t.starts_with("https://") || t.starts_with("http://");
    if t.contains(['"', '\r', '\n']) || !(web || Path::new(t).exists()) {
        bail!("introuvable : {t}");
    }
    create(acting_token()?.as_ref(), &format!("explorer.exe \"{t}\""), &mut Default::default(), false, None)?;
    Ok(())
}

pub trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}
impl NoWindow for Command {
    fn no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
}

pub fn power(a: &str) -> Result<()> {
    let sys = |args: &[&str]| -> Result<()> {
        let o = Command::new("shutdown.exe").args(args).no_window().output()?;
        if !o.status.success() {
            bail!("Windows a refusé : {}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    };
    match a {
        "lock" => {
            create(acting_token()?.as_ref(), "rundll32.exe user32.dll,LockWorkStation", &mut Default::default(), false, None)?;
        }
        "shutdown" => sys(&["/s", "/t", "15"])?,
        "restart" => sys(&["/r", "/t", "15"])?,
        "cancel" => sys(&["/a"])?,
        "logoff" => unsafe { WTSLogoffSession(None, session(), false)? },
        "sleep" => {
            enable_privilege(w!("SeShutdownPrivilege"))?;
            // Laisse le temps à la réponse d'arriver au téléphone.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(1));
                unsafe { SetSuspendState(false, false, false) };
            });
        }
        _ => bail!("action inconnue"),
    }
    Ok(())
}

fn enable_privilege(name: PCWSTR) -> Result<()> {
    unsafe {
        let mut t = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut t)?;
        let t = Handle(t);
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        LookupPrivilegeValueW(PCWSTR::null(), name, &mut p.Privileges[0].Luid)?;
        p.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        AdjustTokenPrivileges(t.0, false, Some(&p), 0, None, None)?;
    }
    Ok(())
}

pub fn battery() -> Option<serde_json::Value> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    if s.BatteryFlag & 128 != 0 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some(serde_json::json!({"percent": s.BatteryLifePercent, "plugged": s.ACLineStatus == 1}))
}

fn on_mains() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.is_err() || s.ACLineStatus != 0
}

/// La demande « rester éveillé » est attachée à un fil : on lui en dédie un.
pub fn keep_awake(enabled: bool, in_session: bool) {
    static TX: OnceLock<Mutex<mpsc::Sender<EXECUTION_STATE>>> = OnceLock::new();
    let mut st = ES_CONTINUOUS;
    if in_session {
        st |= ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED;
    } else if enabled && on_mains() {
        st |= ES_SYSTEM_REQUIRED;
    }
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut cur = ES_CONTINUOUS;
            while let Ok(s) = rx.recv() {
                if s != cur {
                    cur = s;
                    unsafe { SetThreadExecutionState(s) };
                }
            }
        });
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap().send(st);
}

pub fn is_hidden(_: &Path, m: &fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0
}

// ---------------------------------------------------------------- bandeau « contrôlé à distance »

static BANNER: Mutex<String> = Mutex::new(String::new());

/// Affiche sur le PC qui le contrôle. Le bandeau n'apparaît pas sur l'image envoyée au téléphone.
pub fn banner(sessions: &[String]) {
    static ONCE: OnceLock<()> = OnceLock::new();
    let mut names = sessions.to_vec();
    names.dedup();
    *BANNER.lock().unwrap() =
        if names.is_empty() { String::new() } else { format!("Contrôlé à distance par {}", names.join(", ")) };
    ONCE.get_or_init(|| {
        std::thread::spawn(|| {
            let _ = banner_loop();
        });
    });
}

fn trace(s: &str) {
    let _ = fs::OpenOptions::new().create(true).append(true).open(crate::data_dir().join("trace.log")).and_then(|mut f| writeln!(f, "{} {s}", std::process::id()));
}

fn banner_loop() -> Result<()> {
    unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        trace(&format!("msg {msg:#x}"));
        unsafe {
            match msg {
                WM_TIMER => {
                    let on = !BANNER.lock().unwrap().is_empty();
                    if on != IsWindowVisible(h).as_bool() {
                        let _ = ShowWindow(h, if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
                    }
                    if on {
                        let _ = InvalidateRect(Some(h), None, false);
                    }
                    LRESULT(0)
                }
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(h, &mut ps);
                    let mut r = RECT::default();
                    let _ = GetClientRect(h, &mut r);
                    let br = CreateSolidBrush(COLORREF(0x0037_2a12));
                    FillRect(dc, &r, br);
                    let _ = DeleteObject(br.into());
                    SetBkMode(dc, TRANSPARENT);
                    SetTextColor(dc, COLORREF(0x00ff_ffff));
                    let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
                    let mut t: Vec<u16> = BANNER.lock().unwrap().encode_utf16().collect();
                    DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    SelectObject(dc, old);
                    let _ = EndPaint(h, &ps);
                    LRESULT(0)
                }
                _ => DefWindowProcW(h, msg, wp, lp),
            }
        }
    }
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("ControlMyPCBanner");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hi, lpszClassName: class, ..Default::default() });
        let (bw, bh) = (420, 28);
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            class,
            w!("Control My PC"),
            WS_POPUP,
            (GetSystemMetrics(SM_CXSCREEN) - bw) / 2,
            0,
            bw,
            bh,
            None,
            None,
            Some(hi),
            None,
        )?;
        trace("SetLayeredWindowAttributes(h,");
        SetLayeredWindowAttributes(h, COLORREF(0), 225, LWA_ALPHA)?;
        trace("let _ = SetWindowDisplayAffinity");
        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        trace("SetTimer(Some(h)");
        SetTimer(Some(h), 1, 1000, None);
        trace("let mut m = MSG::default();");
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            trace(&format!("dispatch {:?} {:#x}", m.hwnd, m.message));
            DispatchMessageW(&m);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- lancement par le service

pub struct Worker {
    p: Spawned,
    pub session: u32,
}
impl Worker {
    pub fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.p.process.0, 0) == WAIT_TIMEOUT }
    }
    pub fn exit_code(&self) -> u32 {
        let mut c = 0;
        let _ = unsafe { GetExitCodeProcess(self.p.process.0, &mut c) };
        c
    }
    pub fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.p.process.0, 0);
            WaitForSingleObject(self.p.process.0, 3000);
        }
    }
}

pub fn active_session() -> Option<u32> {
    Some(session()).filter(|s| *s != u32::MAX)
}

/// Lance l'agent dans la session affichée à l'écran, avec les droits du service. C'est ce qui permet
/// de voir l'écran de verrouillage et de rouvrir la session après un redémarrage.
pub fn spawn_worker(session: u32) -> Result<Worker> {
    unsafe {
        let mut t = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut t)?;
        let t = Handle(t);
        let mut d = HANDLE::default();
        DuplicateTokenEx(t.0, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut d)?;
        let d = Handle(d);
        SetTokenInformation(d.0, TokenSessionId, &session as *const _ as _, 4)?;
        let cmd = format!("\"{}\" --worker", std::env::current_exe()?.display());
        Ok(Worker { p: create(Some(&d), &cmd, &mut Default::default(), false, None)?, session })
    }
}
