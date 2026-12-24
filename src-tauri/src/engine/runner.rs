//! Runs planned jobs through ffmpeg: progress, cancel, cleanup, parallel batching, and the size promise.

use super::encoder::Encoder;
use super::plan::{is_cuda_decodable, ExportJob, JobKind};
use super::probe::{picture_seconds, video_seconds};
use super::process_job::app_job;
use super::tools::{Tool, Tools};
use super::{EngineError, Result};
use serde::Serialize;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

/// Re-encodes allowed per encoder when a file lands over its target.
/// A hardware encoder that can't get under gets the same number of tries with x264.
const MAX_RETRIES: u32 = 2;
/// Lines of ffmpeg's error output kept for the error message.
const LOG_LINES: usize = 12;

#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ClipOutcome {
    Done { output: PathBuf, size_bytes: u64 },
    Failed { error: String, detail: String },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RunEvent {
    ClipStarted { clip_number: usize, clip_count: usize },
    Progress { clip_number: usize, fraction: f64 },
    ClipFinished { clip_number: usize, outcome: ClipOutcome },
}

/// Bitrate for another attempt after landing at `actual` bytes instead of `target`.
pub fn retry_bitrate(current: u64, target: u64, actual: u64) -> u64 {
    (current as f64 * target as f64 / actual as f64 * 0.97) as u64
}

/// Run one job to completion. Progress goes 0..=1 and ends at exactly 1.
/// On cancel or failure the output file is removed.
/// Includes a 3-tier recovery ladder: hardware decode -> CPU decode -> CPU x264.
pub fn run_job(tools: &Tools, job: &ExportJob, cancel: &CancelFlag, on_progress: &mut dyn FnMut(f64)) -> Result<PathBuf> {
    run_job_ex(tools, job, cancel, true, on_progress)
}

/// Internal job runner with control over whether hardware encoder failures immediately fall back
/// to CPU x264 (`true` for solo/retry runs; `false` during parallel GPU waves so failed parallel
/// GPU jobs get retried sequentially on the GPU first).
pub fn run_job_ex(
    tools: &Tools,
    job: &ExportJob,
    cancel: &CancelFlag,
    allow_cpu_fallback: bool,
    on_progress: &mut dyn FnMut(f64),
) -> Result<PathBuf> {
    let mut job = job.clone();
    let planned_bitrate = match job.kind {
        JobKind::Encode { video_bitrate, .. } => video_bitrate,
        JobKind::Copy | JobKind::Remux { .. } => 0,
    };
    let mut attempt = 0;
    loop {
        let mut last = 0.0_f64;
        let mut report = |f: f64| {
            // never go backwards within one attempt, even if ffmpeg's clock wobbles
            let f = f.clamp(0.0, 1.0).max(last);
            last = f;
            on_progress(f);
        };
        // claim the name first; if something else already has it, it isn't ours to touch
        claim(&job.output)?;
        let attempt_result = run_once(tools, job.args(), job.duration, cancel, &mut report).and_then(|()| {
            let len = std::fs::metadata(&job.output).map(|m| m.len()).unwrap_or(0);
            if len == 0 {
                Err(EngineError::Ffmpeg {
                    code: Some(0),
                    log: "ffmpeg exited cleanly but wrote an empty file".into(),
                })
            } else {
                check_video(tools, &job.output, job.duration, &job.kind)?;
                check_nothing_lost(tools, &job)?;
                Ok(len)
            }
        });
        let size = match attempt_result {
            Ok(len) => len,
            Err(EngineError::Cancelled) => {
                let _ = std::fs::remove_file(&job.output);
                return Err(EngineError::Cancelled);
            }
            Err(e @ (EngineError::Ffmpeg { .. } | EngineError::Damaged(_))) => {
                let _ = std::fs::remove_file(&job.output);
                if e.is_disk_full() {
                    return Err(e);
                }
                if let JobKind::Encode { hw_decode, encoder, video_bitrate, .. } = &mut job.kind {
                    // Tier 1: GPU decode failed -> fall back to CPU decode on the same encoder
                    if *hw_decode {
                        *hw_decode = false;
                        continue;
                    }
                    // Tier 2: Hardware encoder failed (e.g. stale cache / driver rollback / RDP) -> CPU x264
                    if encoder.is_hardware() && allow_cpu_fallback {
                        *encoder = Encoder::X264;
                        *hw_decode = false;
                        *video_bitrate = planned_bitrate;
                        attempt = 0;
                        continue;
                    }
                }
                return Err(e);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&job.output);
                return Err(e);
            }
        };
        let JobKind::Encode { target_bytes: Some(target), video_bitrate, encoder, hw_decode, .. } = &mut job.kind else {
            return Ok(job.output);
        };
        if size <= *target {
            return Ok(job.output);
        }
        let _ = std::fs::remove_file(&job.output);
        if attempt < MAX_RETRIES {
            attempt += 1;
            *video_bitrate = retry_bitrate(*video_bitrate, *target, size);
        } else if encoder.is_hardware() {
            // GPU encoders have a floor on some content; x264 honours low rates reliably.
            // Always drop hw_decode too so x264 never receives GPU surfaces.
            *encoder = Encoder::X264;
            *hw_decode = false;
            *video_bitrate = planned_bitrate;
            attempt = 0;
        } else {
            return Err(EngineError::InvalidRequest(format!(
                "couldn't get clip {} under {:.1} MB",
                job.clip_number,
                *target as f64 / 1_048_576.0
            )));
        }
    }
}

/// Join planned clips in timeline order without another round of compression.
pub fn prepare_file(tools: &Tools, jobs: Vec<ExportJob>, cancel: &CancelFlag, report: &mut dyn FnMut(f64)) -> Result<PathBuf> {
    let first = jobs.first().ok_or_else(|| EngineError::InvalidRequest("mark at least one clip".into()))?;
    if jobs.len() == 1 {
        return run_job(tools, first, cancel, report);
    }

    let dir = first.output.parent().unwrap_or_else(|| std::path::Path::new("."));
    let ext = first.output.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_owned();
    if !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(EngineError::InvalidRequest("unsupported video extension".into()));
    }
    let output = super::naming::unique_path(dir, "Combined", &ext, &|p| p.exists());
    let temp = tempfile::tempdir_in(dir)?;
    let list = temp.path().join("clips.ffconcat");
    let mut entries = String::new();
    let total: f64 = jobs.iter().map(|j| j.duration).sum();
    let mut elapsed = 0.0;
    for (i, mut part) in jobs.into_iter().enumerate() {
        // Only generated relative names go into the FFmpeg list.
        let name = format!("part{i}.{ext}");
        part.output = temp.path().join(&name);
        run_job(tools, &part, cancel, &mut |f| report(0.95 * (elapsed + f * part.duration) / total))?;
        entries.push_str(&format!("file {name}\n"));
        elapsed += part.duration;
    }
    std::fs::write(&list, entries)?;
    let mut args = ["-hide_banner", "-nostdin", "-y", "-v", "error", "-progress", "pipe:1", "-nostats",
        "-f", "concat", "-safe", "1", "-i"].map(String::from).to_vec();
    args.push(list.to_string_lossy().into_owned());
    args.extend(["-map", "0", "-c", "copy"].map(String::from));
    args.push(output.to_string_lossy().into_owned());
    claim(&output)?;
    if let Err(e) = run_once(tools, args, total, cancel, &mut |f| report(0.95 + 0.05 * f.clamp(0.0, 1.0))) {
        let _ = std::fs::remove_file(&output);
        return Err(e);
    }
    if let Err(e) = check_video(tools, &output, total, &JobKind::Copy) {
        let _ = std::fs::remove_file(&output);
        return Err(e);
    }
    Ok(output)
}

/// ffmpeg can exit cleanly after writing sound only, or a fraction of a second of video,
/// when a recording is damaged. Preview copies are left to the player.
fn check_video(tools: &Tools, output: &Path, expected: f64, kind: &JobKind) -> Result<()> {
    if matches!(kind, JobKind::Remux { .. } | JobKind::Encode { target_bytes: None, .. }) {
        return Ok(());
    }
    match video_seconds(tools, output) {
        Err(EngineError::Probe(m)) => Err(EngineError::Damaged(m)),
        Err(e) => Err(e),
        Ok(Some(got)) if is_cut_short(got, expected) => {
            Err(EngineError::Damaged(format!("{got:.2} s of video instead of {expected:.2} s")))
        }
        Ok(_) => Ok(()),
    }
}

/// A picture that stops early is fine when the recording's own picture stops there too.
/// When the recording goes on, frames were lost on the way and the clip isn't finished.
fn check_nothing_lost(tools: &Tools, job: &ExportJob) -> Result<()> {
    let parts: Vec<(f64, f64)> = match &job.kind {
        JobKind::Remux { .. } | JobKind::Encode { target_bytes: None, .. } => return Ok(()),
        JobKind::Encode { cuts, .. } if !cuts.is_empty() => cuts.iter().map(|c| (c.start, c.end)).collect(),
        _ => vec![(job.start, job.start + job.duration)],
    };
    let Ok(Some(got)) = video_seconds(tools, &job.output) else { return Ok(()) };
    if job.duration - got <= 1.0 {
        return Ok(()); // nearly every clip ends here, without reading the recording again
    }
    // no answer is no proof of damage
    let Ok(there) = picture_seconds(tools, &job.input, &parts) else { return Ok(()) };
    if there - got > 1.0 {
        return Err(EngineError::Damaged(format!("{got:.2} s of video, the recording has {there:.2} s")));
    }
    Ok(())
}

/// Lossless cuts end a few frames early and a still picture can end early too,
/// so only a file that lost most of its video counts. `check_nothing_lost` looks closer.
fn is_cut_short(got: f64, expected: f64) -> bool {
    got < expected * 0.5 && expected - got > 1.0
}

/// Copy a cached clip to `output` in 1 MiB chunks while checking `cancel` between every chunk
/// and after flushing. Removes partial output on cancellation or I/O error.
pub fn copy_file_cancellable(
    src_path: &Path,
    output: &Path,
    cancel: &CancelFlag,
    on_progress: &mut dyn FnMut(f64),
) -> Result<u64> {
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    claim(output)?;
    let copy_res = (|| -> Result<u64> {
        let mut src = std::fs::File::open(src_path)?;
        let total = src.metadata().map(|m| m.len()).unwrap_or(0);
        let mut dst = std::fs::OpenOptions::new().write(true).truncate(true).open(output)?;
        let mut buf = vec![0u8; 1024 * 1024];
        let mut copied = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
            copied += n as u64;
            if total > 0 {
                on_progress((copied as f64 / total as f64).min(1.0));
            }
        }
        dst.flush()?;
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        Ok(copied)
    })();
    if copy_res.is_err() {
        let _ = std::fs::remove_file(output);
    }
    copy_res
}

fn run_once(tools: &Tools, args: Vec<String>, duration: f64, cancel: &CancelFlag, report: &mut dyn FnMut(f64)) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    let mut child = tools
        .cmd(Tool::Ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(job) = app_job() {
        // killed with the app instead of finishing unchecked in the background
        let _ = job.assign(&child);
    }

    let log = Arc::new(Mutex::new(VecDeque::<String>::new()));
    let stderr = child.stderr.take().expect("stderr is piped");
    let log_writer = Arc::clone(&log);
    let log_thread = std::thread::spawn(move || collect_log(stderr, &log_writer));

    let stdout = child.stdout.take().expect("stdout is piped");
    let mut cancelled = false;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if let Some(us) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = us.trim().parse::<f64>() {
                if duration > 0.0 {
                    report(us / 1e6 / duration);
                }
            }
        } else if line.trim() == "progress=end" {
            report(1.0);
        }
        if cancel.is_cancelled() {
            cancelled = true;
            let _ = child.kill();
            break;
        }
    }
    let status = child.wait()?;
    let _ = log_thread.join();
    if cancelled || cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    if !status.success() {
        let log = log.lock().map(|l| Vec::from(l.clone()).join("\n")).unwrap_or_default();
        return Err(EngineError::Ffmpeg { code: status.code(), log });
    }
    Ok(())
}

/// Create the output file, failing if the name is already taken (ffmpeg's `-y`
/// then only overwrites the empty file this run just made).
pub fn claim(output: &Path) -> Result<()> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(output) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(EngineError::InvalidRequest(format!(
            "{} already exists",
            output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        ))),
        Err(e) => Err(e.into()),
    }
}

fn collect_log(stderr: impl Read, log: &Mutex<VecDeque<String>>) {
    for line in BufReader::new(stderr).lines().map_while(|l| l.ok()) {
        if let Ok(mut l) = log.lock() {
            if l.len() == LOG_LINES {
                l.pop_front();
            }
            l.push_back(line);
        }
    }
}

/// Run every job sequentially in order. A failed clip doesn't stop the rest; after a cancel,
/// the remaining clips are reported as cancelled.
pub fn run_all(tools: &Tools, jobs: &[ExportJob], cancel: &CancelFlag, on_event: &mut dyn FnMut(RunEvent)) -> Vec<ClipOutcome> {
    let count = jobs.len();
    jobs.iter()
        .map(|job| {
            let n = job.clip_number;
            let outcome = if cancel.is_cancelled() {
                ClipOutcome::Cancelled
            } else {
                on_event(RunEvent::ClipStarted { clip_number: n, clip_count: count });
                let result = run_job(tools, job, cancel, &mut |fraction| {
                    on_event(RunEvent::Progress { clip_number: n, fraction })
                });
                match result {
                    Ok(output) => {
                        let size_bytes = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
                        ClipOutcome::Done { output, size_bytes }
                    }
                    Err(EngineError::Cancelled) => ClipOutcome::Cancelled,
                    Err(e) => ClipOutcome::Failed { error: e.user_message(), detail: e.to_string() },
                }
            };
            on_event(RunEvent::ClipFinished { clip_number: n, outcome: outcome.clone() });
            outcome
        })
        .collect()
}

/// Run jobs with workload-aware parallelism (up to 3 concurrent lossless copies or GPU encodes,
/// up to 2 concurrent x264 encodes with split threads).
///
/// For NVENC batches of 2+ clips, assigns slot 0 to CUDA hardware decode while other slots decode
/// on the CPU so both decoders work simultaneously. Failed parallel GPU jobs are held back and
/// retried sequentially on the GPU before allowing CPU fallback or reporting failure.
pub fn run_all_parallel(
    tools: &Tools,
    jobs: &[ExportJob],
    cancel: &CancelFlag,
    on_event: &mut dyn FnMut(RunEvent),
) -> Vec<ClipOutcome> {
    if jobs.len() <= 1 {
        return run_all(tools, jobs, cancel, on_event);
    }

    let (concurrency, is_hw_batch) = match &jobs[0].kind {
        JobKind::Copy | JobKind::Remux { .. } => (jobs.len().min(3), false),
        JobKind::Encode { encoder, .. } if encoder.is_hardware() => (jobs.len().min(3), true),
        // x264 -preset medium already saturates CPU cores; keep sequential so 3-clip batches don't slow down.
        JobKind::Encode { .. } => return run_all(tools, jobs, cancel, on_event),
    };

    let count = jobs.len();
    let outcomes: Arc<Mutex<Vec<Option<ClipOutcome>>>> = Arc::new(Mutex::new(vec![None; count]));
    let retry_indices: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
    let next_idx = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<RunEvent>();

    std::thread::scope(|scope| {
        for slot in 0..concurrency {
            let tx = tx.clone();
            let outcomes = Arc::clone(&outcomes);
            let retry_indices = Arc::clone(&retry_indices);
            let next_idx = Arc::clone(&next_idx);
            scope.spawn(move || loop {
                let idx = next_idx.fetch_add(1, Ordering::SeqCst);
                if idx >= count {
                    break;
                }
                let mut job = jobs[idx].clone();
                let n = job.clip_number;
                if cancel.is_cancelled() {
                    let outcome = ClipOutcome::Cancelled;
                    outcomes.lock().unwrap()[idx] = Some(outcome.clone());
                    let _ = tx.send(RunEvent::ClipFinished { clip_number: n, outcome });
                    continue;
                }

                // Hybrid scheduling: give slot 0 CUDA decode on verified NVENC multi-clip batches,
                // keep other slots on CPU decode so CPU cores + NVDEC run in parallel.
                if let JobKind::Encode { encoder, hw_decode, source_codec, cuts, .. } = &mut job.kind {
                    if slot == 0 && cuts.is_empty() && *encoder == Encoder::Nvenc && is_cuda_decodable(source_codec) {
                        *hw_decode = true;
                    }
                }

                let _ = tx.send(RunEvent::ClipStarted { clip_number: n, clip_count: count });
                let allow_cpu = !is_hw_batch;
                let res = run_job_ex(tools, &job, cancel, allow_cpu, &mut |fraction| {
                    let _ = tx.send(RunEvent::Progress { clip_number: n, fraction });
                });
                match res {
                    Ok(output) => {
                        let size_bytes = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
                        let outcome = ClipOutcome::Done { output, size_bytes };
                        outcomes.lock().unwrap()[idx] = Some(outcome.clone());
                        let _ = tx.send(RunEvent::ClipFinished { clip_number: n, outcome });
                    }
                    Err(EngineError::Cancelled) => {
                        let outcome = ClipOutcome::Cancelled;
                        outcomes.lock().unwrap()[idx] = Some(outcome.clone());
                        let _ = tx.send(RunEvent::ClipFinished { clip_number: n, outcome });
                    }
                    Err(e @ (EngineError::Ffmpeg { .. } | EngineError::Damaged(_))) if is_hw_batch && !e.is_disk_full() => {
                        // Hold back failure and retry sequentially on GPU (with CPU fallback enabled)
                        // in case parallel GPU sessions hit a driver session or VRAM limit.
                        let _ = tx.send(RunEvent::Progress { clip_number: n, fraction: 0.0 });
                        retry_indices.lock().unwrap().push(idx);
                    }
                    Err(e) => {
                        let outcome = ClipOutcome::Failed { error: e.user_message(), detail: e.to_string() };
                        outcomes.lock().unwrap()[idx] = Some(outcome.clone());
                        let _ = tx.send(RunEvent::ClipFinished { clip_number: n, outcome });
                    }
                }
            });
        }
        drop(tx);
        for ev in rx {
            on_event(ev);
        }
    });

    // Sequential retry for any parallel GPU jobs that failed during the concurrent wave.
    let mut retries = retry_indices.lock().unwrap().clone();
    retries.sort_unstable();
    for idx in retries {
        let mut job = jobs[idx].clone();
        let n = job.clip_number;
        if let JobKind::Encode { hw_decode, .. } = &mut job.kind {
            *hw_decode = false;
        }
        let outcome = if cancel.is_cancelled() {
            ClipOutcome::Cancelled
        } else {
            let res = run_job_ex(tools, &job, cancel, true, &mut |fraction| {
                on_event(RunEvent::Progress { clip_number: n, fraction });
            });
            match res {
                Ok(output) => {
                    let size_bytes = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
                    ClipOutcome::Done { output, size_bytes }
                }
                Err(EngineError::Cancelled) => ClipOutcome::Cancelled,
                Err(e) => ClipOutcome::Failed { error: e.user_message(), detail: e.to_string() },
            }
        };
        outcomes.lock().unwrap()[idx] = Some(outcome.clone());
        on_event(RunEvent::ClipFinished { clip_number: n, outcome });
    }

    let final_outcomes: Vec<ClipOutcome> = outcomes
        .lock()
        .unwrap()
        .iter()
        .map(|o| o.clone().unwrap_or(ClipOutcome::Cancelled))
        .collect();
    final_outcomes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_bitrate_scales_down_with_margin() {
        // landed 10% over: next try is 1/1.1 of the rate, minus 3%
        let b = retry_bitrate(1_000_000, 1_000, 1_100);
        assert_eq!(b, (1_000_000.0 * (1000.0 / 1100.0) * 0.97) as u64);
        assert!(b < 1_000_000);
    }

    #[test]
    fn only_a_mostly_missing_video_counts_as_cut_short() {
        assert!(is_cut_short(0.3, 3.0));
        assert!(is_cut_short(0.0, 1.5));
        assert!(!is_cut_short(2.95, 3.0), "a lossless cut ends a few frames early");
        assert!(!is_cut_short(1.8, 3.0));
        assert!(!is_cut_short(0.05, 0.1), "tiny cuts are only checked for a video stream");
    }

    #[test]
    fn cancellable_copy_respects_cancel_and_removes_partial_output() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cached.mp4");
        let dst = dir.path().join("out.mp4");
        // 3 MiB source spans multiple 1 MiB copy chunks
        std::fs::write(&src, vec![0xABu8; 3 * 1024 * 1024]).unwrap();

        let cancel = CancelFlag::new();
        let c = cancel.clone();
        let r = copy_file_cancellable(&src, &dst, &cancel, &mut |_| c.cancel());
        assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
        assert!(!dst.exists(), "cancelled cached copy must delete partial output");

        // Fresh copy without cancel completes with full byte count
        let ok = copy_file_cancellable(&src, &dst, &CancelFlag::new(), &mut |_| {}).unwrap();
        assert_eq!(ok, 3 * 1024 * 1024);
        assert!(dst.is_file());
    }
}
