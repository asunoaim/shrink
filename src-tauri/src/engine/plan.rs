//! Planner: turns marked sections + export settings into exact ffmpeg jobs. Pure, no I/O.

use super::encoder::Encoder;
use super::naming::output_path;
use super::probe::ClipInfo;
use super::quality::{self, Format};
use super::{EngineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// Sections shorter than this are treated as empty.
const MIN_SECTION: f64 = 0.05;
/// Tracks keep their own loudness in a mix. Only peaks that would distort are held down.
const LIMITER: &str = "alimiter=limit=0.95:level=false:latency=true";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub start: f64,
    pub end: f64,
    /// Clip number to use (keeps "Try again" from renumbering); by timeline order when absent.
    #[serde(default)]
    pub number: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Mode {
    /// Lossless stream copy, starting at the keyframe at or before each section.
    Original,
    /// Re-encode each section to at most `target_bytes`. Without a `format`, each file gets the
    /// source format, or a lower one when the size is too tight for it.
    Shrink { target_bytes: u64, format: Option<Format> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub sections: Vec<Section>,
    pub mode: Mode,
    /// Audio stream positions to keep (`0:a:<n>`).
    pub audio_tracks: Vec<usize>,
    pub out_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum JobKind {
    Copy,
    /// Container remux for preview proxies (e.g. OBS MKV with 8-bit 4:2:0 H.264 to MP4).
    Remux {
        copy_audio: bool,
    },
    Encode {
        encoder: Encoder,
        video_bitrate: u64,
        /// Size promise to verify after encoding; `None` for preview copies.
        target_bytes: Option<u64>,
        scale: Option<Format>,
        gop: Option<u32>,
        /// Use hardware decode + GPU scaling (currently enabled only for verified NVENC batch slots).
        #[serde(skip)]
        hw_decode: bool,
        /// Fast single-pass low-latency encoder preset for preview proxies.
        #[serde(skip)]
        fast_proxy: bool,
        /// Optional thread cap for parallel CPU x264 encodes.
        #[serde(skip)]
        threads: Option<u32>,
        /// Source video format used to skip no-op scale or fps filters.
        #[serde(skip)]
        source_format: Option<Format>,
        /// Source pixel format used to gate zscale and 10-bit GPU conversion.
        #[serde(skip)]
        source_pix_fmt: String,
        /// Source video codec used to gate hardware decoding. Empty when the frames need CPU filters.
        #[serde(skip)]
        source_codec: String,
        /// Transfer curve of an HDR source, converted to normal colour.
        #[serde(skip)]
        source_hdr: Option<String>,
        #[serde(skip)]
        cuts: Vec<Section>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportJob {
    pub clip_number: usize,
    pub input: PathBuf,
    pub output: PathBuf,
    /// Where the output starts in the source (the keyframe, for Copy).
    pub start: f64,
    pub duration: f64,
    pub audio_tracks: Vec<usize>,
    pub kind: JobKind,
}

/// The keyframe at or before `start` (0 if there is none).
pub fn actual_start(keyframes: &[f64], start: f64) -> f64 {
    keyframes
        .iter()
        .copied()
        .take_while(|k| *k <= start + 1e-3)
        .last()
        .unwrap_or(0.0)
}

pub fn is_cuda_decodable(codec: &str) -> bool {
    matches!(codec, "h264" | "hevc" | "vp9" | "av1" | "mpeg2video" | "vc1")
}

/// Turning a rotated picture upright and converting HDR both happen on the CPU.
pub fn gpu_decode_codec(info: &ClipInfo) -> String {
    if info.rotated || info.hdr_transfer.is_some() { String::new() } else { info.video_codec.clone() }
}

/// HDR to normal colour. H.264 has no room for HDR, and chats show such files grey.
/// Everything an ordinary screen can show stays as it is (white at 203 nits), and brighter
/// highlights up to about 1000 nits are rolled off. `size` resizes first, which is much faster.
fn sdr_filters(transfer: &str, size: Option<&Format>) -> [String; 5] {
    let size = size.map(|f| format!("{}:{}:f=spline36:", f.width, f.height)).unwrap_or_default();
    [
        format!("zscale={size}tin={transfer}:pin=bt2020:min=bt2020nc:t=linear:npl=203"),
        "format=gbrpf32le".into(),
        "zscale=p=bt709".into(),
        "tonemap=tonemap=mobius:param=0.8:desat=0:peak=5".into(),
        "zscale=t=bt709:m=bt709:r=tv,format=yuv420p".into(),
    ]
}

fn is_8bit_420(pix_fmt: &str) -> bool {
    matches!(pix_fmt, "yuv420p" | "yuvj420p" | "nv12")
}

fn is_zscale_safe(pix_fmt: &str) -> bool {
    matches!(pix_fmt, "yuv420p" | "yuvj420p" | "nv12" | "yuv420p10le" | "p010le")
}

pub fn plan(info: &ClipInfo, req: &ExportRequest, encoder: Encoder, exists: &dyn Fn(&Path) -> bool) -> Result<Vec<ExportJob>> {
    plan_outputs(info, req, encoder, exists, false)
}

pub fn plan_copy(info: &ClipInfo, req: &ExportRequest, encoder: Encoder, exists: &dyn Fn(&Path) -> bool) -> Result<Vec<ExportJob>> {
    // Lossless cuts are joined after extraction. Shrink can encode the cuts together.
    let combine = req.sections.len() > 1 && matches!(req.mode, Mode::Shrink { .. });
    plan_outputs(info, req, encoder, exists, combine)
}

fn plan_outputs(
    info: &ClipInfo, req: &ExportRequest, encoder: Encoder, exists: &dyn Fn(&Path) -> bool, combine: bool,
) -> Result<Vec<ExportJob>> {
    if req.sections.is_empty() {
        return Err(EngineError::InvalidRequest("mark at least one section".into()));
    }
    let mut audio = req.audio_tracks.clone();
    audio.sort_unstable();
    audio.dedup();
    if let Some(bad) = audio.iter().find(|i| **i >= info.audio_tracks.len()) {
        return Err(EngineError::InvalidRequest(format!("audio track {} doesn't exist", bad + 1)));
    }

    let mut sections: Vec<Section> = req
        .sections
        .iter()
        .map(|s| Section { start: s.start.max(0.0), end: s.end.min(info.duration), number: s.number })
        .collect();
    sections.sort_by(|a, b| a.start.total_cmp(&b.start));
    if let Some(i) = sections.iter().position(|s| s.end - s.start < MIN_SECTION) {
        return Err(EngineError::InvalidRequest(format!("section {} is empty", i + 1)));
    }

    let stem = info.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    let source = Format { width: info.width, height: info.height, fps: info.fps };

    // Each group gets one file, one size budget and one final size check.
    let group_size = if combine { sections.len() } else { 1 };
    sections
        .chunks(group_size)
        .enumerate()
        .map(|(i, group)| {
            let s = group[0];
            let length: f64 = group.iter().map(|cut| cut.end - cut.start).sum();
            let clip_number = s.number.unwrap_or(i + 1);
            let (start, kind, ext) = match &req.mode {
                Mode::Original => (actual_start(&info.keyframes, s.start), JobKind::Copy, info.container_ext.as_str()),
                Mode::Shrink { target_bytes, format } => {
                    let duration = length;
                    // from the size the user asked for, so it matches what the screen shows
                    let scale = format
                        .or_else(|| quality::auto_format(*target_bytes, duration, !audio.is_empty(), &source))
                        .filter(|f| *f != source);
                    // never bigger than the section already is in original quality
                    let original = (info.size_bytes as f64 * duration / info.duration) as u64;
                    // ... unless the source is compressed so hard that its own share can't be encoded again
                    let floor = quality::min_bytes(duration, !audio.is_empty());
                    let target_bytes = (*target_bytes).min(original.max(floor));
                    let video_bitrate = quality::video_bitrate(target_bytes, duration, !audio.is_empty());
                    if video_bitrate < quality::MIN_VIDEO_BPS {
                        return Err(EngineError::InvalidRequest(format!(
                            "{:.1} MB is too small for a {:.0} s clip",
                            target_bytes as f64 / 1_048_576.0,
                            duration
                        )));
                    }
                    let kind = JobKind::Encode {
                        encoder,
                        video_bitrate,
                        target_bytes: Some(target_bytes),
                        scale,
                        gop: None,
                        hw_decode: false,
                        fast_proxy: false,
                        threads: None,
                        source_format: Some(source),
                        source_pix_fmt: info.pix_fmt.clone(),
                        source_codec: gpu_decode_codec(info),
                        source_hdr: info.hdr_transfer.clone(),
                        cuts: if combine { group.to_vec() } else { Vec::new() },
                    };
                    (s.start, kind, "mp4")
                }
            };
            Ok(ExportJob {
                clip_number,
                input: info.path.clone(),
                output: if combine {
                    super::naming::unique_path(&req.out_dir, "Combined", ext, exists)
                } else {
                    output_path(&req.out_dir, &stem, clip_number, ext, exists)
                },
                start,
                duration: if combine { length } else { s.end - start },
                audio_tracks: audio.clone(),
                kind,
            })
        })
        .collect()
}

impl ExportJob {
    /// Content-addressed key for sharing prepared clips across Compare, Copy, and Export.
    /// Hashes ONLY logical job identity (never execution scheduling flags like `hw_decode`,
    /// `threads`, `clip_number`, or output path) so a single-clip Compare and a parallel
    /// batch Export resolve to the exact same cache slot.
    pub fn logical_cache_key(&self, source_size: u64, source_mtime_nanos: u128) -> u64 {
        let mut h = DefaultHasher::new();
        env!("CARGO_PKG_VERSION").hash(&mut h);
        self.input.hash(&mut h);
        source_size.hash(&mut h);
        source_mtime_nanos.hash(&mut h);
        ((self.start * 1_000_000.0).round() as i64).hash(&mut h);
        ((self.duration * 1_000_000.0).round() as i64).hash(&mut h);
        self.audio_tracks.hash(&mut h);
        match &self.kind {
            JobKind::Copy => "copy-presentation-end-v1".hash(&mut h),
            JobKind::Remux { copy_audio } => {
                1u8.hash(&mut h);
                copy_audio.hash(&mut h);
            }
            JobKind::Encode {
                encoder,
                video_bitrate,
                target_bytes,
                scale,
                gop,
                fast_proxy,
                source_hdr,
                ..
            } => {
                2u8.hash(&mut h);
                source_hdr.hash(&mut h);
                encoder.ffmpeg_name().hash(&mut h);
                video_bitrate.hash(&mut h);
                target_bytes.hash(&mut h);
                scale.map(|f| (f.width, f.height, (f.fps * 1000.0).round() as i64)).hash(&mut h);
                gop.hash(&mut h);
                fast_proxy.hash(&mut h);
            }
        }
        h.finish()
    }

    /// Full ffmpeg argument list (no shell involved, so any path is safe).
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error", "-progress", "pipe:1", "-nostats"]
            .map(String::from)
            .to_vec();
        match &self.kind {
            JobKind::Copy => {
                // Seek just past the keyframe, then restore that offset on output.
                const SEEK_PAD: f64 = 0.001;
                a.extend(["-ss".into(), secs(self.start + SEEK_PAD)]);
                a.extend(["-i".into(), path_arg(&self.input), "-t".into(), secs(self.duration)]);
                a.extend(["-map".into(), "0:v:0".into()]);
                for t in &self.audio_tracks {
                    a.extend(["-map".into(), format!("0:a:{t}")]);
                }
                a.extend(["-c".into(), "copy".into(), "-output_ts_offset".into(), secs(SEEK_PAD)]);
                // FFmpeg's noise filter can drop whole packets without changing their bytes.
                // Some containers seek early. Register 0 opens at the requested keyframe.
                // -t uses decode time, so a future reference can arrive before pictures
                // that need it. Register 1 stops the copy at that reference for good.
                let pad = secs(SEEK_PAD);
                let time = format!("(pts+round({pad}/tb))*tb");
                let started = format!("st(0,max(ld(0),key*gte({time},-0.0005)))");
                let end = secs(self.duration);
                let stopped = format!("st(1,max(ld(1),gte({time},{end}-0.000001)))");
                a.extend(["-bsf:v".into(), format!("noise=drop='if({started},{stopped},1)'")]);
                if self.start > 0.0 && !self.audio_tracks.is_empty() {
                    // Keep the audio packet that overlaps the cut, but discard earlier audio.
                    a.extend(["-bsf:a".into(), format!("noise=drop='lte((pts+duration)*tb,-{pad})'")]);
                }
            }
            JobKind::Remux { copy_audio } => {
                a.extend(["-i".into(), path_arg(&self.input), "-map".into(), "0:v:0".into(), "-c:v".into(), "copy".into()]);
                match self.audio_tracks.first() {
                    Some(t) => {
                        a.extend(["-map".into(), format!("0:a:{t}")]);
                        if *copy_audio {
                            a.extend(["-c:a".into(), "copy".into()]);
                        } else {
                            a.extend(["-c:a", "aac", "-b:a", "160k", "-ac", "2"].map(String::from));
                        }
                    }
                    None => a.push("-an".into()),
                }
            }
            JobKind::Encode {
                encoder,
                video_bitrate,
                scale,
                gop,
                hw_decode,
                fast_proxy,
                threads,
                source_format,
                source_pix_fmt,
                source_codec,
                source_hdr,
                cuts,
                ..
            } => {
                // Only use CUDA hardware decoding when explicitly scheduled on NVENC with a supported codec
                let use_cuda = cuts.is_empty() && *hw_decode && *encoder == Encoder::Nvenc && is_cuda_decodable(source_codec);
                if use_cuda {
                    a.extend(["-hwaccel".into(), "cuda".into(), "-hwaccel_output_format".into(), "cuda".into()]);
                }
                let mut graph = Vec::new();
                let (mut video_map, audio_map) = if cuts.is_empty() {
                    if self.start > 0.0 {
                        a.extend(["-ss".into(), secs(self.start)]);
                    }
                    a.extend(["-i".into(), path_arg(&self.input)]);
                    if self.start > 0.0 || self.duration > 0.0 {
                        a.extend(["-t".into(), secs(self.duration)]);
                    }
                    ("0:v:0".to_string(), self.audio_input(0, &mut graph))
                } else {
                    // Seek each input separately so long gaps need no decoding.
                    let mut inputs = String::new();
                    for (i, cut) in cuts.iter().enumerate() {
                        a.extend(["-ss".into(), secs(cut.start), "-t".into(), secs(cut.end - cut.start),
                            "-i".into(), path_arg(&self.input)]);
                        inputs.push_str(&format!("[{i}:v:0]"));
                        if let Some(audio) = self.audio_input(i, &mut graph) {
                            inputs.push_str(&filter_pad(&audio));
                        }
                    }
                    let audio = (!self.audio_tracks.is_empty()).then(|| "[joined_audio]".to_string());
                    graph.push(format!("{inputs}concat=n={}:v=1:a={}[joined]{}", cuts.len(),
                        usize::from(audio.is_some()), audio.as_deref().unwrap_or("")));
                    ("[joined]".to_string(), audio)
                };
                let mut vfilters: Vec<String> = Vec::new();
                let (res_changed, fps_changed) = match (scale, source_format) {
                    (Some(f), Some(src)) => (
                        f.width != src.width || f.height != src.height,
                        (f.fps - src.fps).abs() > 0.01,
                    ),
                    (Some(_), None) => (true, true),
                    (None, _) => (false, false),
                };

                // Drop frames BEFORE scaling so discarded frames are never resized
                if let Some(f) = scale {
                    if fps_changed {
                        vfilters.push(format!("fps={}", fps(f.fps)));
                    }
                }
                if let Some(transfer) = source_hdr {
                    vfilters.extend(sdr_filters(transfer, scale.as_ref().filter(|_| res_changed)));
                } else if use_cuda {
                    if let Some(f) = scale.filter(|_| res_changed) {
                        let algo = if *fast_proxy { "bilinear" } else { "bicubic" };
                        vfilters.push(format!("scale_cuda={}:{}:interp_algo={algo}:format=nv12", f.width, f.height));
                    } else if !source_pix_fmt.is_empty() && !is_8bit_420(source_pix_fmt) {
                        // 10-bit HEVC/AV1 needs GPU conversion to 8-bit nv12 for H.264 High profile
                        vfilters.push("scale_cuda=format=nv12".into());
                    }
                } else if let Some(f) = scale.filter(|_| res_changed) {
                    if *fast_proxy {
                        vfilters.push(format!("scale={}:{}:flags=fast_bilinear", f.width, f.height));
                    } else if is_zscale_safe(source_pix_fmt) {
                        vfilters.push(format!("zscale={}:{}:f=spline36", f.width, f.height));
                    } else {
                        vfilters.push(format!("scale={}:{}:flags=bicubic", f.width, f.height));
                    }
                }

                if !vfilters.is_empty() {
                    let input = filter_pad(&video_map);
                    graph.push(format!("{input}{}[vout]", vfilters.join(",")));
                    video_map = "[vout]".into();
                }
                if !graph.is_empty() {
                    a.extend(["-filter_complex".into(), graph.join(";")]);
                }
                a.extend(["-map".into(), video_map]);
                a.extend(encoder.video_args_ex(*video_bitrate, *gop, use_cuda, *fast_proxy, *threads));
                match audio_map {
                    Some(m) => {
                        a.extend(["-map".into(), m]);
                        a.extend(["-c:a", "aac", "-b:a", "160k", "-ac", "2"].map(String::from));
                    }
                    None => a.push("-an".into()),
                }
            }
        }
        // Location, title, comments, dates and chapters stay with the recording.
        // Rotation and colour are part of the stream, so they are kept.
        a.extend(["-map_metadata", "-1", "-map_chapters", "-1"].map(String::from));
        // Keep +faststart on MP4 exports; skip second-pass file rewrite only on local proxy remuxes.
        if self.is_mp4_family() && !matches!(self.kind, JobKind::Remux { .. }) {
            a.extend(["-movflags".into(), "+faststart".into()]);
        }
        a.push(path_arg(&self.output));
        a
    }

    fn audio_input(&self, i: usize, graph: &mut Vec<String>) -> Option<String> {
        match self.audio_tracks.as_slice() {
            [] => None,
            [one] => Some(format!("{i}:a:{one}")),
            many => {
                let inputs: String = many.iter().map(|t| format!("[{i}:a:{t}]")).collect();
                let label = format!("[aout{i}]");
                graph.push(format!("{inputs}amix=inputs={}:normalize=0,{LIMITER}{label}", many.len()));
                Some(label)
            }
        }
    }

    pub fn is_mp4_family(&self) -> bool {
        let ext = self.output.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        matches!(ext.as_str(), "mp4" | "mov" | "m4v")
    }
}

fn filter_pad(stream: &str) -> String {
    if stream.starts_with('[') { stream.to_string() } else { format!("[{stream}]") }
}

fn secs(x: f64) -> String {
    format!("{x:.6}")
}

fn fps(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::encoder::Encoder;
    use crate::engine::probe::{AudioTrack, ClipInfo};
    use crate::engine::quality::Format;
    use crate::engine::EngineError;
    use std::path::PathBuf;

    const MIB: u64 = 1024 * 1024;

    fn info(tracks: usize, ext: &str) -> ClipInfo {
        ClipInfo {
            path: PathBuf::from(format!("C:/clips/Replay 1.{ext}")),
            format_name: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            container_ext: ext.into(),
            duration: 70.0,
            size_bytes: 200 * MIB,
            bitrate: 24_000_000,
            width: 1920,
            height: 1080,
            fps: 120.0,
            video_codec: "hevc".into(),
            pix_fmt: "yuv420p".into(),
            rotated: false,
            hdr: false,
            hdr_transfer: None,
            audio_tracks: (0..tracks)
                .map(|i| AudioTrack { index: i, channels: 2, title: None, codec: "aac".into() })
                .collect(),
            keyframes: (0..70).map(|k| k as f64).collect(),
            start_time: 0.0,
        }
    }

    fn req(sections: &[(f64, f64)], mode: Mode, audio: &[usize]) -> ExportRequest {
        ExportRequest {
            sections: sections.iter().map(|&(start, end)| Section { start, end, number: None }).collect(),
            mode,
            audio_tracks: audio.to_vec(),
            out_dir: PathBuf::from("C:/out"),
        }
    }

    fn shrink(mb: u64) -> Mode {
        Mode::Shrink { target_bytes: mb * MIB, format: None }
    }

    fn jobs(i: &ClipInfo, r: &ExportRequest) -> Vec<ExportJob> {
        plan(i, r, Encoder::Nvenc, &|_| false).unwrap()
    }

    fn pair(args: &[String], key: &str, val: &str) -> bool {
        args.windows(2).any(|w| w[0] == key && w[1] == val)
    }

    fn graph(args: &[String]) -> String {
        args.iter().skip_while(|x| *x != "-filter_complex").nth(1).cloned().unwrap_or_default()
    }

    fn invalid(r: std::result::Result<Vec<ExportJob>, EngineError>) -> String {
        match r {
            Err(EngineError::InvalidRequest(m)) => m,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn clips_are_numbered_in_timeline_order() {
        let j = jobs(&info(1, "mp4"), &req(&[(40.0, 50.0), (5.0, 9.0)], Mode::Original, &[0]));
        assert_eq!(j[0].clip_number, 1);
        assert!((j[0].start - 5.0).abs() < 1e-9);
        assert_eq!(j[1].clip_number, 2);
        assert!(j[1].output.ends_with("Replay 1 - clip 2.mp4"));
    }

    #[test]
    fn sections_are_clamped_to_the_clip() {
        let j = jobs(&info(1, "mp4"), &req(&[(-3.0, 5.0), (65.0, 99.0)], shrink(25), &[0]));
        assert_eq!(j[0].start, 0.0);
        assert!((j[0].duration - 5.0).abs() < 1e-9);
        assert!((j[1].duration - 5.0).abs() < 1e-9);
    }

    #[test]
    fn empty_or_inverted_sections_are_rejected() {
        let i = info(1, "mp4");
        invalid(plan(&i, &req(&[(10.0, 10.0)], Mode::Original, &[]), Encoder::Nvenc, &|_| false));
        invalid(plan(&i, &req(&[(20.0, 10.0)], Mode::Original, &[]), Encoder::Nvenc, &|_| false));
        invalid(plan(&i, &req(&[(80.0, 90.0)], Mode::Original, &[]), Encoder::Nvenc, &|_| false));
    }

    #[test]
    fn no_sections_is_rejected() {
        invalid(plan(&info(1, "mp4"), &req(&[], Mode::Original, &[]), Encoder::Nvenc, &|_| false));
    }

    #[test]
    fn actual_start_is_keyframe_at_or_before() {
        let k: Vec<f64> = (0..10).map(|x| x as f64).collect();
        assert_eq!(actual_start(&k, 9.5), 9.0);
        assert_eq!(actual_start(&k, 3.0), 3.0);
        assert_eq!(actual_start(&k, 0.2), 0.0);
        assert_eq!(actual_start(&[], 5.0), 0.0);
        // float noise just under a keyframe still counts as that keyframe
        assert_eq!(actual_start(&k, 2.9999999), 3.0);
    }

    #[test]
    fn original_starts_at_keyframe_and_keeps_length_to_end() {
        let j = jobs(&info(1, "mp4"), &req(&[(12.4, 20.0)], Mode::Original, &[0]));
        assert_eq!(j[0].start, 12.0);
        assert!((j[0].duration - 8.0).abs() < 1e-9);
        assert_eq!(j[0].kind, JobKind::Copy);
    }

    #[test]
    fn original_keeps_container_and_maps_tracks_separately() {
        let j = jobs(&info(3, "mkv"), &req(&[(1.0, 5.0)], Mode::Original, &[2, 1]));
        let a = j[0].args();
        assert!(j[0].output.ends_with("Replay 1 - clip 1.mkv"));
        assert!(pair(&a, "-c", "copy"));
        assert!(pair(&a, "-map", "0:a:1") && pair(&a, "-map", "0:a:2"));
        assert!(!a.contains(&"0:a:0".to_string()));
        assert!(!a.contains(&"-movflags".to_string()), "faststart is mp4-only");
    }

    #[test]
    fn original_seeks_just_past_the_keyframe() {
        let a = jobs(&info(0, "mp4"), &req(&[(12.4, 20.0)], Mode::Original, &[]))[0].args();
        assert!(pair(&a, "-ss", "12.001000"));
        assert!(pair(&a, "-t", "8.000000"));
        assert!(pair(&a, "-movflags", "+faststart"));
    }

    #[test]
    fn shrink_is_exact_mp4_with_target_bitrate() {
        let i = info(1, "mkv");
        let j = jobs(&i, &req(&[(12.4, 22.4)], shrink(25), &[0]));
        assert!((j[0].start - 12.4).abs() < 1e-9);
        assert!(j[0].output.ends_with("Replay 1 - clip 1.mp4"));
        let expected = crate::engine::quality::video_bitrate(25 * MIB, 10.0, true);
        match &j[0].kind {
            JobKind::Encode { video_bitrate, target_bytes, encoder, .. } => {
                assert_eq!(*video_bitrate, expected);
                assert_eq!(*target_bytes, Some(25 * MIB));
                assert_eq!(*encoder, Encoder::Nvenc);
            }
            k => panic!("{k:?}"),
        }
        let a = j[0].args();
        assert!(pair(&a, "-b:v", &expected.to_string()));
        assert!(pair(&a, "-c:a", "aac") && pair(&a, "-b:a", "160k"));
        assert!(pair(&a, "-movflags", "+faststart"));
    }

    #[test]
    fn shrink_mixes_two_tracks_into_one() {
        let a = jobs(&info(3, "mp4"), &req(&[(0.0, 10.0)], shrink(25), &[1, 2]))[0].args();
        let g = graph(&a);
        assert!(g.contains("[0:a:1][0:a:2]amix=inputs=2:normalize=0,alimiter="), "{g}");
        assert!(pair(&a, "-map", "[aout0]"));
    }

    #[test]
    fn shrink_single_track_needs_no_mix() {
        let a = jobs(&info(3, "mp4"), &req(&[(0.0, 10.0)], shrink(25), &[2]))[0].args();
        assert!(!a.contains(&"-filter_complex".to_string()));
        assert!(pair(&a, "-map", "0:a:2"));
    }

    #[test]
    fn no_audio_selected_drops_audio() {
        let a = jobs(&info(2, "mp4"), &req(&[(0.0, 10.0)], shrink(25), &[]))[0].args();
        assert!(a.contains(&"-an".to_string()));
        assert!(!a.iter().any(|x| x.starts_with("0:a")));
    }

    #[test]
    fn format_override_drops_fps_before_scaling_and_omits_noop_stages() {
        let mode = Mode::Shrink {
            target_bytes: 10 * MIB,
            format: Some(Format { width: 1280, height: 720, fps: 60.0 }),
        };
        let a = jobs(&info(1, "mp4"), &req(&[(0.0, 30.0)], mode, &[0]))[0].args();
        let g = graph(&a);
        let fps_pos = g.find("fps=60").expect("fps=60");
        let scale_pos = g.find("zscale=1280:720").expect("zscale=1280:720");
        assert!(fps_pos < scale_pos, "fps must run before scaling: {g}");
        assert!(pair(&a, "-map", "[vout]"));

        // FPS-only change skips scaling completely
        let fps_only = Mode::Shrink {
            target_bytes: 10 * MIB,
            format: Some(Format { width: 1920, height: 1080, fps: 60.0 }),
        };
        let g_fps = graph(&jobs(&info(1, "mp4"), &req(&[(0.0, 30.0)], fps_only, &[0]))[0].args());
        assert!(g_fps.contains("fps=60") && !g_fps.contains("scale"), "{g_fps}");

        // Resolution-only change skips fps filter completely
        let res_only = Mode::Shrink {
            target_bytes: 10 * MIB,
            format: Some(Format { width: 1280, height: 720, fps: 120.0 }),
        };
        let g_res = graph(&jobs(&info(1, "mp4"), &req(&[(0.0, 30.0)], res_only, &[0]))[0].args());
        assert!(g_res.contains("zscale=1280:720") && !g_res.contains("fps="), "{g_res}");
    }

    #[test]
    fn cuda_hw_decode_uses_gpu_scale_and_omits_cpu_pix_fmt() {
        let mode = Mode::Shrink {
            target_bytes: 10 * MIB,
            format: Some(Format { width: 1280, height: 720, fps: 60.0 }),
        };
        let mut job = jobs(&info(1, "mp4"), &req(&[(5.0, 20.0)], mode, &[0])).remove(0);
        if let JobKind::Encode { hw_decode, .. } = &mut job.kind {
            *hw_decode = true;
        }
        let a = job.args();
        assert!(pair(&a, "-hwaccel", "cuda"));
        assert!(pair(&a, "-hwaccel_output_format", "cuda"));
        let g = graph(&a);
        assert!(g.contains("fps=60,scale_cuda=1280:720:interp_algo=bicubic:format=nv12"), "{g}");
        assert!(!a.contains(&"-pix_fmt".to_string()));
    }

    #[test]
    fn logical_cache_key_ignores_decode_and_thread_scheduling_flags() {
        let mode = Mode::Shrink {
            target_bytes: 10 * MIB,
            format: Some(Format { width: 1280, height: 720, fps: 60.0 }),
        };
        let job_cpu = jobs(&info(1, "mp4"), &req(&[(5.0, 20.0)], mode, &[0])).remove(0);
        let mut job_gpu = job_cpu.clone();
        job_gpu.clip_number = 3;
        job_gpu.output = PathBuf::from("other/clip 3.mp4");
        if let JobKind::Encode { hw_decode, threads, .. } = &mut job_gpu.kind {
            *hw_decode = true;
            *threads = Some(4);
        }
        assert_eq!(job_cpu.logical_cache_key(1234, 5678), job_gpu.logical_cache_key(1234, 5678));
    }

    #[test]
    fn hdr_is_converted_after_resizing_and_never_decoded_on_the_gpu() {
        let mut i = info(1, "mp4");
        (i.hdr, i.hdr_transfer, i.pix_fmt) = (true, Some("smpte2084".into()), "yuv420p10le".into());
        let format = Some(Format { width: 1280, height: 720, fps: 60.0 });
        let mut j = jobs(&i, &req(&[(5.0, 20.0)], Mode::Shrink { target_bytes: 10 * MIB, format }, &[0])).remove(0);
        if let JobKind::Encode { hw_decode, source_codec, .. } = &mut j.kind {
            assert!(!is_cuda_decodable(source_codec));
            *hw_decode = true;
        }
        let a = j.args();
        assert!(!a.contains(&"cuda".to_string()));
        let g = graph(&a);
        assert!(g.contains("fps=60,zscale=1280:720:f=spline36:tin=smpte2084"), "{g}");
        assert!(g.ends_with("zscale=t=bt709:m=bt709:r=tv,format=yuv420p[vout]"), "{g}");

        let same_size = jobs(&i, &req(&[(5.0, 20.0)], shrink(40), &[0]));
        assert!(graph(&same_size[0].args()).contains("zscale=tin=smpte2084"));
        // a lossless copy stays HDR
        let copy = jobs(&i, &req(&[(5.0, 20.0)], Mode::Original, &[0]));
        assert!(!copy[0].args().iter().any(|x| x.contains("tonemap")));
    }

    #[test]
    fn shared_files_carry_no_tags() {
        for mode in [Mode::Original, shrink(25)] {
            let a = jobs(&info(1, "mp4"), &req(&[(0.0, 5.0)], mode, &[0]))[0].args();
            assert!(pair(&a, "-map_metadata", "-1") && pair(&a, "-map_chapters", "-1"), "{a:?}");
        }
    }

    #[test]
    fn audio_index_out_of_range_is_rejected() {
        let m = invalid(plan(&info(2, "mp4"), &req(&[(0.0, 5.0)], Mode::Original, &[2]), Encoder::Nvenc, &|_| false));
        assert!(m.contains("track"), "{m}");
    }

    #[test]
    fn impossible_target_is_rejected() {
        // 1 MB for 60 s with audio leaves less than 100 kbps of video
        let m = invalid(plan(&info(1, "mp4"), &req(&[(0.0, 60.0)], shrink(1), &[0]), Encoder::Nvenc, &|_| false));
        assert!(m.contains("too small"), "{m}");
    }

    #[test]
    fn existing_files_are_never_overwritten() {
        let taken = PathBuf::from("C:/out/Replay 1 - clip 1.mp4");
        let j = plan(&info(1, "mp4"), &req(&[(0.0, 5.0)], Mode::Original, &[0]), Encoder::Nvenc, &|p| p == taken.as_path()).unwrap();
        assert!(j[0].output.ends_with("Replay 1 - clip 1 (2).mp4"));
    }

    #[test]
    fn every_job_reports_progress_and_never_prompts() {
        for mode in [Mode::Original, shrink(25)] {
            let a = jobs(&info(1, "mp4"), &req(&[(0.0, 5.0)], mode, &[0]))[0].args();
            assert!(pair(&a, "-progress", "pipe:1"));
            assert!(a.contains(&"-nostdin".to_string()) && a.contains(&"-y".to_string()));
            assert!(a.last().unwrap().ends_with("Replay 1 - clip 1.mp4"));
        }
    }

    #[test]
    fn shrink_target_never_exceeds_the_sections_original_size() {
        // 200 MB over 70 s: a 10 s section is ~28.6 MB in original quality
        let j = jobs(&info(1, "mp4"), &req(&[(0.0, 10.0)], shrink(100), &[0]));
        let cap = (200.0 * MIB as f64 * 10.0 / 70.0) as u64;
        match &j[0].kind {
            JobKind::Encode { target_bytes, video_bitrate, .. } => {
                assert_eq!(*target_bytes, Some(cap));
                assert_eq!(*video_bitrate, crate::engine::quality::video_bitrate(cap, 10.0, true));
            }
            k => panic!("{k:?}"),
        }
    }

    fn scales(i: &ClipInfo, r: &ExportRequest) -> Vec<Option<Format>> {
        jobs(i, r)
            .iter()
            .map(|j| match &j.kind {
                JobKind::Encode { scale, .. } => *scale,
                k => panic!("{k:?}"),
            })
            .collect()
    }

    #[test]
    fn a_tight_size_lowers_only_the_clips_that_need_it() {
        let hd120 = Format { width: 1280, height: 720, fps: 120.0 };
        let r = req(&[(0.0, 3.0), (10.0, 25.0)], shrink(10), &[0]);
        assert_eq!(scales(&info(1, "mp4"), &r), [None, Some(hd120)]);
    }

    #[test]
    fn a_chosen_format_beats_the_automatic_one() {
        let source = Format { width: 1920, height: 1080, fps: 120.0 };
        let other = Format { width: 1280, height: 720, fps: 60.0 };
        for (format, scale) in [(source, None), (other, Some(other))] {
            let mode = Mode::Shrink { target_bytes: 10 * MIB, format: Some(format) };
            assert_eq!(scales(&info(1, "mp4"), &req(&[(10.0, 28.0)], mode, &[0])), [scale]);
        }
    }

    #[test]
    fn combined_clips_are_lowered_for_their_total_length() {
        let r = req(&[(0.0, 8.0), (20.0, 28.0)], shrink(10), &[0]);
        assert_eq!(scales(&info(1, "mp4"), &r), [None, None]);
        let j = plan_copy(&info(1, "mp4"), &r, Encoder::Nvenc, &|_| false).unwrap();
        assert!(matches!(&j[0].kind, JobKind::Encode { scale: Some(f), .. } if f.height == 720), "{:?}", j[0].kind);
    }

    #[test]
    fn a_roomy_size_keeps_a_heavily_compressed_source_as_it_is() {
        let mut i = info(1, "mp4");
        i.size_bytes = 10 * MIB; // far fewer bits per pixel than shrink would aim for
        assert_eq!(scales(&i, &req(&[(0.0, 10.0)], shrink(50), &[0])), [None]);
    }

    #[test]
    fn a_heavily_compressed_source_can_still_be_shrunk() {
        let mut i = info(1, "mp4");
        i.size_bytes = 200_000; // 70 s at 23 kbps
        let j = jobs(&i, &req(&[(0.0, 10.0)], shrink(10), &[0]));
        match &j[0].kind {
            JobKind::Encode { target_bytes, .. } => {
                assert_eq!(*target_bytes, Some(crate::engine::quality::min_bytes(10.0, true)));
            }
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn retried_sections_keep_their_clip_number() {
        let mut r = req(&[(40.0, 50.0)], Mode::Original, &[0]);
        r.sections[0].number = Some(3);
        let j = jobs(&info(1, "mp4"), &r);
        assert_eq!(j[0].clip_number, 3);
        assert!(j[0].output.ends_with("Replay 1 - clip 3.mp4"));
    }

    #[test]
    fn request_json_from_the_screen_deserializes() {
        let r: ExportRequest = serde_json::from_str(
            r#"{"sections":[{"start":1,"end":2}],"mode":{"kind":"shrink","targetBytes":1048576,"format":null},"audioTracks":[0],"outDir":"C:/out"}"#,
        )
        .unwrap();
        assert_eq!(r.mode, Mode::Shrink { target_bytes: MIB, format: None });
        let o: ExportRequest = serde_json::from_str(
            r#"{"sections":[],"mode":{"kind":"original"},"audioTracks":[],"outDir":"C:/out"}"#,
        )
        .unwrap();
        assert_eq!(o.mode, Mode::Original);
    }
}
