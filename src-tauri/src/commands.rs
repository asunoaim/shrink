//! The bridge between the screen and the engine. Commands stay thin: all logic
//! lives in `engine`, which is tested on its own.

use crate::clipboard;
use crate::engine::encoder::{self, Encoder};
use crate::engine::naming;
use crate::engine::plan::{self, ExportJob, ExportRequest};
use crate::engine::preview;
use crate::engine::probe::{self, ClipInfo};
use crate::engine::quality::{self, Format, SizeAdvice};
use crate::engine::runner::{self, CancelFlag, ClipOutcome, RunEvent};
use crate::engine::tools::Tools;
use crate::engine::{EngineError, Result};
use crate::settings::{self, Settings};
use serde::Serialize;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Emitter, Manager, State};

const THUMB_COUNT: u32 = 24;
const THUMB_HEIGHT: u32 = 72;

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct OpenClip {
    info: ClipInfo,
    keyframes_ready: bool,
}

#[derive(Default)]
struct EncoderSlot {
    value: Option<Encoder>,
    detecting: bool,
}

type KeyframeWaiter = Arc<(Mutex<Option<std::result::Result<Vec<f64>, String>>>, Condvar)>;

pub struct AppState {
    tools: Mutex<Option<Tools>>,
    encoder: Arc<(Mutex<EncoderSlot>, Condvar)>,
    clip: Mutex<Option<OpenClip>>,
    preprobed: Mutex<Option<(PathBuf, ClipInfo)>>,
    keyframe_scans: Mutex<HashMap<PathBuf, KeyframeWaiter>>,
    cancel: Mutex<Option<CancelFlag>>,
    proxy_cancel: Mutex<Option<CancelFlag>>,
    /// One export at a time, so two runs can't race for the same file names.
    exporting: Arc<AtomicBool>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            tools: Mutex::new(None),
            encoder: Arc::new((Mutex::new(EncoderSlot::default()), Condvar::new())),
            clip: Mutex::new(None),
            preprobed: Mutex::new(None),
            keyframe_scans: Mutex::new(HashMap::new()),
            cancel: Mutex::new(None),
            proxy_cancel: Mutex::new(None),
            exporting: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl AppState {
    fn tools(&self) -> Result<Tools> {
        let mut t = self.tools.lock().unwrap();
        if t.is_none() {
            *t = Some(Tools::locate()?);
        }
        Ok(t.clone().unwrap())
    }

    /// Non-blocking peek of the detected/cached encoder so `open_clip` never stalls at startup.
    fn cached_encoder(&self) -> Option<Encoder> {
        self.encoder.0.lock().unwrap().value
    }

    /// Wait for startup detection (or detect on demand) when an export/proxy needs the encoder.
    fn wait_encoder(&self, app: &AppHandle, tools: &Tools) -> Encoder {
        let (lock, cvar) = &*self.encoder;
        let mut slot = lock.lock().unwrap();
        loop {
            if let Some(enc) = slot.value {
                return enc;
            }
            if slot.detecting {
                slot = cvar.wait(slot).unwrap();
                continue;
            }
            slot.detecting = true;
            break;
        }
        drop(slot);

        let detected = detect_and_cache_encoder(app, tools);
        let mut slot = lock.lock().unwrap();
        slot.value = Some(detected);
        slot.detecting = false;
        cvar.notify_all();
        let _ = app.emit("encoder-ready", detected);
        detected
    }

    fn clip(&self) -> Result<ClipInfo> {
        self.clip
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.info.clone())
            .ok_or_else(|| EngineError::InvalidRequest("no clip is open".into()))
    }

    fn set_clip(&self, info: ClipInfo) {
        self.cancel_proxy();
        *self.clip.lock().unwrap() = Some(OpenClip { info, keyframes_ready: false });
    }

    fn start_proxy_cancel(&self) -> CancelFlag {
        let mut guard = self.proxy_cancel.lock().unwrap();
        if let Some(prev) = guard.take() {
            prev.cancel();
        }
        let next = CancelFlag::new();
        *guard = Some(next.clone());
        next
    }

    fn cancel_proxy(&self) {
        if let Some(prev) = self.proxy_cancel.lock().unwrap().take() {
            prev.cancel();
        }
    }

    fn store_preprobed(&self, info: ClipInfo) {
        *self.preprobed.lock().unwrap() = Some((info.path.clone(), info));
    }

    fn take_preprobed(&self, path: &Path) -> Option<ClipInfo> {
        let mut guard = self.preprobed.lock().unwrap();
        if guard.as_ref().is_some_and(|(p, _)| p == path) {
            guard.take().map(|(_, info)| info)
        } else {
            None
        }
    }

    /// The open clip, if it is still `path` (results for an older clip are dropped).
    fn clip_if(&self, path: &Path) -> Result<ClipInfo> {
        self.clip()
            .ok()
            .filter(|c| c.path == path)
            .ok_or_else(|| EngineError::InvalidRequest("that clip isn't open anymore".into()))
    }

    /// The open clip's keyframes if `path` is still open, read under one lock so a
    /// concurrent store can't be observed half-applied: `Ok(Some(k))` once ready,
    /// `Ok(None)` if a scan is still needed, `Err` if that clip isn't open anymore.
    fn ready_keyframes(&self, path: &Path) -> Result<Option<Vec<f64>>> {
        match self.clip.lock().unwrap().as_ref() {
            Some(c) if c.info.path == path => Ok(c.keyframes_ready.then(|| c.info.keyframes.clone())),
            _ => Err(EngineError::InvalidRequest("that clip isn't open anymore".into())),
        }
    }

    fn store_keyframes(&self, path: &Path, keyframes: Vec<f64>) -> Result<()> {
        let mut guard = self.clip.lock().unwrap();
        match guard.as_mut() {
            Some(c) if c.info.path == path => {
                c.info.keyframes = keyframes;
                c.keyframes_ready = true;
                Ok(())
            }
            _ => Err(EngineError::InvalidRequest("that clip isn't open anymore".into())),
        }
    }

    /// Claims the one export slot and arms a fresh cancel flag *before* `plan`
    /// runs, so Cancel works while keyframes are still being read. A cancel
    /// during planning, or a planning error, frees the slot again.
    fn begin_export<T>(&self, plan: impl FnOnce() -> Result<T>) -> Result<(T, CancelFlag)> {
        if self.exporting.swap(true, Ordering::SeqCst) {
            return Err(EngineError::InvalidRequest("an export is already running".into()));
        }
        let cancel = CancelFlag::new();
        *self.cancel.lock().unwrap() = Some(cancel.clone());
        let planned = plan().and_then(|v| if cancel.is_cancelled() { Err(EngineError::Cancelled) } else { Ok(v) });
        match planned {
            Ok(v) => Ok((v, cancel)),
            Err(e) => {
                self.exporting.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    fn cancel_export(&self) {
        if let Some(c) = self.cancel.lock().unwrap().as_ref() {
            c.cancel();
        }
    }

    /// Scans once per clip with in-flight deduplication and disk caching; later or
    /// concurrent calls wait for the active scan instead of launching a duplicate probe.
    fn ensure_keyframes(&self, app: Option<&AppHandle>, tools: &Tools, path: &Path) -> Result<Vec<f64>> {
        if let Some(k) = self.ready_keyframes(path)? {
            return Ok(k);
        }

        // Check disk cache first (especially helpful for MKV and non-MP4 clips on reopen)
        let cache_path = app.and_then(|a| cache_file(a, "keyframes", path, "bin").ok());
        if let Some(ref cp) = cache_path {
            if let Some(k) = probe::load_cached_keyframes(cp) {
                self.store_keyframes(path, k.clone())?;
                return Ok(k);
            }
        }

        // Join an already-running scan for this exact path, or register ourselves as the scanner.
        let (waiter, is_owner) = {
            let mut map = self.keyframe_scans.lock().unwrap();
            if let Some(existing) = map.get(path) {
                (Arc::clone(existing), false)
            } else {
                let w: KeyframeWaiter = Arc::new((Mutex::new(None), Condvar::new()));
                map.insert(path.to_path_buf(), Arc::clone(&w));
                (w, true)
            }
        };

        if !is_owner {
            let (lock, cvar) = &*waiter;
            let mut guard = lock.lock().unwrap();
            while guard.is_none() {
                guard = cvar.wait(guard).unwrap();
            }
            return match guard.as_ref().unwrap() {
                Ok(k) => {
                    let _ = self.store_keyframes(path, k.clone());
                    Ok(k.clone())
                }
                Err(msg) => Err(EngineError::Probe(msg.clone())),
            };
        }

        // Panic/error-safe cleanup guard so waiting callers can never deadlock.
        struct ScanGuard<'a> {
            state: &'a AppState,
            path: PathBuf,
            waiter: KeyframeWaiter,
            completed: bool,
        }
        impl Drop for ScanGuard<'_> {
            fn drop(&mut self) {
                self.state.keyframe_scans.lock().unwrap().remove(&self.path);
                if !self.completed {
                    let (lock, cvar) = &*self.waiter;
                    let mut g = lock.lock().unwrap();
                    if g.is_none() {
                        *g = Some(Err("keyframe scan aborted".into()));
                    }
                    cvar.notify_all();
                }
            }
        }

        let mut guard = ScanGuard {
            state: self,
            path: path.to_path_buf(),
            waiter: Arc::clone(&waiter),
            completed: false,
        };

        let result = self.clip_if(path).and_then(|info| probe::keyframes(tools, &info));
        match result {
            Ok(k) => {
                if let Some(ref cp) = cache_path {
                    let _ = probe::save_cached_keyframes(cp, &k);
                }
                let store_res = self.store_keyframes(path, k.clone());
                {
                    let (lock, cvar) = &*waiter;
                    *lock.lock().unwrap() = Some(Ok(k.clone()));
                    cvar.notify_all();
                }
                guard.completed = true;
                store_res?;
                Ok(k)
            }
            Err(e) => {
                {
                    let (lock, cvar) = &*waiter;
                    *lock.lock().unwrap() = Some(Err(e.to_string()));
                    cvar.notify_all();
                }
                guard.completed = true;
                Err(e)
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipView {
    pub info: ClipInfo,
    pub thumbs: Option<PathBuf>,
    pub thumb_count: u32,
    pub encoder: Option<Encoder>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportDone {
    outcomes: Vec<ClipOutcome>,
    copied_to_clipboard: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProxyProgress {
    path: PathBuf,
    fraction: f64,
}

/// Quick: stream info only. Never blocks on startup encoder detection.
#[tauri::command]
pub async fn open_clip(app: AppHandle, path: String) -> Result<ClipView> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        let p = PathBuf::from(&path);
        let info = match state.take_preprobed(&p) {
            Some(pre) => pre,
            None => probe::probe_quick(&tools, &p)?,
        };
        allow(&app, &info.path)?;
        let encoder = state.cached_encoder();
        let thumbs = cache_file(&app, "thumbs", &info.path, "jpg")
            .ok()
            .filter(|img| img.is_file());
        if let Some(t) = &thumbs {
            allow(&app, t)?;
        }
        state.set_clip(info.clone());
        Ok(ClipView { info, thumbs, thumb_count: THUMB_COUNT, encoder })
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

#[tauri::command]
pub async fn clip_keyframes(app: AppHandle, path: String) -> Result<Vec<f64>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        state.ensure_keyframes(Some(&app), &tools, Path::new(&path))
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

#[tauri::command]
pub async fn clip_thumbs(app: AppHandle, path: String) -> Result<PathBuf> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        let info = state.clip_if(Path::new(&path))?;
        let img = cache_file(&app, "thumbs", &info.path, "jpg")?;
        if !img.is_file() {
            preview::thumbnail_strip(&tools, &info, &img, THUMB_COUNT, THUMB_HEIGHT)?;
        }
        allow(&app, &img)?;
        Ok(img)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

#[tauri::command]
pub fn size_advice(state: State<'_, AppState>, longest: f64, target_bytes: u64, has_audio: bool) -> Result<SizeAdvice> {
    let c = state.clip()?;
    let src = Format { width: c.width, height: c.height, fps: c.fps };
    Ok(quality::advice(c.size_bytes, c.duration, longest, target_bytes, has_audio, &src))
}

/// Plans the export and starts it in the background. Reuses cached prepared clips when matching,
/// and runs uncached jobs in parallel. Progress arrives as `export-event`, the end as `export-done`.
/// With `joined`, all sections become one file and count as clip 1.
#[tauri::command]
pub async fn start_export(
    app: AppHandle,
    request: ExportRequest,
    copy_to_clipboard: bool,
    joined: Option<bool>,
) -> Result<Vec<ExportJob>> {
    if joined.unwrap_or(false) && request.sections.len() > 1 {
        return start_joined_export(app, request, copy_to_clipboard).await;
    }
    let app_for_plan = app.clone();
    let ((jobs, tools, src_meta), cancel, exporting) = tauri::async_runtime::spawn_blocking(move || {
        let state = app_for_plan.state::<AppState>();
        let planned = state.begin_export(|| {
            let tools = state.tools()?;
            let mut info = state.clip()?;
            if matches!(request.mode, plan::Mode::Original) {
                // lossless cuts need to know where they may start
                info.keyframes = state.ensure_keyframes(Some(&app_for_plan), &tools, &info.path)?;
            }
            let encoder = state.wait_encoder(&app_for_plan, &tools);
            let src_meta = source_fingerprint(&info.path)?;
            Ok((plan::plan(&info, &request, encoder, &|p| p.exists())?, tools, src_meta))
        })?;
        Ok::<_, EngineError>((planned.0, planned.1, state.exporting.clone()))
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))??;

    let thread_jobs = jobs.clone();
    std::thread::spawn(move || {
        let count = thread_jobs.len();
        let mut final_outcomes: Vec<Option<ClipOutcome>> = vec![None; count];
        let mut miss_indices: Vec<usize> = Vec::new();
        let mut miss_jobs: Vec<ExportJob> = Vec::new();

        // Serve any clips already prepared via Compare or Copy directly from cache in milliseconds.
        for (i, job) in thread_jobs.iter().enumerate() {
            if cancel.is_cancelled() {
                let outcome = ClipOutcome::Cancelled;
                let _ = app.emit("export-event", RunEvent::ClipFinished { clip_number: job.clip_number, outcome: outcome.clone() });
                final_outcomes[i] = Some(outcome);
                continue;
            }
            let key = job.logical_cache_key(src_meta.0, src_meta.1);
            let ext = job.output.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
            let cached = prepared_cache_dir(&app, key)
                .ok()
                .and_then(|dir| find_cached_prepared(&dir, ext));
            if let Some(cached_file) = cached {
                let n = job.clip_number;
                let _ = app.emit("export-event", RunEvent::ClipStarted { clip_number: n, clip_count: count });
                let outcome = match runner::copy_file_cancellable(&cached_file, &job.output, &cancel, &mut |fraction| {
                    let _ = app.emit("export-event", RunEvent::Progress { clip_number: n, fraction });
                }) {
                    Ok(size_bytes) => {
                        let _ = app.emit("export-event", RunEvent::Progress { clip_number: n, fraction: 1.0 });
                        ClipOutcome::Done { output: job.output.clone(), size_bytes }
                    }
                    Err(EngineError::Cancelled) => ClipOutcome::Cancelled,
                    Err(e) => ClipOutcome::Failed { error: e.user_message(), detail: e.to_string() },
                };
                let _ = app.emit("export-event", RunEvent::ClipFinished { clip_number: n, outcome: outcome.clone() });
                final_outcomes[i] = Some(outcome);
            } else {
                miss_indices.push(i);
                miss_jobs.push(job.clone());
            }
        }

        if !miss_jobs.is_empty() {
            let miss_outcomes = runner::run_all_parallel(&tools, &miss_jobs, &cancel, &mut |mut e| {
                // Keep total clip_count consistent with the full batch even when some clips hit cache.
                if let RunEvent::ClipStarted { clip_count, .. } = &mut e {
                    *clip_count = count;
                }
                let _ = app.emit("export-event", e);
            });
            for (idx, outcome) in miss_indices.into_iter().zip(miss_outcomes.into_iter()) {
                final_outcomes[idx] = Some(outcome);
            }
        }

        let outcomes: Vec<ClipOutcome> = final_outcomes
            .into_iter()
            .map(|o| o.unwrap_or(ClipOutcome::Cancelled))
            .collect();
        let done: Vec<PathBuf> = outcomes
            .iter()
            .filter_map(|o| match o {
                ClipOutcome::Done { output, .. } => Some(output.clone()),
                _ => None,
            })
            .collect();
        let copied_to_clipboard = copy_to_clipboard && !done.is_empty() && clipboard::copy_files(&done).is_ok();
        exporting.store(false, Ordering::SeqCst);
        let _ = app.emit("export-done", ExportDone { outcomes, copied_to_clipboard });
    });
    Ok(jobs)
}

/// Save every section as one video. It is made in the cache first, so copying it before or after is instant.
async fn start_joined_export(app: AppHandle, request: ExportRequest, copy_to_clipboard: bool) -> Result<Vec<ExportJob>> {
    let app_for_plan = app.clone();
    let ((joined, tools, output, exporting), cancel) = tauri::async_runtime::spawn_blocking(move || {
        let state = app_for_plan.state::<AppState>();
        state.begin_export(|| {
            let tools = state.tools()?;
            let mut info = state.clip()?;
            if matches!(request.mode, plan::Mode::Original) {
                info.keyframes = state.ensure_keyframes(Some(&app_for_plan), &tools, &info.path)?;
            }
            let encoder = state.wait_encoder(&app_for_plan, &tools);
            let joined = JoinedClip::plan(&clip_cache(&app_for_plan)?, &info, &request, encoder)?;
            let stem = info.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
            let output = naming::joined_path(&request.out_dir, &stem, request.sections.len(), &joined.ext, &|p| p.exists());
            Ok((joined, tools, output, state.exporting.clone()))
        })
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))??;

    std::thread::spawn(move || {
        let _ = app.emit("export-event", RunEvent::ClipStarted { clip_number: 1, clip_count: 1 });
        // the last bit is for copying the finished video to its folder
        const MAKING: f64 = 0.95;
        let saved = joined
            .prepare(&tools, &cancel, &mut |f| {
                let _ = app.emit("export-event", RunEvent::Progress { clip_number: 1, fraction: f * MAKING });
            })
            .and_then(|ready| {
                runner::copy_file_cancellable(&ready, &output, &cancel, &mut |f| {
                    let _ = app.emit("export-event", RunEvent::Progress { clip_number: 1, fraction: MAKING + f * (1.0 - MAKING) });
                })
            });
        let outcome = match saved {
            Ok(size_bytes) => ClipOutcome::Done { output: output.clone(), size_bytes },
            Err(EngineError::Cancelled) => ClipOutcome::Cancelled,
            Err(e) => ClipOutcome::Failed { error: e.user_message(), detail: e.to_string() },
        };
        let _ = app.emit("export-event", RunEvent::ClipFinished { clip_number: 1, outcome: outcome.clone() });
        let done = matches!(outcome, ClipOutcome::Done { .. });
        let copied_to_clipboard = copy_to_clipboard && done && clipboard::copy_files(&[output]).is_ok();
        exporting.store(false, Ordering::SeqCst);
        let _ = app.emit("export-done", ExportDone { outcomes: vec![outcome], copied_to_clipboard });
    });
    Ok(Vec::new())
}

/// Several sections as one video, kept in the cache under a name only the same request gets again.
struct JoinedClip {
    jobs: Vec<ExportJob>,
    /// Where the finished video goes. The file name is what people see when they paste it.
    target: PathBuf,
    ext: String,
}

impl JoinedClip {
    fn plan(cache: &Path, info: &ClipInfo, request: &ExportRequest, encoder: Encoder) -> Result<Self> {
        let source = source_fingerprint(&info.path)?;
        let jobs = plan::plan_copy(info, request, encoder, &|_| false)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        "joined-v1".hash(&mut h);
        for job in &jobs {
            job.logical_cache_key(source.0, source.1).hash(&mut h);
        }
        // a shrunk video is one job, whose key doesn't list its cuts
        let mut cuts: Vec<(i64, i64)> = request
            .sections
            .iter()
            .map(|s| ((s.start * 1_000_000.0).round() as i64, (s.end * 1_000_000.0).round() as i64))
            .collect();
        cuts.sort_unstable();
        cuts.hash(&mut h);
        let ext = jobs
            .first()
            .and_then(|j| j.output.extension())
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mp4".into());
        let stem = info.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
        let dir = cache.join(format!("{:016x}", h.finish()));
        let target = naming::joined_path(&dir, &stem, request.sections.len(), &ext, &|_| false);
        Ok(Self { jobs, target, ext })
    }

    fn prepare(self, tools: &Tools, cancel: &CancelFlag, report: &mut dyn FnMut(f64)) -> Result<PathBuf> {
        let dir = self.target.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        if self.target.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            report(1.0);
            return Ok(self.target);
        }
        // made in a hidden folder, so an unfinished video is never mistaken for a finished one
        let work = tempfile::Builder::new().prefix(".tmp-").tempdir_in(dir)?;
        let jobs = self
            .jobs
            .into_iter()
            .map(|mut job| {
                job.output = work.path().join(format!("Combined.{}", self.ext));
                job
            })
            .collect();
        let made = runner::prepare_file(tools, jobs, cancel, report)?;
        commit_temp_file(&made, &self.target)?;
        Ok(self.target)
    }
}

#[tauri::command]
pub async fn waveform(app: AppHandle, path: PathBuf) -> Result<Vec<u16>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        let info = state.clip_if(&path)?;
        if let Ok(cache_path) = cache_file(&app, "waveforms", &info.path, "bin") {
            if let Some(peaks) = preview::load_cached_waveform(&cache_path) {
                return Ok(peaks);
            }
            let peaks = preview::waveform(&tools, &info)?;
            if !peaks.is_empty() {
                let _ = preview::save_cached_waveform(&cache_path, &peaks);
            }
            return Ok(peaks);
        }
        preview::waveform(&tools, &info)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

/// Peaks for the zoomed part of the timeline. Quick to read, so not cached on disk.
#[tauri::command]
pub async fn waveform_part(app: AppHandle, path: PathBuf, start: f64, span: f64) -> Result<Vec<u16>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        let info = state.clip_if(&path)?;
        preview::waveform_part(&tools, &info, start, span)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

/// A file ready for the clipboard or Compare.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedClip {
    path: PathBuf,
    size_bytes: u64,
}

/// Render one clipboard file with the same planner and size checks as Export.
/// The editor checks that the cut still matches before updating the clipboard.
#[tauri::command]
pub async fn prepare_clip(
    app: AppHandle,
    path: PathBuf,
    mut request: ExportRequest,
) -> Result<PreparedClip> {
    let path = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf> {
        let state = app.state::<AppState>();
        if request.sections.len() != 1 {
            let ((joined, tools), cancel) = state.begin_export(|| {
                let tools = state.tools()?;
                let mut info = state.clip_if(&path)?;
                if matches!(request.mode, plan::Mode::Original) {
                    info.keyframes = state.ensure_keyframes(Some(&app), &tools, &path)?;
                }
                let encoder = state.wait_encoder(&app, &tools);
                Ok((JoinedClip::plan(&clip_cache(&app)?, &info, &request, encoder)?, tools))
            })?;
            let result = joined.prepare(&tools, &cancel, &mut |fraction| {
                let _ = app.emit("clip-progress", fraction);
            });
            state.exporting.store(false, std::sync::atomic::Ordering::SeqCst);
            let output = result?;
            allow(&app, &output)?;
            return Ok(output);
        }
        let ((job, tools, cache_dir, friendly_name), cancel) = state.begin_export(|| {
            let tools = state.tools()?;
            let mut info = state.clip_if(&path)?;
            if matches!(request.mode, plan::Mode::Original) {
                info.keyframes = state.ensure_keyframes(Some(&app), &tools, &path)?;
            }
            let encoder = state.wait_encoder(&app, &tools);
            let src_meta = source_fingerprint(&info.path)?;
            request.out_dir = clip_cache(&app)?;
            let mut jobs = plan::plan(&info, &request, encoder, &|_| false)?;
            let job = jobs.remove(0);
            let key = job.logical_cache_key(src_meta.0, src_meta.1);
            let cache_dir = prepared_cache_dir(&app, key)?;
            std::fs::create_dir_all(&cache_dir)?;
            let friendly_name = job
                .output
                .file_name()
                .map(|n| n.to_os_string())
                .ok_or_else(|| EngineError::InvalidRequest("invalid clip name".into()))?;
            Ok((job, tools, cache_dir, friendly_name))
        })?;

        let target_path = cache_dir.join(&friendly_name);
        let ext = target_path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");

        // Instant hit: check exact target filename first so we never copy a file onto its own hard link.
        if target_path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            let _ = app.emit("clip-progress", 1.0_f64);
            state.exporting.store(false, Ordering::SeqCst);
            allow(&app, &target_path)?;
            return Ok(target_path);
        }
        if let Some(existing) = find_cached_prepared(&cache_dir, ext) {
            let alias_result = alias_cached_file(&existing, &target_path, ext, &cancel);
            state.exporting.store(false, Ordering::SeqCst);
            let ready_path = alias_result?;
            let _ = app.emit("clip-progress", 1.0_f64);
            allow(&app, &ready_path)?;
            return Ok(ready_path);
        }

        // Write into a temp file that preserves the real extension so `is_mp4_family()` keeps `+faststart`.
        let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = cache_dir.join(format!(".tmp-{}-{seq}.{ext}", std::process::id()));
        let mut run_job_spec = job;
        run_job_spec.output = tmp_path.clone();

        let result = runner::run_job(&tools, &run_job_spec, &cancel, &mut |fraction| {
            let _ = app.emit("clip-progress", fraction);
        });
        state.exporting.store(false, Ordering::SeqCst);

        let finished_tmp = result?;
        commit_temp_file(&finished_tmp, &target_path)?;
        allow(&app, &target_path)?;
        Ok(target_path)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))??;
    let size_bytes = std::fs::metadata(&path)?.len();
    Ok(PreparedClip { path, size_bytes })
}

/// Move a finished temp file into `target_path` without ever deleting a valid non-empty destination
/// created concurrently. Only replaces stale 0-byte files and always cleans up `tmp` on failure.
fn commit_temp_file(tmp: &Path, target_path: &Path) -> Result<()> {
    if target_path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        let _ = std::fs::remove_file(tmp);
        return Ok(());
    }
    if let Err(first_err) = std::fs::rename(tmp, target_path) {
        if target_path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            let _ = std::fs::remove_file(tmp);
            return Ok(());
        }
        if target_path.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) {
            let _ = std::fs::remove_file(target_path);
            if std::fs::rename(tmp, target_path).is_ok() {
                return Ok(());
            }
        }
        let _ = std::fs::remove_file(tmp);
        return Err(first_err.into());
    }
    Ok(())
}

/// Expose an already-cached clip under a new readable filename (for example after renumbering)
/// using a hard link or an atomic, cancel-aware temp copy so truncated files can never enter cache.
fn alias_cached_file(existing: &Path, target_path: &Path, ext: &str, cancel: &CancelFlag) -> Result<PathBuf> {
    if existing == target_path {
        return Ok(target_path.to_path_buf());
    }
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    if std::fs::hard_link(existing, target_path).is_ok() {
        return Ok(target_path.to_path_buf());
    }
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = target_path.with_file_name(format!(".alias-tmp-{}-{seq}.{ext}", std::process::id()));
    runner::copy_file_cancellable(existing, &tmp, cancel, &mut |_| {})?;
    commit_temp_file(&tmp, target_path)?;
    Ok(target_path.to_path_buf())
}

fn clip_cache(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_cache_dir().map_err(|e| EngineError::InvalidRequest(e.to_string()))?.join("prepared-clips"))
}

fn prepared_cache_dir(app: &AppHandle, key: u64) -> Result<PathBuf> {
    Ok(clip_cache(app)?.join(format!("{key:016x}")))
}

fn find_cached_prepared(cache_dir: &Path, ext: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(cache_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let matches_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext));
        if matches_ext && entry.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Some(path);
        }
    }
    None
}

fn encoder_cache_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|d| d.join("encoder.json"))
}

fn detect_and_cache_encoder(app: &AppHandle, tools: &Tools) -> Encoder {
    let cache = encoder_cache_path(app);
    if let Some(ref p) = cache {
        if let Some(enc) = encoder::load_cached(p, tools) {
            return enc;
        }
    }
    let enc = encoder::detect(tools);
    if enc.is_hardware() {
        if let Some(ref p) = cache {
            let _ = encoder::save_cached(p, tools, enc);
        }
    }
    enc
}

// Clipboard entries refer to files. Keep recent copies available after exit, and prune old
// flat files plus expired hash subdirectories on startup.
fn expire_clips(dir: &Path) {
    for entry in own_entries(dir) {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() {
            let expired = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age.as_secs() > 7 * 86400);
            if expired {
                let _ = std::fs::remove_file(&path);
            }
        } else if meta.is_dir() {
            expire_clips(&path);
            if std::fs::read_dir(&path).ok().is_some_and(|mut it| it.next().is_none()) {
                let _ = std::fs::remove_dir(&path);
            }
        }
    }
}

/// The files in one of shrink's own folders. Nothing when the folder is a link or junction:
/// what it points to may belong to someone else, so it is never listed or deleted.
fn own_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    std::fs::read_dir(dir).map(|entries| entries.flatten().collect()).unwrap_or_default()
}

/// Everything shrink can make again: copied clips, previews and timeline pictures.
const CACHE_KINDS: [&str; 5] = ["prepared-clips", "proxies", "thumbs", "keyframes", "waveforms"];

fn dir_size(dir: &Path) -> u64 {
    own_entries(dir)
        .into_iter()
        .filter_map(|e| e.metadata().ok().map(|m| (e.path(), m)))
        .map(|(path, m)| if m.is_dir() { dir_size(&path) } else { m.len() })
        .sum()
}

/// Delete finished cache files, except those named after `keep` (the open recording).
/// Files being written start with a dot and are left alone.
fn clear_dir(dir: &Path, keep: Option<&str>) {
    for entry in own_entries(dir) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if entry.metadata().is_ok_and(|m| m.is_dir()) {
            clear_dir(&path, keep);
            let _ = std::fs::remove_dir(&path); // only succeeds when empty
        } else if !name.starts_with('.') && !keep.is_some_and(|k| name.starts_with(k)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn cache_total(app: &AppHandle) -> Result<u64> {
    let root = app.path().app_cache_dir().map_err(|e| EngineError::InvalidRequest(e.to_string()))?;
    Ok(CACHE_KINDS.iter().map(|kind| dir_size(&root.join(kind))).sum())
}

/// Bytes in shrink's temporary files.
#[tauri::command]
pub async fn cache_size(app: AppHandle) -> Result<u64> {
    tauri::async_runtime::spawn_blocking(move || cache_total(&app))
        .await
        .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

/// Delete the temporary files and return the bytes left. The open recording keeps its preview.
#[tauri::command]
pub async fn clear_cache(app: AppHandle) -> Result<u64> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if state.exporting.load(Ordering::SeqCst) {
            return Err(EngineError::InvalidRequest("wait until the clip is finished".into()));
        }
        let root = app.path().app_cache_dir().map_err(|e| EngineError::InvalidRequest(e.to_string()))?;
        let open = state.clip().ok().and_then(|info| cache_file(&app, "thumbs", &info.path, "jpg").ok());
        let keep = open.as_deref().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
        for kind in CACHE_KINDS {
            clear_dir(&root.join(kind), keep.as_deref());
        }
        cache_total(&app)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

/// Find ffmpeg, load or detect the graphics-card encoder, and pre-probe any CLI clip
/// while the window opens so the first clip opens immediately.
pub fn warm_up(app: &AppHandle) {
    if let Ok(cache_root) = app.path().app_cache_dir() {
        for kind in CACHE_KINDS {
            expire_clips(&cache_root.join(kind));
        }
    }
    let state = app.state::<AppState>();
    let Ok(tools) = state.tools() else { return };

    // Pre-probe "Open in shrink" CLI argument in parallel with WebView2 startup.
    if let Some(cli_file) = initial_file() {
        let app_probe = app.clone();
        let tools_probe = tools.clone();
        std::thread::spawn(move || {
            if let Ok(info) = probe::probe_quick(&tools_probe, Path::new(&cli_file)) {
                app_probe.state::<AppState>().store_preprobed(info);
            }
        });
    }

    // Load cached encoder immediately or detect asynchronously without blocking `open_clip`.
    let _ = state.wait_encoder(app, &tools);
}

#[tauri::command]
pub fn cancel_export(state: State<'_, AppState>) {
    state.cancel_export();
}

/// A playable copy for clips the built-in player can't decode. Progress arrives
/// as `proxy-progress` ({ path, fraction }). Reused when it already exists.
/// Playable 8-bit 4:2:0 H.264 inside MKV/FLV/TS remuxes losslessly (~30x faster) unless
/// `force_transcode` is set or the remux itself fails (in which case it falls back to transcoding).
#[tauri::command]
pub async fn make_proxy(app: AppHandle, force_transcode: Option<bool>) -> Result<PathBuf> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tools = state.tools()?;
        let info = state.clip()?;
        let cancel = state.start_proxy_cancel();
        let try_remux = !force_transcode.unwrap_or(false) && preview::can_remux_for_preview(&info);

        if try_remux {
            let remux_out = cache_file(&app, "proxies", &info.path, "remux.mp4")?;
            if remux_out.is_file() {
                allow(&app, &remux_out)?;
                return Ok(remux_out);
            }
            match build_proxy_file(&app, &tools, &info, &remux_out, true, None, &cancel) {
                Ok(()) => {
                    allow(&app, &remux_out)?;
                    return Ok(remux_out);
                }
                Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                Err(_) => {
                    // Remux failed (e.g. unsupported container timestamps or stream quirks);
                    // fall back transparently to a transcoded H.264 proxy.
                    let _ = app.emit("proxy-progress", ProxyProgress { path: info.path.clone(), fraction: 0.0 });
                }
            }
        }

        let out = cache_file(&app, "proxies", &info.path, "transcode.mp4")?;
        if !out.is_file() {
            let enc = state.wait_encoder(&app, &tools);
            build_proxy_file(&app, &tools, &info, &out, false, Some(enc), &cancel)?;
        }
        allow(&app, &out)?;
        Ok(out)
    })
    .await
    .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
}

fn build_proxy_file(
    app: &AppHandle,
    tools: &Tools,
    info: &ClipInfo,
    out: &Path,
    remux: bool,
    enc: Option<Encoder>,
    cancel: &CancelFlag,
) -> Result<()> {
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = out.with_file_name(format!(".proxy-tmp-{}-{seq}.mp4", std::process::id()));
    let job = if remux {
        preview::proxy_remux_job(info, &tmp)
    } else {
        preview::proxy_job(info, &tmp, enc.unwrap_or(Encoder::X264))
    };
    let proxy_src = info.path.clone();
    runner::run_job(tools, &job, cancel, &mut |fraction| {
        let _ = app.emit("proxy-progress", ProxyProgress { path: proxy_src.clone(), fraction });
    })?;
    if std::fs::rename(&tmp, out).is_err() {
        let _ = std::fs::remove_file(out);
        if let Err(e) = std::fs::rename(&tmp, out) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    Ok(())
}

/// The file passed on the command line ("Open in shrink").
#[tauri::command]
pub fn initial_file() -> Option<String> {
    std::env::args().skip(1).find(|a| !a.starts_with('-'))
}

#[tauri::command]
pub fn copy_to_clipboard(app: AppHandle, paths: Vec<PathBuf>) -> std::result::Result<(), String> {
    clipboard::copy_files(&paths)?;
    // the seven days start again, also for a clip that was prepared last week
    if let Ok(cache) = clip_cache(&app) {
        for path in paths.iter().filter(|p| p.starts_with(&cache)) {
            touch(path);
        }
    }
    Ok(())
}

fn touch(path: &Path) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

fn settings_path(app: &AppHandle) -> std::result::Result<PathBuf, String> {
    Ok(app.path().app_config_dir().map_err(|e| e.to_string())?.join("settings.json"))
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    settings_path(&app).map(|p| settings::load(&p)).unwrap_or_default()
}

#[tauri::command]
pub fn set_settings(app: AppHandle, settings: Settings) -> std::result::Result<(), String> {
    settings::save(&settings_path(&app)?, &settings).map_err(|e| e.to_string())
}

/// Offloaded so an unreachable network path can't freeze the window or starve Tokio workers.
#[tauri::command]
pub async fn folder_exists(path: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || Path::new(&path).is_dir())
        .await
        .unwrap_or(false)
}

fn allow(app: &AppHandle, path: &Path) -> Result<()> {
    app.asset_protocol_scope()
        .allow_file(path)
        .map_err(|e| EngineError::InvalidRequest(e.to_string()))
}

fn source_fingerprint(source: &Path) -> Result<(u64, u128)> {
    let meta = std::fs::metadata(source)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

/// `<app cache>/<kind>/<hash of path, size, mtime>.<ext>`
fn cache_file(app: &AppHandle, kind: &str, source: &Path, ext: &str) -> Result<PathBuf> {
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| EngineError::InvalidRequest(e.to_string()))?
        .join(kind);
    std::fs::create_dir_all(&dir)?;
    let meta = std::fs::metadata(source)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok().hash(&mut h);
    Ok(dir.join(format!("{:016x}.{ext}", h.finish())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_the_cache_spares_the_open_recording_and_unfinished_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("hash")).unwrap();
        for name in ["aaaa.jpg", "aaaa.remux.mp4", "bbbb.jpg", ".proxy-tmp-1.mp4", "hash/clip 1.mp4"] {
            std::fs::write(d.path().join(name), [0; 10]).unwrap();
        }
        assert_eq!(dir_size(d.path()), 50);
        clear_dir(d.path(), Some("aaaa"));
        let mut left: Vec<_> =
            std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, [".proxy-tmp-1.mp4", "aaaa.jpg", "aaaa.remux.mp4"]);
        clear_dir(d.path(), None);
        assert_eq!(dir_size(d.path()), 10);
    }

    #[cfg(windows)]
    #[test]
    fn a_cache_folder_that_points_elsewhere_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let (elsewhere, cache) = (d.path().join("elsewhere"), d.path().join("cache"));
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::create_dir(&cache).unwrap();
        let precious = elsewhere.join("precious.mp4");
        std::fs::write(&precious, b"x").unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86400);
        std::fs::File::options().write(true).open(&precious).unwrap().set_modified(long_ago).unwrap();
        // both the cache folder itself and a folder inside it
        for link in [d.path().join("thumbs"), cache.join("hash")] {
            let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&elsewhere).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        for dir in [d.path().join("thumbs"), cache] {
            assert_eq!(dir_size(&dir.join("hash")), 0);
            clear_dir(&dir, None);
            expire_clips(&dir);
            assert!(precious.exists(), "{dir:?}");
        }
        assert_eq!(dir_size(&d.path().join("thumbs")), 0);
    }

    #[test]
    fn copying_an_old_clip_again_keeps_it_for_another_week() {
        let d = tempfile::tempdir().unwrap();
        let (old, copied) = (d.path().join("old.mp4"), d.path().join("copied.mp4"));
        for f in [&old, &copied] {
            std::fs::write(f, b"x").unwrap();
            let week_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400);
            std::fs::File::options().write(true).open(f).unwrap().set_modified(week_ago).unwrap();
        }
        touch(&copied);
        expire_clips(d.path());
        assert!(!old.exists() && copied.exists());
    }

    fn info(path: &str) -> ClipInfo {
        ClipInfo {
            path: PathBuf::from(path),
            format_name: String::new(),
            container_ext: "mp4".into(),
            duration: 10.0,
            size_bytes: 1,
            bitrate: 1,
            width: 1920,
            height: 1080,
            fps: 60.0,
            video_codec: "h264".into(),
            pix_fmt: "yuv420p".into(),
            rotated: false,
            hdr: false,
            hdr_transfer: None,
            audio_tracks: vec![],
            keyframes: vec![],
            start_time: 0.0,
        }
    }

    #[test]
    fn keyframes_for_a_clip_that_is_no_longer_open_are_refused() {
        let state = AppState::default();
        state.set_clip(info("C:/a.mp4"));
        state.set_clip(info("C:/b.mp4"));
        assert!(state.store_keyframes(Path::new("C:/a.mp4"), vec![0.0, 1.0]).is_err());
        assert!(state.clip().unwrap().keyframes.is_empty());
        state.store_keyframes(Path::new("C:/b.mp4"), vec![0.0, 2.0]).unwrap();
        assert_eq!(state.clip().unwrap().keyframes, vec![0.0, 2.0]);
        assert_eq!(state.ready_keyframes(Path::new("C:/b.mp4")).unwrap(), Some(vec![0.0, 2.0]));
    }

    #[test]
    fn ready_keyframes_reflects_the_currently_open_clip() {
        let state = AppState::default();
        state.set_clip(info("C:/a.mp4"));
        state.store_keyframes(Path::new("C:/a.mp4"), vec![0.0, 1.0]).unwrap();
        assert_eq!(state.ready_keyframes(Path::new("C:/a.mp4")).unwrap(), Some(vec![0.0, 1.0]));
        assert!(state.ready_keyframes(Path::new("C:/other.mp4")).is_err());

        state.set_clip(info("C:/b.mp4"));
        assert_eq!(state.ready_keyframes(Path::new("C:/b.mp4")).unwrap(), None);
    }

    #[test]
    fn cancel_while_preparing_stops_the_export_and_frees_the_slot() {
        let state = AppState::default();
        // Cancel arrives while keyframes are still being read
        let r = state.begin_export(|| {
            state.cancel_export();
            Ok(())
        });
        assert!(matches!(r, Err(EngineError::Cancelled)));
        assert!(!state.exporting.load(Ordering::SeqCst));
        // the next export starts with a fresh flag
        let (_, cancel) = state.begin_export(|| Ok(())).unwrap();
        assert!(!cancel.is_cancelled());
        state.cancel_export();
        assert!(cancel.is_cancelled(), "Cancel reaches the running export's flag");
    }

    #[test]
    fn only_one_export_at_a_time_and_a_planning_error_frees_the_slot() {
        let state = AppState::default();
        let _running = state.begin_export(|| Ok(())).unwrap();
        assert!(matches!(state.begin_export(|| Ok(())), Err(EngineError::InvalidRequest(_))));
        state.exporting.store(false, Ordering::SeqCst);
        let r: Result<((), CancelFlag)> = state.begin_export(|| Err(EngineError::InvalidRequest("no clip is open".into())));
        assert!(r.is_err());
        assert!(!state.exporting.load(Ordering::SeqCst));
    }

    #[test]
    fn prepared_cache_ignores_temp_files_and_finds_matching_extension() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".tmp-1.mp4"), b"partial").unwrap();
        assert!(find_cached_prepared(dir.path(), "mp4").is_none());

        let friendly = dir.path().join("Replay 1 - clip 2.mp4");
        std::fs::write(&friendly, b"ready-video").unwrap();
        assert_eq!(find_cached_prepared(dir.path(), "mp4"), Some(friendly));
        assert!(find_cached_prepared(dir.path(), "mkv").is_none());
    }

    #[test]
    fn a_joined_video_is_reused_only_for_the_same_cuts() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("game.mp4");
        std::fs::write(&source, b"recording").unwrap();
        let mut clip = info(&source.to_string_lossy());
        clip.size_bytes = 100_000_000;
        let target = |mode: &plan::Mode, cuts: &[(f64, f64)]| {
            let request = ExportRequest {
                sections: cuts.iter().map(|&(start, end)| plan::Section { start, end, number: None }).collect(),
                mode: mode.clone(),
                audio_tracks: vec![],
                out_dir: PathBuf::new(),
            };
            JoinedClip::plan(d.path(), &clip, &request, Encoder::X264).unwrap().target
        };
        for mode in [plan::Mode::Original, plan::Mode::Shrink { target_bytes: 10_000_000, format: None }] {
            let first = target(&mode, &[(1.0, 2.0), (4.0, 6.0)]);
            assert_eq!(first, target(&mode, &[(4.0, 6.0), (1.0, 2.0)]), "order doesn't matter");
            // same start and total length, other cuts
            assert_ne!(first, target(&mode, &[(1.0, 3.0), (4.0, 5.0)]));
            assert_eq!(first.file_name().unwrap(), "game - 2 clips.mp4", "the name people see when they paste it");
        }
    }

    #[test]
    fn alias_cached_file_checks_errors_and_never_leaves_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip 1.mp4");
        let dst = dir.path().join("clip 2.mp4");
        std::fs::write(&src, b"full-video-bytes").unwrap();

        // Cancelled alias stops immediately without creating target or temp files
        let cancel = CancelFlag::new();
        cancel.cancel();
        let cancelled = alias_cached_file(&src, &dst, "mp4", &cancel);
        assert!(matches!(cancelled, Err(EngineError::Cancelled)));
        assert!(!dst.exists());

        // Missing source fails cleanly instead of silently succeeding with a partial file
        let missing = dir.path().join("does-not-exist.mp4");
        let err = alias_cached_file(&missing, &dst, "mp4", &CancelFlag::new());
        assert!(err.is_err());
        assert!(!dst.exists());

        // Pre-existing 0-byte target forces hard_link to fail and exercises atomic temp-copy + rename
        std::fs::write(&dst, b"").unwrap();
        let ok = alias_cached_file(&src, &dst, "mp4", &CancelFlag::new()).unwrap();
        assert_eq!(ok, dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"full-video-bytes");
        let leftover_tmps = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".alias-tmp-"));
        assert!(!leftover_tmps, "temp alias file should be renamed away");

        // Fresh hard-link path succeeds and matches content
        let dst2 = dir.path().join("clip 3.mp4");
        let ok2 = alias_cached_file(&src, &dst2, "mp4", &CancelFlag::new()).unwrap();
        assert_eq!(ok2, dst2);
        assert_eq!(std::fs::read(&dst2).unwrap(), b"full-video-bytes");

        // Non-empty destination created concurrently is preserved instead of deleted
        let dst3 = dir.path().join("clip 4.mp4");
        std::fs::write(&dst3, b"existing-valid-clip").unwrap();
        let ok3 = alias_cached_file(&src, &dst3, "mp4", &CancelFlag::new()).unwrap();
        assert_eq!(ok3, dst3);
        assert_eq!(std::fs::read(&dst3).unwrap(), b"existing-valid-clip");
        let leftover_tmps2 = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".alias-tmp-"));
        assert!(!leftover_tmps2, "temp alias file should be cleaned up when destination exists");
    }
}
