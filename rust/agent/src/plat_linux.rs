//! Version X11 de la plateforme. Elle sert aux essais automatiques (vrai écran, vraie souris).

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Result, bail};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, ImageFormat, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use crate::input::Input;

#[derive(Clone, Debug)]
pub struct Monitor {
    pub w: u32,
    pub h: u32,
    pub primary: bool,
}
#[derive(Default)]
pub struct Frame {
    pub data: Vec<u8>,
    pub w: u32,
    pub h: u32,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub shape: u8,
    pub visible: bool,
}
#[derive(Default)]
pub struct DesktopGuard;
impl DesktopGuard {
    pub fn attach(&mut self) -> bool {
        false
    }
}

fn x() -> Result<(RustConnection, u32, u16, u16)> {
    let (c, n) = RustConnection::connect(None)?;
    let s = &c.setup().roots[n];
    let r = (s.root, s.width_in_pixels, s.height_in_pixels);
    Ok((c, r.0, r.1, r.2))
}

pub fn monitors() -> Vec<Monitor> {
    x().map(|(_, _, w, h)| vec![Monitor { w: w as u32, h: h as u32, primary: true }]).unwrap_or_default()
}

pub struct Capturer {
    c: RustConnection,
    root: u32,
    m: Monitor,
}
impl Capturer {
    pub fn new(_: usize) -> Result<Self> {
        let (c, root, w, h) = x()?;
        Ok(Self { c, root, m: Monitor { w: w as u32, h: h as u32, primary: true } })
    }
    pub fn monitor(&self) -> &Monitor {
        &self.m
    }
    pub fn grab(&mut self, f: &mut Frame) -> Result<bool> {
        let (w, h) = (self.m.w, self.m.h);
        let d = self.c.get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, w as u16, h as u16, !0)?.reply()?.data;
        if f.data == d {
            return Ok(false);
        }
        *f = Frame { data: d, w, h };
        Ok(true)
    }
}

pub fn cursor(m: &Monitor) -> Cursor {
    let p = x().ok().and_then(|(c, r, ..)| c.query_pointer(r).ok()?.reply().ok());
    let (px, py) = p.map(|p| (p.root_x, p.root_y)).unwrap_or_default();
    let n = |v: i16, t: u32| (v as u32 * 65535 / t.max(1)).min(65535) as u16;
    Cursor { x: n(px, m.w), y: n(py, m.h), shape: 0, visible: true }
}

pub struct Injector(Option<(RustConnection, u32, u16, u16)>);
impl Injector {
    pub fn new() -> Self {
        Self(x().ok())
    }
    pub fn apply(&mut self, i: &Input) {
        let _ = self.go(i);
    }
    fn go(&mut self, i: &Input) -> Result<()> {
        let Some((c, root, w, h)) = &self.0 else { return Ok(()) };
        let btn = |b: u8, d: bool| -> Result<()> {
            c.xtest_fake_input(if d { 4 } else { 5 }, b, 0, *root, 0, 0, 0)?;
            Ok(())
        };
        match i {
            Input::Move { x, y, .. } => {
                let p = |v: u16, t: u16| (v as u32 * (t as u32 - 1) / 65535) as i16;
                c.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, *root, p(*x, *w), p(*y, *h), 0)?;
            }
            Input::Button { button, down } => btn([1, 3, 2][*button as usize], *down)?,
            Input::Wheel { dy, .. } => {
                for _ in 0..(dy.unsigned_abs() / 120).max(1) {
                    btn(if *dy > 0 { 4 } else { 5 }, true)?;
                    btn(if *dy > 0 { 4 } else { 5 }, false)?;
                }
            }
            Input::Key { vk, down } => {
                let sym = match vk {
                    0x08 => 0xff08,
                    0x09 => 0xff09,
                    0x0d => 0xff0d,
                    0x1b => 0xff1b,
                    0x10 => 0xffe1,
                    0x11 => 0xffe3,
                    0x12 => 0xffe9,
                    0x30..=0x39 => *vk as u32,
                    0x41..=0x5a => *vk as u32 + 32,
                    _ => return Ok(()),
                };
                if let Some((k, _)) = self.code(sym)? {
                    c.xtest_fake_input(if *down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, k, 0, *root, 0, 0, 0)?;
                }
            }
            Input::Text(t) => {
                for ch in t.chars() {
                    let Some((k, shift)) = self.code(if ch == '\n' { 0xff0d } else { ch as u32 })? else { continue };
                    let sh = self.code(0xffe1)?.map(|s| s.0).unwrap_or(50);
                    if shift {
                        c.xtest_fake_input(KEY_PRESS_EVENT, sh, 0, *root, 0, 0, 0)?;
                    }
                    c.xtest_fake_input(KEY_PRESS_EVENT, k, 0, *root, 0, 0, 0)?;
                    c.xtest_fake_input(KEY_RELEASE_EVENT, k, 0, *root, 0, 0, 0)?;
                    if shift {
                        c.xtest_fake_input(KEY_RELEASE_EVENT, sh, 0, *root, 0, 0, 0)?;
                    }
                }
            }
        }
        c.flush()?;
        Ok(())
    }
    fn code(&self, sym: u32) -> Result<Option<(u8, bool)>> {
        let c = &self.0.as_ref().unwrap().0;
        let (lo, hi) = (c.setup().min_keycode, c.setup().max_keycode);
        let m = c.get_keyboard_mapping(lo, hi - lo + 1)?.reply()?;
        let n = m.keysyms_per_keycode as usize;
        Ok(m.keysyms.chunks(n).enumerate().find_map(|(i, s)| {
            s.iter().take(2).position(|k| *k == sym).map(|p| (lo + i as u8, p == 1))
        }))
    }
}

pub struct Shell {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub kill: Box<dyn Fn() + Send + Sync>,
}
pub fn spawn_shell(_admin: bool) -> Result<Shell> {
    let mut c = Command::new("sh").args(["-c", "exec bash 2>&1"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (i, o) = (c.stdin.take().unwrap(), c.stdout.take().unwrap());
    let c = std::sync::Mutex::new(c);
    Ok(Shell {
        stdin: Box::new(i),
        stdout: Box::new(o),
        kill: Box::new(move || {
            let mut c = c.lock().unwrap();
            let _ = c.kill();
            let _ = c.wait();
        }),
    })
}
pub fn shell_line(l: &str) -> String {
    format!("{l}\nprintf '\\001%s\\n' \"$PWD\"\n")
}

pub fn clip_get() -> Result<String> {
    Ok(fs::read_to_string("/tmp/cmpc-clip").unwrap_or_default())
}
pub fn clip_set(t: &str) -> Result<()> {
    Ok(fs::write("/tmp/cmpc-clip", t)?)
}
pub fn power(a: &str) -> Result<()> {
    bail!("« {a} » n'est disponible que sous Windows")
}
pub fn open(t: &str) -> Result<()> {
    Command::new("xdg-open").arg(t).spawn()?;
    Ok(())
}
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(Into::into)
}
pub fn user_name() -> String {
    std::env::var("USER").unwrap_or_default()
}
pub fn is_locked() -> bool {
    false
}
pub fn is_hidden(p: &Path, _: &fs::Metadata) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
}
pub fn battery() -> Option<serde_json::Value> {
    None
}
pub fn keep_awake(_: bool, _: bool) {}
pub fn banner(_: &[String]) {}
