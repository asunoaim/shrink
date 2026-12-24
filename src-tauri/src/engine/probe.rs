//! Clip reader: what's inside a video file, via ffprobe and native MP4 index parsing.
//! Never decodes the video.

use super::tools::{Tool, Tools};
use super::{EngineError, Result};
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrack {
    /// Position among the audio streams (ffmpeg's `0:a:<index>`).
    pub index: usize,
    pub channels: u32,
    pub title: Option<String>,
    /// Audio codec name reported by ffprobe (e.g. `aac`, `opus`, `pcm_s16le`).
    #[serde(default)]
    pub codec: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipInfo {
    pub path: PathBuf,
    pub format_name: String,
    /// Lowercase file extension, reused for lossless exports.
    pub container_ext: String,
    pub duration: f64,
    pub size_bytes: u64,
    /// Overall bits per second.
    pub bitrate: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    /// Pixel format reported by ffprobe (e.g. `yuv420p`, `yuv420p10le`).
    #[serde(default)]
    pub pix_fmt: String,
    /// Stored sideways with a quarter turn on playback. `width` and `height` are as played.
    #[serde(skip)]
    pub rotated: bool,
    /// Transfer curve of an HDR recording (`smpte2084` or `arib-std-b67`).
    #[serde(skip)]
    pub hdr_transfer: Option<String>,
    /// For the screen: sharing in Shrink converts this to normal colour.
    pub hdr: bool,
    pub audio_tracks: Vec<AudioTrack>,
    /// Keyframe times in seconds from the start of the clip, ascending.
    pub keyframes: Vec<f64>,
    /// Container start time; keyframe times are relative to it.
    #[serde(skip)]
    pub start_time: f64,
}

/// Everything, including the keyframe scan.
pub fn probe(tools: &Tools, path: &Path) -> Result<ClipInfo> {
    let mut info = probe_quick(tools, path)?;
    info.keyframes = keyframes(tools, &info)?;
    Ok(info)
}

/// Keyframe times relative to the clip start.
/// Reads MP4/MOV container index tables directly in Rust (< 5 ms), falling back to ffprobe
/// for other containers, fragmented MP4s, or complex edit lists.
pub fn keyframes(tools: &Tools, info: &ClipInfo) -> Result<Vec<f64>> {
    if matches!(info.container_ext.as_str(), "mp4" | "mov" | "m4v") {
        if let Some(k) = mp4_keyframes(&info.path, info.start_time) {
            return Ok(k);
        }
    }
    keyframes_via_ffprobe(tools, info)
}

/// Keyframe times from packet flags via ffprobe (used for non-MP4 files and as parity oracle).
pub fn keyframes_via_ffprobe(tools: &Tools, info: &ClipInfo) -> Result<Vec<f64>> {
    scan_keyframes(tools, &info.path, info.start_time)
}

/// Load a previously cached keyframe timestamp list (raw little-endian f64 bytes).
pub fn load_cached_keyframes(path: &Path) -> Option<Vec<f64>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.is_empty() || bytes.len() % 8 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 8);
    for chunk in bytes.chunks_exact(8) {
        let v = f64::from_le_bytes(chunk.try_into().ok()?);
        if !v.is_finite() {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

/// Atomically persist keyframe timestamps so repeat opens skip scanning.
pub fn save_cached_keyframes(path: &Path, keyframes: &[f64]) -> std::io::Result<()> {
    if keyframes.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut bytes = Vec::with_capacity(keyframes.len() * 8);
    for &k in keyframes {
        bytes.extend_from_slice(&k.to_le_bytes());
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, path)
}

/// Stream info only, no keyframe scan (fast even for hour-long recordings).
pub fn probe_quick(tools: &Tools, path: &Path) -> Result<ClipInfo> {
    let json = run_ffprobe(
        tools,
        &["-v", "error", "-print_format", "json", "-show_format", "-show_streams"],
        path,
    )?;
    let v: Value = serde_json::from_str(&json).map_err(|e| EngineError::Probe(e.to_string()))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let format = &v["format"];

    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .ok_or_else(|| EngineError::Probe("no video stream".into()))?;

    let duration = num(&format["duration"])
        .or_else(|| num(&video["duration"]))
        .filter(|d| *d > 0.0)
        .ok_or_else(|| EngineError::Probe("unknown duration".into()))?;
    let start_time = num(&format["start_time"]).unwrap_or(0.0);
    let size_bytes = std::fs::metadata(path)?.len();
    let bitrate = num(&format["bit_rate"])
        .map(|b| b as u64)
        .unwrap_or_else(|| (size_bytes as f64 * 8.0 / duration) as u64);

    let fps = rate(&video["avg_frame_rate"])
        .or_else(|| rate(&video["r_frame_rate"]))
        .ok_or_else(|| EngineError::Probe("unknown frame rate".into()))?;

    let audio_tracks = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .enumerate()
        .map(|(index, s)| AudioTrack {
            index,
            channels: s["channels"].as_u64().unwrap_or(2) as u32,
            title: track_title(&s["tags"]),
            codec: s["codec_name"].as_str().unwrap_or_default().to_lowercase(),
        })
        .collect();

    // ffmpeg turns such frames upright before any filter sees them
    let rotated = video["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|d| num(&d["rotation"]))
        .is_some_and(|deg| (deg.abs() % 180.0 - 90.0).abs() < 1.0);
    let (mut width, mut height) =
        (video["width"].as_u64().unwrap_or(0) as u32, video["height"].as_u64().unwrap_or(0) as u32);
    if rotated {
        std::mem::swap(&mut width, &mut height);
    }
    let hdr_transfer =
        video["color_transfer"].as_str().filter(|t| matches!(*t, "smpte2084" | "arib-std-b67")).map(String::from);

    Ok(ClipInfo {
        path: path.to_path_buf(),
        format_name: format["format_name"].as_str().unwrap_or_default().to_string(),
        container_ext: path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_else(|| "mp4".into()),
        duration,
        size_bytes,
        bitrate,
        width,
        height,
        fps,
        video_codec: video["codec_name"].as_str().unwrap_or_default().to_lowercase(),
        pix_fmt: video["pix_fmt"].as_str().unwrap_or_default().to_lowercase(),
        rotated,
        hdr: hdr_transfer.is_some(),
        hdr_transfer,
        audio_tracks,
        keyframes: Vec::new(),
        start_time,
    })
}

/// Length of a finished file's video in seconds, `None` when the container doesn't say.
/// The container's own length can't be used: sound may run on after the picture stops.
pub fn video_seconds(tools: &Tools, path: &Path) -> Result<Option<f64>> {
    let json = run_ffprobe(
        tools,
        &["-v", "error", "-select_streams", "v:0", "-print_format", "json", "-show_streams"],
        path,
    )?;
    let v: Value = serde_json::from_str(&json).map_err(|e| EngineError::Probe(e.to_string()))?;
    let video = v["streams"]
        .as_array()
        .and_then(|s| s.first())
        .ok_or_else(|| EngineError::Probe("no video stream".into()))?;
    // mkv only stores a per-stream length as a tag
    Ok(num(&video["duration"]).or_else(|| video["tags"]["DURATION"].as_str().and_then(clock)))
}

/// How far into each part (start, end) of a recording its picture reaches, added up.
/// Reads packets without decoding them, so damaged video still counts as being there.
pub fn picture_seconds(tools: &Tools, path: &Path, parts: &[(f64, f64)]) -> Result<f64> {
    let head = run_ffprobe(tools, &["-v", "error", "-show_entries", "format=start_time", "-of", "csv=p=0"], path)?;
    let offset = head.trim().parse::<f64>().unwrap_or(0.0);
    let mut total = 0.0;
    for &(start, end) in parts {
        let range = format!("{:.6}%{:.6}", start + offset, end + offset);
        let csv = run_ffprobe(
            tools,
            &["-v", "error", "-select_streams", "v:0", "-read_intervals", &range,
                "-show_entries", "packet=pts_time", "-of", "csv=p=0"],
            path,
        )?;
        total += csv
            .lines()
            .filter_map(|l| l.split(',').next()?.trim().parse::<f64>().ok())
            .map(|t| t - offset)
            .filter(|t| (start..end).contains(t))
            .fold(0.0, |last, t| f64::max(last, t - start));
    }
    Ok(total)
}

/// "00:01:02.500000000" to 62.5.
fn clock(s: &str) -> Option<f64> {
    s.split(':').try_fold(0.0, |total, part| part.trim().parse::<f64>().ok().map(|n| total * 60.0 + n))
}

/// Keyframe times from packet flags via ffprobe.
fn scan_keyframes(tools: &Tools, path: &Path, start_time: f64) -> Result<Vec<f64>> {
    let csv = run_ffprobe(
        tools,
        &["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"],
        path,
    )?;
    let mut out: Vec<f64> = csv
        .lines()
        .filter_map(|line| {
            let (pts, flags) = line.trim().split_once(',')?;
            if !flags.starts_with('K') {
                return None;
            }
            pts.parse::<f64>().ok().map(|t| (t - start_time).max(0.0))
        })
        .collect();
    out.sort_by(|a, b| a.total_cmp(b));
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    Ok(out)
}

/// Fast pure-Rust MP4/MOV keyframe reader using `moov` header boxes (`mvhd`, `mdhd`, `elst`,
/// `stts`, `ctts`, `stss`). Skips `mdat` completely so multi-GB recordings parse in milliseconds.
/// Returns `None` on fragmented MP4s, missing `stss` (all-intra), complex edit lists, or any
/// malformed structure so the caller falls back seamlessly to `ffprobe`.
pub fn mp4_keyframes(path: &Path, start_time: f64) -> Option<Vec<f64>> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let moov_bytes = read_top_level_moov(&mut f, file_len)?;

    let mut movie_timescale: Option<u32> = None;
    let mut traks: Vec<&[u8]> = Vec::new();

    for (kind, payload) in BoxIter::new(&moov_bytes) {
        match &kind {
            b"mvex" => return None, // fragmented MP4: keyframes live in moof boxes
            b"mvhd" => movie_timescale = parse_mvhd_timescale(payload),
            b"trak" => traks.push(payload),
            _ => {}
        }
    }
    let movie_ts = movie_timescale.filter(|&ts| ts > 0)?;

    for trak in traks {
        let mut mdia_bytes: Option<&[u8]> = None;
        let mut edts_bytes: Option<&[u8]> = None;
        for (kind, payload) in BoxIter::new(trak) {
            match &kind {
                b"mdia" => mdia_bytes = Some(payload),
                b"edts" => edts_bytes = Some(payload),
                _ => {}
            }
        }
        let Some(mdia) = mdia_bytes else { continue };
        let mut is_video = false;
        let mut media_ts: Option<u32> = None;
        let mut minf_bytes: Option<&[u8]> = None;
        for (kind, payload) in BoxIter::new(mdia) {
            match &kind {
                b"hdlr" => {
                    if payload.len() >= 12 && &payload[8..12] == b"vide" {
                        is_video = true;
                    }
                }
                b"mdhd" => media_ts = parse_mdhd_timescale(payload),
                b"minf" => minf_bytes = Some(payload),
                _ => {}
            }
        }
        if !is_video {
            continue;
        }
        let media_ts = media_ts.filter(|&ts| ts > 0)?;
        let minf = minf_bytes?;
        let stbl = BoxIter::new(minf).find_map(|(k, p)| (&k == b"stbl").then_some(p))?;

        let elst_shift = match edts_bytes {
            Some(edts) => {
                match BoxIter::new(edts).find_map(|(k, p)| (&k == b"elst").then_some(p)) {
                    Some(elst) => parse_elst_shift(elst, movie_ts, media_ts)?,
                    None => 0.0,
                }
            }
            None => 0.0,
        };

        let mut stts_bytes: Option<&[u8]> = None;
        let mut ctts_bytes: Option<&[u8]> = None;
        let mut stss_bytes: Option<&[u8]> = None;
        for (kind, payload) in BoxIter::new(stbl) {
            match &kind {
                b"stts" => stts_bytes = Some(payload),
                b"ctts" => ctts_bytes = Some(payload),
                b"stss" => stss_bytes = Some(payload),
                _ => {}
            }
        }

        let stts = parse_stts(stts_bytes?)?;
        let stss = parse_stss(stss_bytes?)?; // None if no stss -> fallback to ffprobe
        if stss.is_empty() {
            return None;
        }
        let ctts = match ctts_bytes {
            Some(b) => Some(parse_ctts(b)?),
            None => None,
        };

        let mut sorted_sync = stss;
        sorted_sync.sort_unstable();
        sorted_sync.dedup();

        // Walk stts and optional ctts in one pass to compute PTS for every sync sample.
        let mut stts_idx = 0usize;
        let mut stts_used = 0u32;
        let mut cur_sample = 1u64; // 1-based sample index
        let mut cur_dts = 0i64;

        let mut ctts_idx = 0usize;
        let mut ctts_used = 0u32;

        let mut out = Vec::with_capacity(sorted_sync.len());
        for target in sorted_sync {
            let target = target as u64;
            if target < cur_sample {
                return None;
            }
            // Advance stts up to `target`
            let mut to_advance = target - cur_sample;
            while to_advance > 0 {
                let &(count, delta) = stts.get(stts_idx)?;
                let avail = (count - stts_used) as u64;
                let step = to_advance.min(avail);
                cur_dts = cur_dts.checked_add((step as i64).checked_mul(delta as i64)?)?;
                stts_used += step as u32;
                to_advance -= step;
                if stts_used == count {
                    stts_idx += 1;
                    stts_used = 0;
                }
            }
            // Advance ctts up to `target` and read its composition offset
            let mut cts_offset = 0i64;
            if let Some(ref ctts_runs) = ctts {
                let mut c_adv = target - cur_sample;
                while c_adv > 0 {
                    let &(count, _) = ctts_runs.get(ctts_idx)?;
                    let avail = (count - ctts_used) as u64;
                    let step = c_adv.min(avail);
                    ctts_used += step as u32;
                    c_adv -= step;
                    if ctts_used == count {
                        ctts_idx += 1;
                        ctts_used = 0;
                    }
                }
                if let Some(&(_, off)) = ctts_runs.get(ctts_idx) {
                    cts_offset = off;
                }
            }
            cur_sample = target;
            let pts_secs = (cur_dts + cts_offset) as f64 / media_ts as f64 + elst_shift;
            out.push((pts_secs - start_time).max(0.0));
        }
        out.sort_by(|a, b| a.total_cmp(b));
        out.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        return Some(out);
    }
    None
}

/// Cap moov buffer at 64 MiB so corrupt files cannot exhaust memory.
const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;

fn read_top_level_moov(f: &mut File, file_len: u64) -> Option<Vec<u8>> {
    let mut pos = 0u64;
    let mut hdr = [0u8; 8];
    let mut ext = [0u8; 8];
    while pos + 8 <= file_len {
        f.seek(SeekFrom::Start(pos)).ok()?;
        f.read_exact(&mut hdr).ok()?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (box_size, header_len) = match size32 {
            0 => (file_len - pos, 8u64),
            1 => {
                if pos + 16 > file_len {
                    return None;
                }
                f.read_exact(&mut ext).ok()?;
                (u64::from_be_bytes(ext), 16u64)
            }
            n if n >= 8 => (n, 8u64),
            _ => return None,
        };
        if box_size < header_len || pos + box_size > file_len {
            return None;
        }
        if &kind == b"moov" {
            let payload_len = box_size - header_len;
            if payload_len > MAX_MOOV_BYTES {
                return None;
            }
            let mut buf = vec![0u8; payload_len as usize];
            f.read_exact(&mut buf).ok()?;
            return Some(buf);
        }
        pos += box_size;
    }
    None
}

struct BoxIter<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BoxIter<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
}

impl<'a> Iterator for BoxIter<'a> {
    type Item = ([u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos + 8 > self.data.len() {
            return None;
        }
        let size32 = u32::from_be_bytes(self.data[self.pos..self.pos + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = self.data[self.pos + 4..self.pos + 8].try_into().ok()?;
        let (box_size, header_len) = match size32 {
            0 => (self.data.len() - self.pos, 8),
            1 => {
                if self.pos + 16 > self.data.len() {
                    return None;
                }
                let s = u64::from_be_bytes(self.data[self.pos + 8..self.pos + 16].try_into().ok()?);
                (usize::try_from(s).ok()?, 16)
            }
            n if n >= 8 => (n, 8),
            _ => return None,
        };
        let end = self.pos.checked_add(box_size)?;
        if end > self.data.len() || box_size < header_len {
            return None;
        }
        let payload = &self.data[self.pos + header_len..end];
        self.pos = end;
        Some((kind, payload))
    }
}

fn read_be_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn read_be_i32(b: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_be_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn read_be_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

fn read_be_i64(b: &[u8], off: usize) -> Option<i64> {
    Some(i64::from_be_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

fn read_be_i16(b: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_be_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn parse_mvhd_timescale(p: &[u8]) -> Option<u32> {
    let ver = *p.first()?;
    match ver {
        0 => read_be_u32(p, 12),
        1 => read_be_u32(p, 20),
        _ => None,
    }
}

fn parse_mdhd_timescale(p: &[u8]) -> Option<u32> {
    let ver = *p.first()?;
    match ver {
        0 => read_be_u32(p, 12),
        1 => read_be_u32(p, 20),
        _ => None,
    }
}

/// Supports the standard FFmpeg/OBS edit lists (empty, single media_time offset, or one leading
/// empty edit followed by one media_time offset at 1.0x rate). Returns `None` for anything else.
fn parse_elst_shift(p: &[u8], movie_ts: u32, media_ts: u32) -> Option<f64> {
    let ver = *p.first()?;
    let count = read_be_u32(p, 4)? as usize;
    if count == 0 {
        return Some(0.0);
    }
    if count > 2 {
        return None;
    }
    let entry_size = match ver {
        0 => 12usize,
        1 => 20usize,
        _ => return None,
    };
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * entry_size;
        let (seg_dur, media_time, rate_int, rate_frac) = if ver == 0 {
            (
                read_be_u32(p, base)? as u64,
                read_be_i32(p, base + 4)? as i64,
                read_be_i16(p, base + 8)?,
                read_be_i16(p, base + 10)?,
            )
        } else {
            (
                read_be_u64(p, base)?,
                read_be_i64(p, base + 8)?,
                read_be_i16(p, base + 16)?,
                read_be_i16(p, base + 18)?,
            )
        };
        entries.push((seg_dur, media_time, rate_int, rate_frac));
    }
    match entries.as_slice() {
        [(_, media_time, 1, 0)] if *media_time >= 0 => Some(-(*media_time as f64) / media_ts as f64),
        [(empty_dur, -1, _, _), (_, media_time, 1, 0)] if *media_time >= 0 => {
            Some(*empty_dur as f64 / movie_ts as f64 - *media_time as f64 / media_ts as f64)
        }
        _ => None,
    }
}

fn parse_stts(p: &[u8]) -> Option<Vec<(u32, u32)>> {
    let count = read_be_u32(p, 4)? as usize;
    if p.len() < 8 + count.checked_mul(8)? {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * 8;
        out.push((read_be_u32(p, base)?, read_be_u32(p, base + 4)?));
    }
    Some(out)
}

fn parse_ctts(p: &[u8]) -> Option<Vec<(u32, i64)>> {
    let ver = *p.first()?;
    if ver > 1 {
        return None;
    }
    let count = read_be_u32(p, 4)? as usize;
    if p.len() < 8 + count.checked_mul(8)? {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * 8;
        let sample_count = read_be_u32(p, base)?;
        // Match FFmpeg's mov demuxer: treat both v0 and v1 composition offsets as signed 32-bit.
        let offset = read_be_i32(p, base + 4)? as i64;
        out.push((sample_count, offset));
    }
    Some(out)
}

fn parse_stss(p: &[u8]) -> Option<Vec<u32>> {
    let count = read_be_u32(p, 4)? as usize;
    if p.len() < 8 + count.checked_mul(4)? {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        out.push(read_be_u32(p, 8 + i * 4)?);
    }
    Some(out)
}

fn run_ffprobe(tools: &Tools, args: &[&str], path: &Path) -> Result<String> {
    if !path.is_file() {
        return Err(EngineError::Probe(format!("file not found: {}", path.display())));
    }
    let out = tools.cmd(Tool::Ffprobe).args(args).arg(path).output()?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(EngineError::Probe(if msg.is_empty() { "unreadable file".into() } else { msg }));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// mp4 stores titles as `name`, mkv as `title`; OBS may only set the handler name.
fn track_title(tags: &Value) -> Option<String> {
    const GENERIC: [&str; 4] = ["soundhandler", "sound media handler", "soundhandle", "audio"];
    ["title", "name", "handler_name"]
        .iter()
        .filter_map(|k| tags[*k].as_str())
        .map(str::trim)
        .find(|t| !t.is_empty() && !GENERIC.contains(&t.to_lowercase().as_str()))
        .map(str::to_string)
}

fn num(v: &Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64())
}

fn rate(v: &Value) -> Option<f64> {
    let (n, d) = v.as_str()?.split_once('/')?;
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (n > 0.0 && d > 0.0).then(|| n / d)
}
