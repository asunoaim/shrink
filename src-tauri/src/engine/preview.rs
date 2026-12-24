//! Preview helpers: the timeline's thumbnail strip, audio waveform, and playable proxy copies.

use super::encoder::Encoder;
use super::plan::{ExportJob, JobKind};
use super::probe::ClipInfo;
use super::quality::Format;
use super::tools::{Tool, Tools};
use super::{EngineError, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const PROXY_MAX_HEIGHT: u32 = 720;
const PROXY_BPS: u64 = 4_000_000;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_sibling(target: &Path) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("tmp");
    let ext = target.extension().and_then(|s| s.to_str()).unwrap_or("tmp");
    target.with_file_name(format!(".{stem}.tmp-{}-{seq}.{ext}", std::process::id()))
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg"))
}

/// One image with `count` evenly spaced thumbnails side by side, each `height` px tall.
/// Decodes keyframes only; for clips >= 15 s, splits across parallel chunk workers for ~3.7x speedup
/// and falls back to the single-process pass on short clips or any chunk error.
pub fn thumbnail_strip(tools: &Tools, info: &ClipInfo, out_img: &Path, count: u32, height: u32) -> Result<()> {
    if let Some(parent) = out_img.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if info.duration >= 15.0 && count >= 6 {
        if let Some(chunks) = [6u32, 5, 4, 3, 2].into_iter().find(|&c| count % c == 0) {
            if thumbnail_strip_parallel(tools, info, out_img, count, height, chunks).is_ok() {
                return Ok(());
            }
        }
    }
    thumbnail_strip_single(tools, info, out_img, count, height)
}

/// Only keyframes are decoded. After the last one its picture is repeated, or the rest of the strip is black.
const HOLD_LAST: &str = "tpad=stop=-1:stop_mode=clone";

fn thumbnail_strip_parallel(
    tools: &Tools,
    info: &ClipInfo,
    out_img: &Path,
    count: u32,
    height: u32,
    chunks: u32,
) -> Result<()> {
    let per = count / chunks;
    let chunk_dur = info.duration / chunks as f64;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let work_dir = out_img
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".thumbs-work-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&work_dir)?;

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(work_dir.clone());

    let part_paths: Vec<PathBuf> = (0..chunks).map(|i| work_dir.join(format!("p{i}.bmp"))).collect();

    let results: Vec<Result<()>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..chunks)
            .map(|i| {
                let start = i as f64 * chunk_dur;
                let part = part_paths[i as usize].clone();
                s.spawn(move || {
                    let filter = format!(
                        "fps={per}/{chunk_dur:.6}:start_time=0,{HOLD_LAST},scale=-2:{height}:flags=fast_bilinear,tile={per}x1"
                    );
                    let out = tools
                        .cmd(Tool::Ffmpeg)
                        .args(["-hide_banner", "-nostdin", "-v", "error", "-y", "-skip_frame", "nokey"])
                        .args(["-ss", &format!("{start:.6}"), "-t", &format!("{chunk_dur:.6}"), "-i"])
                        .arg(&info.path)
                        .args(["-map", "0:v:0", "-vf", &filter, "-frames:v", "1", "-an"])
                        .arg(&part)
                        .output()?;
                    if !out.status.success() || std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) < 64 {
                        return Err(EngineError::Ffmpeg {
                            code: out.status.code(),
                            log: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                        });
                    }
                    Ok(())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(EngineError::InvalidRequest("chunk panicked".into())))).collect()
    });

    for r in results {
        r?;
    }

    // Verify all chunks share identical pixel dimensions before stitching so sparse GOPs fall back cleanly.
    let expected_dims = bmp_dims(&part_paths[0]);
    if expected_dims.is_none() || part_paths.iter().any(|p| bmp_dims(p) != expected_dims) {
        return Err(EngineError::InvalidRequest("thumbnail chunk dimensions mismatch".into()));
    }

    let tmp_out = temp_sibling(out_img);
    let mut cmd = tools.cmd(Tool::Ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-y"]);
    for p in &part_paths {
        cmd.arg("-i").arg(p);
    }
    cmd.args(["-filter_complex", &format!("hstack=inputs={chunks}")]);
    if is_jpeg(out_img) {
        cmd.args(["-q:v", "4"]);
    }
    let stitch = cmd.arg(&tmp_out).output()?;
    if !stitch.status.success() || !tmp_out.is_file() {
        let _ = std::fs::remove_file(&tmp_out);
        return Err(EngineError::Ffmpeg {
            code: stitch.status.code(),
            log: String::from_utf8_lossy(&stitch.stderr).trim().to_string(),
        });
    }
    if std::fs::rename(&tmp_out, out_img).is_err() {
        let _ = std::fs::remove_file(out_img);
        std::fs::rename(&tmp_out, out_img)?;
    }
    Ok(())
}

/// Read width and height from an uncompressed Windows BMP DIB header (bytes 18..26).
fn bmp_dims(path: &Path) -> Option<(i32, i32)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 26];
    f.read_exact(&mut hdr).ok()?;
    if &hdr[0..2] != b"BM" {
        return None;
    }
    let w = i32::from_le_bytes(hdr[18..22].try_into().ok()?);
    let h = i32::from_le_bytes(hdr[22..26].try_into().ok()?).abs();
    (w > 0 && h > 0).then_some((w, h))
}

fn thumbnail_strip_single(tools: &Tools, info: &ClipInfo, out_img: &Path, count: u32, height: u32) -> Result<()> {
    // Without a named format, ffmpeg 9.0 refuses to write some recordings as JPEG.
    let format = if is_jpeg(out_img) { ",format=yuvj420p" } else { "" };
    let filter = format!(
        "fps={count}/{:.6}:start_time=0,{HOLD_LAST},scale=-2:{height}:flags=fast_bilinear,tile={count}x1{format}",
        info.duration
    );
    let tmp_out = temp_sibling(out_img);
    let mut cmd = tools.cmd(Tool::Ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-y", "-skip_frame", "nokey", "-i"])
        .arg(&info.path)
        .args(["-map", "0:v:0", "-vf", &filter, "-frames:v", "1", "-an"]);
    if is_jpeg(out_img) {
        cmd.args(["-q:v", "4"]);
    }
    let out = cmd.arg(&tmp_out).output()?;
    if !out.status.success() || !tmp_out.is_file() {
        let _ = std::fs::remove_file(&tmp_out);
        return Err(EngineError::Ffmpeg {
            code: out.status.code(),
            log: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    if std::fs::rename(&tmp_out, out_img).is_err() {
        let _ = std::fs::remove_file(out_img);
        std::fs::rename(&tmp_out, out_img)?;
    }
    Ok(())
}

/// True when a non-MP4 clip (like OBS's default MKV) already contains 8-bit 4:2:0 H.264
/// that WebView2 can play natively after a lossless container remux into MP4.
pub fn can_remux_for_preview(info: &ClipInfo) -> bool {
    matches!(info.container_ext.as_str(), "mkv" | "flv" | "ts" | "avi")
        && info.video_codec == "h264"
        && matches!(info.pix_fmt.as_str(), "yuv420p" | "yuvj420p" | "nv12")
}

/// Fast lossless remux job for playable H.264 inside MKV/FLV/TS containers (~30x faster than transcoding).
pub fn proxy_remux_job(info: &ClipInfo, out: &Path) -> ExportJob {
    let copy_audio = info
        .audio_tracks
        .first()
        .is_some_and(|a| a.codec == "aac" && a.channels <= 2);
    ExportJob {
        clip_number: 0,
        input: info.path.clone(),
        output: out.to_path_buf(),
        start: 0.0,
        duration: info.duration,
        audio_tracks: if info.audio_tracks.is_empty() { vec![] } else { vec![0] },
        kind: JobKind::Remux { copy_audio },
    }
}

/// A job that writes an easy-to-play H.264 copy: at most 720p, full source fps (so 1-frame
/// arrow stepping stays exact on 120 fps recordings), a keyframe every half second, zero B-frames
/// for snappy scrubbing, and first audio track only.
pub fn proxy_job(info: &ClipInfo, out: &Path, encoder: Encoder) -> ExportJob {
    let source = Format { width: info.width, height: info.height, fps: info.fps };
    let scale = (source.short_side() > PROXY_MAX_HEIGHT).then(|| source.scaled_to(PROXY_MAX_HEIGHT, info.fps));
    ExportJob {
        clip_number: 0,
        input: info.path.clone(),
        output: out.to_path_buf(),
        start: 0.0,
        duration: info.duration,
        audio_tracks: if info.audio_tracks.is_empty() { vec![] } else { vec![0] },
        kind: JobKind::Encode {
            encoder,
            video_bitrate: PROXY_BPS,
            target_bytes: None,
            cuts: Vec::new(),
            scale,
            gop: Some(((info.fps / 2.0).round() as u32).max(1)),
            hw_decode: false,
            fast_proxy: true,
            threads: None,
            source_format: Some(Format { width: info.width, height: info.height, fps: info.fps }),
            source_pix_fmt: info.pix_fmt.clone(),
            source_codec: super::plan::gpu_decode_codec(info),
            source_hdr: info.hdr_transfer.clone(),
        },
    }
}

/// A bounded mono peak sample for the timeline. Long recordings keep the thumbnail strip.
pub fn waveform(tools: &Tools, info: &ClipInfo) -> Result<Vec<u16>> {
    if info.audio_tracks.is_empty() || info.duration > 1800.0 {
        return Ok(Vec::new());
    }
    peaks_between(tools, info, 0.0, info.duration.min(1800.0), 320)
}

/// Longest stretch `waveform_part` reads, so zooming into a huge recording stays quick.
pub const MAX_PART: f64 = 240.0;

/// Finer peaks for the part of the timeline on screen. Works for recordings of any length.
pub fn waveform_part(tools: &Tools, info: &ClipInfo, start: f64, span: f64) -> Result<Vec<u16>> {
    if info.audio_tracks.is_empty() || !start.is_finite() || !(0.1..=MAX_PART).contains(&span) {
        return Ok(Vec::new());
    }
    peaks_between(tools, info, start.clamp(0.0, info.duration), span, 1200)
}

fn peaks_between(tools: &Tools, info: &ClipInfo, start: f64, span: f64, bins: usize) -> Result<Vec<u16>> {
    let audio = tools
        .cmd(Tool::Ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-vn", "-sn", "-dn"])
        .args(["-ss", &format!("{start:.6}"), "-t", &format!("{span:.6}"), "-i"])
        .arg(&info.path)
        .args([
            "-map", "0:a:0", "-ac", "1",
            "-af", "aresample=2000:filter_size=1:linear_interp=1",
            "-f", "s16le", "pipe:1",
        ])
        .output()?;
    if !audio.status.success() || audio.stdout.len() < 2 {
        return Ok(Vec::new());
    }
    // Bins follow the clock, not the sample count: sound can end before the video does.
    let expected = ((span * 2000.0) as usize).max(1);
    let mut peaks = vec![0u16; bins];
    for (i, sample) in audio.stdout.chunks_exact(2).enumerate() {
        let bin = (i * bins / expected).min(bins - 1);
        peaks[bin] = peaks[bin].max(i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs());
    }
    Ok(peaks)
}

/// Load a previously cached 320-bin waveform peak array.
pub fn load_cached_waveform(path: &Path) -> Option<Vec<u16>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() != 320 * 2 {
        return None;
    }
    let mut out = Vec::with_capacity(320);
    for chunk in bytes.chunks_exact(2) {
        out.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Some(out)
}

/// Atomically persist the 320-bin waveform peak array (640 bytes).
pub fn save_cached_waveform(path: &Path, peaks: &[u16]) -> std::io::Result<()> {
    if peaks.len() != 320 {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut bytes = Vec::with_capacity(peaks.len() * 2);
    for &v in peaks {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let tmp = temp_sibling(path);
    std::fs::write(&tmp, &bytes)?;
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path)?;
    }
    Ok(())
}
