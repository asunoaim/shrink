//! Which H.264 encoder to use, and how to drive it for size-targeted output.

use super::tools::{Tool, Tools};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoder {
    Nvenc,
    Amf,
    Qsv,
    X264,
}

impl Encoder {
    /// Preference order: NVIDIA, AMD, Intel, then the CPU.
    pub const ORDER: [Encoder; 4] = [Encoder::Nvenc, Encoder::Amf, Encoder::Qsv, Encoder::X264];

    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Encoder::Nvenc => "h264_nvenc",
            Encoder::Amf => "h264_amf",
            Encoder::Qsv => "h264_qsv",
            Encoder::X264 => "libx264",
        }
    }

    pub fn is_hardware(self) -> bool {
        self != Encoder::X264
    }

    /// Video encoder arguments for an average of `bitrate` bits per second.
    /// GPU encoders run constant bitrate with a half-second buffer: on short game
    /// clips their VBR mode overshot the size by 10-74 %, CBR stayed within 2 %.
    pub fn video_args(self, bitrate: u64, gop: Option<u32>) -> Vec<String> {
        self.video_args_ex(bitrate, gop, false, false, None)
    }

    /// Extended encoder arguments supporting hardware-surface input (`hw_frames`),
    /// low-latency preview proxies (`fast_proxy`), and CPU thread caps (`threads`).
    pub fn video_args_ex(
        self,
        bitrate: u64,
        gop: Option<u32>,
        hw_frames: bool,
        fast_proxy: bool,
        threads: Option<u32>,
    ) -> Vec<String> {
        let (b, half, double) = (bitrate.to_string(), (bitrate / 2).to_string(), (bitrate * 2).to_string());
        let mut a: Vec<String> = vec!["-c:v".into(), self.ffmpeg_name().into()];
        let rate: Vec<&str> = if fast_proxy {
            match self {
                Encoder::Nvenc => vec![
                    "-preset", "p1", "-tune", "ll", "-rc", "cbr", "-multipass", "disabled",
                    "-spatial-aq", "0", "-bf", "0", "-b:v", &b, "-bufsize", &half,
                ],
                Encoder::Amf => vec!["-quality", "speed", "-rc", "cbr", "-b:v", &b, "-bufsize", &half],
                Encoder::Qsv => vec!["-preset", "veryfast", "-b:v", &b, "-maxrate", &b, "-bufsize", &half],
                Encoder::X264 => vec![
                    "-preset", "ultrafast", "-tune", "fastdecode", "-bf", "0",
                    "-b:v", &b, "-maxrate", &double, "-bufsize", &double,
                ],
            }
        } else {
            match self {
                // p3 + qres measured equal/higher VMAF than fullres (92.26 vs 92.22) while running faster
                Encoder::Nvenc => vec![
                    "-preset", "p3", "-tune", "hq", "-rc", "cbr", "-multipass", "qres",
                    "-spatial-aq", "1", "-bf", "3", "-b:v", &b, "-bufsize", &half,
                ],
                Encoder::Amf => vec!["-quality", "quality", "-rc", "cbr", "-b:v", &b, "-bufsize", &half],
                Encoder::Qsv => vec!["-preset", "medium", "-b:v", &b, "-maxrate", &b, "-bufsize", &half],
                // Keep medium preset on CPU fallback so visual quality stays unchanged; parallel batching speeds up multi-clip exports
                Encoder::X264 => vec!["-preset", "medium", "-b:v", &b, "-maxrate", &double, "-bufsize", &double],
            }
        };
        a.extend(rate.iter().map(|s| s.to_string()));
        if let Some(t) = threads {
            if self == Encoder::X264 && t > 0 {
                a.extend(["-threads".into(), t.to_string()]);
            }
        }
        if let Some(g) = gop {
            a.extend(["-g".into(), g.to_string()]);
        }
        a.extend(["-profile:v".into(), "high".into()]);
        if !hw_frames {
            a.extend(["-pix_fmt".into(), "yuv420p".into()]);
        }
        a
    }
}

/// Does a tiny test encode succeed with this encoder on this PC?
pub fn works(tools: &Tools, e: Encoder) -> bool {
    tools
        .cmd(Tool::Ffmpeg)
        .args(["-hide_banner", "-v", "error", "-f", "lavfi", "-i", "color=black:s=256x256:r=30:d=0.2"])
        .args(e.video_args(1_000_000, None))
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// First encoder in [`Encoder::ORDER`] that works; the CPU as a last resort.
/// Uses Windows display adapter registry info to skip absent GPU vendors while preserving
/// `Encoder::ORDER` priority (NVIDIA before AMD before Intel) on hybrid laptops.
pub fn detect(tools: &Tools) -> Encoder {
    let candidates = probe_order_from_vendors(&detected_gpu_vendors());
    candidates
        .into_iter()
        .find(|e| works(tools, *e))
        .unwrap_or(Encoder::X264)
}

/// Filter `Encoder::ORDER` by present GPU vendors while keeping strict priority order.
/// If no vendor info was found, falls back to testing all encoders in `Encoder::ORDER`.
pub fn probe_order_from_vendors(vendors: &[Encoder]) -> Vec<Encoder> {
    if vendors.is_empty() {
        return Encoder::ORDER.to_vec();
    }
    let mut order: Vec<Encoder> = Encoder::ORDER
        .into_iter()
        .filter(|e| *e == Encoder::X264 || vendors.contains(e))
        .collect();
    if !order.contains(&Encoder::X264) {
        order.push(Encoder::X264);
    }
    order
}

#[derive(Serialize, Deserialize)]
struct CachedEncoder {
    fingerprint: String,
    encoder: Encoder,
}

fn cache_fingerprint(tools: &Tools) -> Option<String> {
    let meta = std::fs::metadata(&tools.ffmpeg).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let gpu = gpu_driver_fingerprint();
    Some(format!("v1|{}|{}|{}|{gpu}", env!("CARGO_PKG_VERSION"), meta.len(), mtime))
}

/// Load a previously verified hardware encoder if ffmpeg and GPU drivers match.
/// Never returns cached CPU fallback (`X264`) so transient GPU unavailability heals on next launch.
pub fn load_cached(cache_path: &Path, tools: &Tools) -> Option<Encoder> {
    let expected = cache_fingerprint(tools)?;
    let bytes = std::fs::read(cache_path).ok()?;
    let entry: CachedEncoder = serde_json::from_slice(&bytes).ok()?;
    (entry.fingerprint == expected && entry.encoder.is_hardware()).then_some(entry.encoder)
}

/// Atomically save a verified hardware encoder alongside the current ffmpeg + GPU driver fingerprint.
/// Skips persisting `X264` so a laptop booted in eco/battery mode re-detects its GPU next launch.
pub fn save_cached(cache_path: &Path, tools: &Tools, encoder: Encoder) -> std::io::Result<()> {
    if !encoder.is_hardware() {
        return Ok(());
    }
    let Some(fingerprint) = cache_fingerprint(tools) else {
        return Ok(());
    };
    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec(&CachedEncoder { fingerprint, encoder })
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = cache_path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    std::fs::write(&tmp, &data)?;
    std::fs::rename(&tmp, cache_path)
}

#[cfg(windows)]
fn read_display_adapters() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn query_sz(hkey: HKEY, name: &str) -> Option<String> {
        let wname = to_wide(name);
        let mut reg_type = 0u32;
        let mut byte_len = 0u32;
        // SAFETY: standard Win32 registry size query.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wname.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if rc != 0 || reg_type != REG_SZ || byte_len < 2 || byte_len > 4096 {
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize + 1) / 2];
        // SAFETY: buffer is sized from the preceding query.
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                wname.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut byte_len,
            )
        };
        if rc2 != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    let base_w = to_wide(r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}");
    let mut class_key: HKEY = std::ptr::null_mut();
    // SAFETY: read-only open of the Windows display adapter class key.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, base_w.as_ptr(), 0, KEY_READ, &mut class_key) } != 0
        || class_key.is_null()
    {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name_buf = [0u16; 128];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: enumerate child keys of `class_key` with caller-owned buffer.
        let rc = unsafe {
            RegEnumKeyExW(
                class_key,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            break;
        }
        index += 1;
        let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        // Only inspect numeric adapter instance keys (0000, 0001, ..., 0012, ...)
        if sub_name.len() != 4 || !sub_name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let sub_w = to_wide(&sub_name);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: read-only open of enumerated subkey under `class_key`.
        if unsafe { RegOpenKeyExW(class_key, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 || hkey.is_null() {
            continue;
        }
        let dev = query_sz(hkey, "MatchingDeviceId").unwrap_or_default().to_ascii_lowercase();
        let ver = query_sz(hkey, "DriverVersion").unwrap_or_default();
        // SAFETY: handle opened above.
        unsafe { RegCloseKey(hkey) };
        if !dev.is_empty() {
            out.push((dev, ver));
        }
    }
    // SAFETY: handle opened above.
    unsafe { RegCloseKey(class_key) };
    out.sort();
    out.dedup();
    out
}

#[cfg(not(windows))]
fn read_display_adapters() -> Vec<(String, String)> {
    Vec::new()
}

fn detected_gpu_vendors() -> Vec<Encoder> {
    let mut out = Vec::new();
    for (dev, _) in read_display_adapters() {
        if dev.contains("ven_10de") && !out.contains(&Encoder::Nvenc) {
            out.push(Encoder::Nvenc);
        } else if (dev.contains("ven_1002") || dev.contains("ven_1022")) && !out.contains(&Encoder::Amf) {
            out.push(Encoder::Amf);
        } else if dev.contains("ven_8086") && !out.contains(&Encoder::Qsv) {
            out.push(Encoder::Qsv);
        }
    }
    out
}

fn gpu_driver_fingerprint() -> String {
    let adapters = read_display_adapters();
    if adapters.is_empty() {
        return "none".into();
    }
    adapters
        .into_iter()
        .map(|(dev, ver)| format!("{dev}={ver}"))
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_pair(args: &[String], key: &str, val: &str) -> bool {
        args.windows(2).any(|w| w[0] == key && w[1] == val)
    }

    #[test]
    fn every_encoder_gets_bitrate() {
        for e in Encoder::ORDER {
            let a = e.video_args(4_000_000, None);
            assert!(has_pair(&a, "-c:v", e.ffmpeg_name()), "{e:?}");
            assert!(has_pair(&a, "-b:v", "4000000"), "{e:?}");
            assert!(has_pair(&a, "-pix_fmt", "yuv420p"), "{e:?}");
        }
    }

    #[test]
    fn gpu_encoders_use_constant_bitrate_with_half_second_buffer() {
        // measured on NVENC: VBR overshot short game clips by 10-74 %,
        // CBR with qres two-pass and a 0.5 s buffer stayed within 2 % with matching VMAF (92.26 vs 92.22)
        let a = Encoder::Nvenc.video_args(4_000_000, None);
        assert!(has_pair(&a, "-rc", "cbr"));
        assert!(has_pair(&a, "-multipass", "qres"));
        assert!(has_pair(&a, "-bufsize", "2000000"));
        assert!(has_pair(&Encoder::Amf.video_args(4_000_000, None), "-rc", "cbr"));
        assert!(has_pair(&Encoder::Qsv.video_args(4_000_000, None), "-maxrate", "4000000"));
    }

    #[test]
    fn nvenc_uses_the_fast_preset_that_measured_equal_quality() {
        let a = Encoder::Nvenc.video_args(1_000_000, None);
        assert!(has_pair(&a, "-preset", "p3"));
        assert!(has_pair(&a, "-spatial-aq", "1"));
    }

    #[test]
    fn fast_proxy_and_hw_frames_omit_cpu_pix_fmt() {
        let a = Encoder::Nvenc.video_args_ex(4_000_000, Some(30), true, true, None);
        assert!(has_pair(&a, "-preset", "p1"));
        assert!(has_pair(&a, "-multipass", "disabled"));
        assert!(has_pair(&a, "-bf", "0"));
        assert!(!a.contains(&"-pix_fmt".to_string()));
    }

    #[test]
    fn hybrid_laptop_vendor_order_prefers_nvenc_over_qsv() {
        // Even if Intel iGPU appears before NVIDIA dGPU in system enumeration, NVENC still wins.
        let order = probe_order_from_vendors(&[Encoder::Qsv, Encoder::Nvenc]);
        assert_eq!(order, vec![Encoder::Nvenc, Encoder::Qsv, Encoder::X264]);
        assert_eq!(probe_order_from_vendors(&[]), Encoder::ORDER.to_vec());
    }

    #[test]
    fn x264_keeps_average_bitrate_mode_and_supports_thread_cap() {
        let a = Encoder::X264.video_args_ex(4_000_000, None, false, false, Some(6));
        assert!(has_pair(&a, "-preset", "medium"));
        assert!(has_pair(&a, "-maxrate", "8000000"));
        assert!(has_pair(&a, "-threads", "6"));
        assert!(!a.contains(&"-rc".to_string()));
    }

    #[test]
    fn gop_is_passed_when_given() {
        let a = Encoder::Nvenc.video_args(1_000_000, Some(60));
        assert!(has_pair(&a, "-g", "60"));
        assert!(!Encoder::Nvenc.video_args(1_000_000, None).contains(&"-g".to_string()));
    }

    #[test]
    fn only_x264_is_software() {
        assert!(!Encoder::X264.is_hardware());
        assert!(Encoder::Nvenc.is_hardware() && Encoder::Amf.is_hardware() && Encoder::Qsv.is_hardware());
        assert_eq!(Encoder::ORDER.last(), Some(&Encoder::X264));
    }

    #[test]
    fn encoder_cache_never_persists_cpu_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let fake_exe = dir.path().join("ffmpeg.exe");
        std::fs::write(&fake_exe, b"fake").unwrap();
        let tools = Tools { ffmpeg: fake_exe.clone(), ffprobe: fake_exe };
        let cache = dir.path().join("encoder.json");

        save_cached(&cache, &tools, Encoder::X264).unwrap();
        assert!(!cache.exists(), "X264 fallback must not be cached");

        save_cached(&cache, &tools, Encoder::Nvenc).unwrap();
        assert_eq!(load_cached(&cache, &tools), Some(Encoder::Nvenc));
    }
}
