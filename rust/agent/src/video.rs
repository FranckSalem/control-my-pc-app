//! Diffusion de l'écran : capture, réduction, H.264, débit adapté à la connexion.
//!
//! Le téléphone accuse réception de chaque image. Quand le réseau ralentit, on n'empile pas de
//! retard : on attend, puis on baisse le débit et si besoin la définition.

use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use fast_image_resize as fir;
use openh264::{
    OpenH264API, Timestamp,
    encoder::{
        BitRate, Encoder, EncoderConfig, FrameRate, FrameType, QpRange, RateControlMode, SpsPpsStrategy, UsageType,
        VuiConfig,
    },
    formats::YUVSlices,
};
use yuv::{YuvChromaSubsampling, YuvConversionMode, YuvPlanarImageMut, YuvRange, YuvStandardMatrix, bgra_to_yuv420};

use crate::plat::{self, Capturer, Frame};

pub const MSG_FRAME: u8 = 1;
pub const MSG_CURSOR: u8 = 2;

pub enum Ctl {
    Ack(u32),
    Key,
    Set { monitor: Option<usize>, quality: Option<String> },
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Profile {
    max_w: u32,
    fps: u32,
    min: u32,
    max: u32,
    start: u32,
}

fn profile(q: &str) -> Profile {
    match q {
        "eco" => Profile { max_w: 960, fps: 12, min: 150_000, max: 700_000, start: 400_000 },
        "hd" => Profile { max_w: 1920, fps: 30, min: 800_000, max: 14_000_000, start: 5_000_000 },
        _ => Profile { max_w: 1600, fps: 24, min: 250_000, max: 7_000_000, start: 1_800_000 },
    }
}

/// Dimensions de sortie paires, sans jamais agrandir.
fn fit(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    let (tw, th) = if w > max_w { (max_w, (h as u64 * max_w as u64 / w as u64) as u32) } else { (w, h) };
    ((tw & !1).max(16), (th & !1).max(16))
}

struct Enc {
    enc: Encoder,
    w: u32,
    h: u32,
    bitrate: u32,
    fps: u32,
}

impl Enc {
    fn new(w: u32, h: u32, bitrate: u32, fps: u32) -> Result<Self> {
        let cfg = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .sps_pps_strategy(SpsPpsStrategy::ConstantId)
            .qp(QpRange::new(14, 42))
            .skip_frames(true)
            .adaptive_quantization(false)
            .background_detection(false)
            .vui(VuiConfig::bt709());
        Ok(Self { enc: Encoder::with_api_config(OpenH264API::from_source(), cfg)?, w, h, bitrate, fps })
    }
}

/// Boucle de diffusion ; tourne dans son propre fil jusqu'à la fermeture du flux.
pub fn run(
    mut monitor: usize,
    quality: String,
    ctl: Receiver<Ctl>,
    send: impl Fn(Vec<u8>) -> bool,
) -> Result<()> {
    let mut prof = profile(&quality);
    let mut bitrate = prof.start;
    let mut desk = plat::DesktopGuard::default();
    let mut cap: Option<Capturer> = None;
    let mut enc: Option<Enc> = None;
    let mut frame = Frame::default();
    let mut scaled: Vec<u8> = Vec::new();
    let mut resizer = fir::Resizer::new();
    let mut inflight: VecDeque<(u32, Instant)> = VecDeque::new();
    let mut seq = 0u32;
    let mut want_key = true;
    let mut have_frame = false;
    let mut refine = 0u32;
    let mut last_cursor = None;
    let mut last_change = Instant::now();
    let mut last_rate_change = Instant::now();
    let mut delay = 0.12f64; // retard moyen d'accusé de réception, en secondes
    let mut low_res = false;
    let mut failures = 0u32;
    let t0 = Instant::now();
    let mut next = Instant::now();

    loop {
        // 1. Messages du téléphone, en respectant la cadence.
        loop {
            let wait = next.saturating_duration_since(Instant::now());
            let msg = match ctl.recv_timeout(wait) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            match msg {
                Ctl::Ack(n) => {
                    while let Some(&(s, at)) = inflight.front() {
                        if s > n {
                            break;
                        }
                        inflight.pop_front();
                        delay = delay * 0.85 + at.elapsed().as_secs_f64() * 0.15;
                    }
                }
                Ctl::Key => want_key = true,
                Ctl::Set { monitor: m, quality: q } => {
                    if let Some(m) = m.filter(|m| *m != monitor) {
                        monitor = m;
                        cap = None;
                        have_frame = false;
                    }
                    if let Some(q) = q {
                        prof = profile(&q);
                        bitrate = prof.start;
                        low_res = false;
                        enc = None;
                    }
                    want_key = true;
                }
            }
        }
        next = Instant::now() + Duration::from_micros(1_000_000 / prof.fps as u64);

        // 2. L'écran actif peut changer (verrouillage, fenêtre d'autorisation Windows).
        if desk.attach() {
            cap = None;
            want_key = true;
        }

        // 3. Curseur : très léger, envoyé même quand l'image attend.
        if let Some(c) = &cap {
            let cur = plat::cursor(c.monitor());
            if last_cursor != Some(cur) {
                last_cursor = Some(cur);
                let mut m = vec![MSG_CURSOR];
                m.extend(cur.x.to_be_bytes());
                m.extend(cur.y.to_be_bytes());
                m.push(cur.shape);
                m.push(cur.visible as u8);
                if !send(m) {
                    return Ok(());
                }
            }
        }

        // 4. Réseau saturé : pas de nouvelle image, et on réduit le débit si ça dure.
        let oldest = inflight.front().map(|(_, t)| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        if last_rate_change.elapsed() > Duration::from_millis(700) {
            let slow = delay.max(oldest);
            if slow > 0.55 && bitrate > prof.min {
                bitrate = ((bitrate as f64 * 0.7) as u32).max(prof.min);
                last_rate_change = Instant::now();
            } else if slow < 0.22 && inflight.len() <= 2 && bitrate < prof.max {
                bitrate = ((bitrate as f64 * 1.12) as u32).min(prof.max);
                last_rate_change = Instant::now();
            }
            if bitrate < 600_000 {
                low_res = true;
            } else if bitrate > 1_300_000 {
                low_res = false;
            }
        }
        let limit = if delay > 0.25 { 4 } else { 3 };
        if inflight.len() >= limit {
            continue;
        }

        // 5. Capture.
        if cap.is_none() {
            match Capturer::new(monitor) {
                Ok(c) => {
                    cap = Some(c);
                    want_key = true;
                }
                Err(e) => {
                    failures += 1;
                    if failures > 200 {
                        return Err(e);
                    }
                    next = Instant::now() + Duration::from_millis(100);
                    continue;
                }
            }
        }
        let changed = match cap.as_mut().unwrap().grab(&mut frame) {
            Ok(c) => {
                failures = 0;
                c
            }
            Err(e) => {
                failures += 1;
                cap = None;
                if failures > 200 {
                    return Err(e);
                }
                continue;
            }
        };
        if changed {
            have_frame = true;
            refine = 4;
            last_change = Instant::now();
        }
        if !have_frame {
            continue;
        }
        // Image fixe : quelques passes pour rendre le texte bien net, puis silence total.
        let polish = !changed && refine > 0 && last_change.elapsed() > Duration::from_millis(250);
        if !changed && !want_key && !polish {
            continue;
        }

        // 6. Réduction et encodage.
        let max_w = if low_res { prof.max_w.min(1024) } else { prof.max_w };
        let (w, h) = fit(frame.w, frame.h, max_w);
        let src: &[u8] = if (w, h) == (frame.w, frame.h) {
            &frame.data
        } else {
            scaled.resize((w * h * 4) as usize, 0);
            let s = fir::images::ImageRef::new(frame.w, frame.h, &frame.data, fir::PixelType::U8x4)?;
            let mut d = fir::images::Image::from_slice_u8(w, h, &mut scaled, fir::PixelType::U8x4)?;
            let opt = fir::ResizeOptions::new()
                .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear))
                .use_alpha(false);
            resizer.resize(&s, &mut d, &opt)?;
            &scaled
        };
        let mut img = YuvPlanarImageMut::<u8>::alloc(w, h, YuvChromaSubsampling::Yuv420);
        bgra_to_yuv420(&mut img, src, w * 4, YuvRange::Limited, YuvStandardMatrix::Bt709, YuvConversionMode::Balanced)
            .map_err(|e| anyhow!("{e:?}"))?;

        let stale = enc.as_ref().is_none_or(|e| {
            let r = bitrate as f64 / e.bitrate as f64;
            e.w != w || e.h != h || e.fps != prof.fps || !(0.75..=1.6).contains(&r)
        });
        if stale {
            enc = Some(Enc::new(w, h, bitrate, prof.fps)?);
        }
        let e = enc.as_mut().unwrap();
        if want_key {
            e.enc.force_intra_frame();
        }
        let y = YUVSlices::new(
            (img.y_plane.borrow(), img.u_plane.borrow(), img.v_plane.borrow()),
            (w as usize, h as usize),
            (img.y_stride as usize, img.u_stride as usize, img.v_stride as usize),
        );
        let bits = e.enc.encode_at(&y, Timestamp::from_millis(t0.elapsed().as_millis() as u64))?;
        let key = matches!(bits.frame_type(), FrameType::IDR | FrameType::I);
        let mut msg = Vec::with_capacity(64 * 1024);
        msg.push(MSG_FRAME);
        msg.push(key as u8);
        seq += 1;
        msg.extend(seq.to_be_bytes());
        msg.extend((w as u16).to_be_bytes());
        msg.extend((h as u16).to_be_bytes());
        let head = msg.len();
        bits.write_vec(&mut msg);
        if msg.len() == head {
            continue; // image sautée par l'encodeur pour tenir le débit : on réessaiera
        }
        want_key = false;
        if polish {
            refine -= 1;
        }
        inflight.push_back((seq, Instant::now()));
        if !send(msg) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fit;
    #[test]
    fn sizes_are_even_and_never_upscaled() {
        assert_eq!(fit(1920, 1080, 1600), (1600, 900));
        assert_eq!(fit(1366, 768, 1600), (1366, 768));
        assert_eq!(fit(1367, 769, 1600), (1366, 768));
        assert_eq!(fit(3840, 2160, 960), (960, 540));
    }
}
