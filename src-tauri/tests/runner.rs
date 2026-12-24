mod common;

use shrink_lib::engine::encoder::{detect, Encoder};
use shrink_lib::engine::plan::{plan, ExportJob, ExportRequest, JobKind, Mode, Section};
use shrink_lib::engine::probe::probe;
use shrink_lib::engine::runner::{run_all, run_all_parallel, run_job, CancelFlag, ClipOutcome, RunEvent};
use shrink_lib::engine::tools::{Tool, Tools};
use shrink_lib::engine::EngineError;
use std::path::Path;

const KIB: u64 = 1024;

fn jobs_for(src: &Path, out: &Path, sections: &[(f64, f64)], mode: Mode, audio: &[usize], enc: Encoder) -> Vec<ExportJob> {
    let t = common::tools();
    let info = probe(&t, src).unwrap();
    let req = ExportRequest {
        sections: sections.iter().map(|&(start, end)| Section { start, end, number: None }).collect(),
        mode,
        audio_tracks: audio.to_vec(),
        out_dir: out.to_path_buf(),
    };
    plan(&info, &req, enc, &|p| p.exists()).unwrap()
}

/// Hashes of the first `n` decoded video frames, starting at `ss` seconds.
fn frame_hashes(t: &Tools, file: &Path, ss: f64, n: u32) -> Vec<String> {
    let out = t
        .cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-ss", &ss.to_string(), "-i"])
        .arg(file)
        .args(["-map", "0:v:0", "-frames:v", &n.to_string(), "-fps_mode", "passthrough", "-f", "framemd5", "-"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.rsplit(',').next().unwrap().trim().to_string())
        .collect()
}

fn run_ok(job: &ExportJob) -> std::path::PathBuf {
    run_job(&common::tools(), job, &CancelFlag::new(), &mut |_| {}).unwrap()
}

#[test]
fn original_export_is_lossless_from_the_keyframe() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = common::fixture_two_tracks();
    let jobs = jobs_for(&src, dir.path(), &[(3.4, 6.0)], Mode::Original, &[0, 1], Encoder::X264);
    let out = run_ok(&jobs[0]);

    let info = probe(&t, &out).unwrap();
    // The final audio packet can extend a little past the video.
    assert!((info.duration - 3.0).abs() < 0.025, "duration {}", info.duration);
    assert_eq!(info.audio_tracks.len(), 2, "tracks stay separate");

    let expected = frame_hashes(&t, &src, 3.0, 180);
    assert_eq!(expected.len(), 180);
    assert_eq!(frame_hashes(&t, &out, 0.0, 200), expected);
}

#[test]
fn original_trim_stops_before_the_next_reference_frame() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = common::fixture_no_audio();
    let expected = frame_hashes(&t, &src, 1.0, 120);
    assert_eq!(expected.len(), 120);
    let cuts = [(1.0, 3.0), (1.0, 1.0 + 118.0 / 60.0)];
    let jobs = jobs_for(&src, dir.path(), &cuts, Mode::Original, &[], Encoder::X264);
    for (job, limit) in jobs.iter().zip([120, 118]) {
        let out = run_ok(job);
        let frames = frame_hashes(&t, &out, 0.0, 140);
        // Between reference frames the last few pictures can depend on a later one.
        let min = if limit == 120 { 120 } else { limit - 3 };
        assert!((min..=limit).contains(&frames.len()), "got {} frames for {limit}", frames.len());
        assert_eq!(frames, expected[..frames.len()]);
        let duration = probe(&t, &out).unwrap().duration;
        assert!((duration - frames.len() as f64 / 60.0).abs() < 0.001, "duration {duration}");
    }
}

#[test]
fn original_mkv_trim_keeps_the_requested_interval_after_an_early_seek() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("source.mkv");
    let status = t.cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-i"]).arg(common::fixture_two_tracks())
        .args(["-map", "0", "-c", "copy"]).arg(&src).status().unwrap();
    assert!(status.success());
    let job = &jobs_for(&src, dir.path(), &[(1.1, 3.0)], Mode::Original, &[0, 1], Encoder::X264)[0];
    let out = run_ok(job);
    let expected = frame_hashes(&t, &src, 1.0, 120);
    assert_eq!(expected.len(), 120);
    assert_eq!(frame_hashes(&t, &out, 0.0, 140), expected);
    let info = probe(&t, &out).unwrap();
    assert_eq!(info.audio_tracks.len(), 2);
    assert!((info.duration - 2.0).abs() < 0.05, "duration {}", info.duration);
}

#[test]
fn shrink_stays_under_target_and_mixes_audio() {
    let t = common::tools();
    let dir = common::out_dir();
    let target = 300 * KIB;
    let mode = Mode::Shrink { target_bytes: target, format: None };
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 8.0)], mode, &[0, 1], detect(&t));
    let out = run_ok(&jobs[0]);

    let size = std::fs::metadata(&out).unwrap().len();
    assert!(size <= target, "{size} > {target}");
    let info = probe(&t, &out).unwrap();
    assert_eq!(info.video_codec, "h264");
    assert_eq!(info.audio_tracks.len(), 1);
    assert!((info.duration - 8.0).abs() < 0.1, "duration {}", info.duration);
}

#[test]
fn shrink_without_audio_source_works() {
    let dir = common::out_dir();
    let mode = Mode::Shrink { target_bytes: 400 * KIB, format: None };
    let jobs = jobs_for(&common::fixture_no_audio(), dir.path(), &[(1.0, 5.0)], mode, &[], Encoder::X264);
    let info = probe(&common::tools(), &run_ok(&jobs[0])).unwrap();
    assert!(info.audio_tracks.is_empty());
}

#[test]
fn cancel_before_start_writes_nothing() {
    let dir = common::out_dir();
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 9.0)], Mode::Original, &[0], Encoder::X264);
    let cancel = CancelFlag::new();
    cancel.cancel();
    let r = run_job(&common::tools(), &jobs[0], &cancel, &mut |_| {});
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert!(!jobs[0].output.exists());
}

#[test]
fn cancel_during_job_removes_the_partial_file() {
    let dir = common::out_dir();
    let mode = Mode::Shrink { target_bytes: 2048 * KIB, format: None };
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 10.0)], mode, &[0], Encoder::X264);
    let cancel = CancelFlag::new();
    let c = cancel.clone();
    let r = run_job(&common::tools(), &jobs[0], &cancel, &mut |_| c.cancel());
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert!(!jobs[0].output.exists());
}

#[test]
fn progress_rises_and_finishes_at_one() {
    let dir = common::out_dir();
    let mode = Mode::Shrink { target_bytes: 2048 * KIB, format: None };
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 10.0)], mode, &[0], Encoder::X264);
    let mut seen = Vec::new();
    run_job(&common::tools(), &jobs[0], &CancelFlag::new(), &mut |f| seen.push(f)).unwrap();
    assert!(!seen.is_empty());
    assert!(seen.windows(2).all(|w| w[1] >= w[0]), "{seen:?}");
    assert!(seen.iter().all(|f| (0.0..=1.0).contains(f)), "{seen:?}");
    assert_eq!(*seen.last().unwrap(), 1.0);
}

#[test]
fn a_failing_clip_does_not_stop_the_others() {
    let dir = common::out_dir();
    let mut jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 2.0), (3.0, 5.0)], Mode::Original, &[0], Encoder::X264);
    jobs[0].output = dir.path().join("missing folder").join("x.mp4");

    let mut events = Vec::new();
    let outcomes = run_all(&common::tools(), &jobs, &CancelFlag::new(), &mut |e| events.push(e));
    assert!(matches!(outcomes[0], ClipOutcome::Failed { .. }), "{:?}", outcomes[0]);
    assert!(matches!(outcomes[1], ClipOutcome::Done { .. }), "{:?}", outcomes[1]);
    assert!(events.iter().any(|e| matches!(e, RunEvent::ClipStarted { clip_number: 2, clip_count: 2 })));
    assert!(!jobs[0].output.exists());
}

#[test]
fn cancel_marks_remaining_clips_cancelled() {
    let dir = common::out_dir();
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 2.0), (3.0, 5.0)], Mode::Original, &[0], Encoder::X264);
    let cancel = CancelFlag::new();
    let c = cancel.clone();
    let outcomes = run_all(&common::tools(), &jobs, &cancel, &mut |e| {
        if matches!(e, RunEvent::ClipFinished { clip_number: 1, .. }) {
            c.cancel();
        }
    });
    assert!(matches!(outcomes[0], ClipOutcome::Done { .. }));
    assert_eq!(outcomes[1], ClipOutcome::Cancelled);
}

#[test]
fn paths_with_spaces_and_umlauts_work() {
    let dir = common::out_dir();
    let src = common::copy_fixture(&common::fixture_two_tracks(), dir.path(), "Replay (ä) 1.mp4");
    let jobs = jobs_for(&src, dir.path(), &[(1.0, 3.0)], Mode::Original, &[0], Encoder::X264);
    let out = run_ok(&jobs[0]);
    assert!(out.ends_with("Replay (ä) 1 - clip 1.mp4"));
    assert!(out.exists());
}

#[test]
fn a_file_that_appears_after_planning_is_never_overwritten() {
    let dir = common::out_dir();
    let jobs = jobs_for(&common::fixture_two_tracks(), dir.path(), &[(0.0, 2.0)], Mode::Original, &[0], Encoder::X264);
    // another export (or program) creates the same name before this job starts
    std::fs::write(&jobs[0].output, b"someone else's file").unwrap();
    let r = run_job(&common::tools(), &jobs[0], &CancelFlag::new(), &mut |_| {});
    assert!(r.is_err(), "{r:?}");
    assert_eq!(std::fs::read(&jobs[0].output).unwrap(), b"someone else's file");
}

#[cfg(windows)]
#[test]
fn ffmpeg_is_killed_when_its_job_object_closes() {
    use shrink_lib::engine::process_job::ProcessJob;
    use std::time::{Duration, Instant};
    let job = ProcessJob::new().unwrap();
    let mut child = common::tools()
        .cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=60", "-f", "null", "-"])
        .spawn()
        .unwrap();
    job.assign(&child).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(child.try_wait().unwrap().is_none(), "ffmpeg should still be running");
    let t = Instant::now();
    drop(job); // what happens to the app's job handle when the app exits
    child.wait().unwrap(); // (killed processes report exit code 0, so only timing proves it)
    assert!(t.elapsed() < Duration::from_secs(5), "ran {:?} of a 60 s real-time job", t.elapsed());
}

#[test]
fn hw_decode_failure_falls_back_cleanly_to_cpu_decode() {
    let t = common::tools();
    let dir = common::out_dir();
    // 4:4:4 H.264 is unsupported by standard 4:2:0 NVDEC -> CUDA hw_decode must fall back to CPU decode.
    let clip = dir.path().join("yuv444.mp4");
    let status = t
        .cmd(Tool::Ffmpeg)
        .args([
            "-hide_banner", "-v", "error", "-y",
            "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=3",
            "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv444p",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(status.success());

    let mode = Mode::Shrink { target_bytes: 512 * KIB, format: None };
    let mut jobs = jobs_for(&clip, dir.path(), &[(0.0, 3.0)], mode, &[], detect(&t));
    if let JobKind::Encode { hw_decode, .. } = &mut jobs[0].kind {
        *hw_decode = true;
    }
    let out = run_ok(&jobs[0]);
    let size = std::fs::metadata(&out).unwrap().len();
    assert!(size > 0 && size <= 512 * KIB);
}

#[test]
fn parallel_batch_exports_all_clips_in_order() {
    let t = common::tools();
    let dir = common::out_dir();
    let target = 400 * KIB;
    let mode = Mode::Shrink { target_bytes: target, format: None };
    let jobs = jobs_for(
        &common::fixture_two_tracks(),
        dir.path(),
        &[(0.0, 3.0), (3.5, 6.5), (7.0, 10.0)],
        mode,
        &[0],
        detect(&t),
    );
    let mut started = Vec::new();
    let outcomes = run_all_parallel(&t, &jobs, &CancelFlag::new(), &mut |e| {
        if let RunEvent::ClipStarted { clip_number, .. } = e {
            started.push(clip_number);
        }
    });
    assert_eq!(outcomes.len(), 3);
    assert_eq!(started.len(), 3);
    for (i, o) in outcomes.iter().enumerate() {
        match o {
            ClipOutcome::Done { output, size_bytes } => {
                assert!(output.to_string_lossy().ends_with(&format!("clip {}.mp4", i + 1)));
                assert!(*size_bytes > 0 && *size_bytes <= target);
            }
            other => panic!("clip {} failed: {other:?}", i + 1),
        }
    }
}

#[test]
fn parallel_batch_cancel_stops_active_jobs_and_removes_partial_files() {
    let t = common::tools();
    let dir = common::out_dir();
    let mode = Mode::Shrink { target_bytes: 2048 * KIB, format: None };
    let jobs = jobs_for(
        &common::fixture_two_tracks(),
        dir.path(),
        &[(0.0, 9.0), (0.5, 9.5), (1.0, 10.0)],
        mode,
        &[0],
        detect(&t),
    );
    let cancel = CancelFlag::new();
    let c = cancel.clone();
    let outcomes = run_all_parallel(&t, &jobs, &cancel, &mut |e| {
        if matches!(e, RunEvent::Progress { .. }) {
            c.cancel();
        }
    });
    assert_eq!(outcomes.len(), 3);
    assert!(outcomes.iter().any(|o| matches!(o, ClipOutcome::Cancelled)), "{outcomes:?}");
    for (job, outcome) in jobs.iter().zip(outcomes.iter()) {
        if matches!(outcome, ClipOutcome::Cancelled) {
            assert!(!job.output.exists(), "partial cancelled file left behind: {:?}", job.output);
        }
    }
}

#[test]
fn combines_three_clips_in_timeline_order_and_cleans_up() {
    let dir = common::out_dir();
    let src = common::fixture_two_tracks();
    let jobs = jobs_for(&src, dir.path(), &[(7.0, 8.0), (1.0, 2.0), (4.0, 5.0)], Mode::Original, &[0, 1], Encoder::X264);
    let tools = common::tools();
    let file = shrink_lib::engine::runner::prepare_file(&tools, jobs, &CancelFlag::new(), &mut |_| {}).unwrap();
    let info = probe(&tools, &file).unwrap();
    assert_eq!(info.audio_tracks.len(), 2);
    assert!((info.duration - 3.0).abs() < 0.4, "{}", info.duration);
    let frames = frame_hashes(&tools, &file, 0.0, 220);
    for (i, start) in [1.0, 4.0, 7.0].into_iter().enumerate() {
        let expected = frame_hashes(&tools, &src, start + 0.5, 1);
        assert!(frames[i * 60..(i + 1) * 60].contains(&expected[0]));
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn combined_shrink_supports_muted_clips_and_cancellation() {
    use shrink_lib::engine::runner::prepare_file;
    let dir = common::out_dir();
    let mode = Mode::Shrink { target_bytes: 300 * KIB, format: None };
    let jobs = combined_jobs(dir.path(), mode, &[]).unwrap();
    let tools = common::tools();
    let cancel = CancelFlag::new();
    let result = prepare_file(&tools, jobs.clone(), &cancel, &mut |_| cancel.cancel());
    assert!(matches!(result, Err(EngineError::Cancelled)));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let file = prepare_file(&tools, jobs, &CancelFlag::new(), &mut |_| {}).unwrap();
    let info = probe(&tools, &file).unwrap();
    assert!(info.audio_tracks.is_empty());
    assert!((info.duration - 2.7).abs() < 0.1);
    assert!(info.size_bytes <= 300 * KIB);
}

fn combined_jobs(dir: &Path, mode: Mode, audio: &[usize]) -> Result<Vec<ExportJob>, EngineError> {
    let info = probe(&common::tools(), &common::fixture_two_tracks()).unwrap();
    let req = ExportRequest {
        sections: vec![
            Section { start: 5.5, end: 7.0, number: None },
            Section { start: 0.2, end: 1.4, number: None },
        ],
        mode,
        audio_tracks: audio.to_vec(),
        out_dir: dir.to_path_buf(),
    };
    shrink_lib::engine::plan::plan_copy(&info, &req, Encoder::X264, &|p| p.exists())
}

#[test]
fn combined_video_shares_one_limit_including_audio() {
    let dir = common::out_dir();
    let tools = common::tools();
    let format = shrink_lib::engine::quality::Format { width: 320, height: 180, fps: 30.0 };
    for tracks in [&[0][..], &[0, 1][..]] {
        let mode = Mode::Shrink { target_bytes: 180 * KIB, format: Some(format) };
        let jobs = combined_jobs(dir.path(), mode, tracks).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].start, 0.2);
        let file = shrink_lib::engine::runner::prepare_file(&tools, jobs, &CancelFlag::new(), &mut |_| {}).unwrap();
        let info = probe(&tools, &file).unwrap();
        assert!(info.size_bytes <= 180 * KIB);
        assert_eq!(info.audio_tracks.len(), 1);
        assert_eq!(info.height, 180);
        assert!((info.duration - 2.7).abs() < 0.1);
    }
    let tiny = Mode::Shrink { target_bytes: 60 * KIB, format: None };
    assert!(matches!(combined_jobs(dir.path(), tiny, &[0]), Err(EngineError::InvalidRequest(_))));
}

/// Recordings whose container promises more video than it holds.
fn unusable_recordings(t: &Tools, dir: &Path) -> Vec<std::path::PathBuf> {
    let whole = common::fixture_two_tracks();
    let front = dir.join("front.mp4");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-i"]).arg(&whole)
        .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"]).arg(&front).status().unwrap();
    assert!(ok.success());
    // the index is complete, the last 60 % of the data is gone
    let bytes = std::fs::read(&front).unwrap();
    let cut = dir.join("cut.mp4");
    std::fs::write(&cut, &bytes[..bytes.len() * 4 / 10]).unwrap();
    // the picture stops after 2 s, the sound goes on
    let uneven = dir.join("uneven.mp4");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-t", "2", "-i"]).arg(&whole).arg("-i").arg(&whole)
        .args(["-map", "0:v", "-map", "1:a:0", "-c", "copy"]).arg(&uneven).status().unwrap();
    assert!(ok.success());
    vec![cut, uneven]
}

#[test]
fn a_clip_without_usable_video_fails_and_leaves_nothing() {
    let t = common::tools();
    let dir = common::out_dir();
    for src in unusable_recordings(&t, dir.path()) {
        let out = common::out_dir();
        for mode in [Mode::Original, Mode::Shrink { target_bytes: 400 * KIB, format: None }] {
            for audio in [&[0][..], &[][..]] {
                let job = &jobs_for(&src, out.path(), &[(7.0, 9.0)], mode.clone(), audio, Encoder::X264)[0];
                let r = run_job(&t, job, &CancelFlag::new(), &mut |_| {});
                assert!(r.is_err(), "{src:?} {mode:?} {audio:?}");
                assert!(!job.output.exists());
            }
        }
    }
}

#[test]
fn finished_mp4_and_mkv_report_their_video_length() {
    let t = common::tools();
    let dir = common::out_dir();
    let mkv = dir.path().join("a.mkv");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-i"]).arg(common::fixture_two_tracks())
        .args(["-map", "0", "-c", "copy"]).arg(&mkv).status().unwrap();
    assert!(ok.success());
    for file in [common::fixture_two_tracks(), mkv] {
        let s = shrink_lib::engine::probe::video_seconds(&t, &file).unwrap().unwrap();
        assert!((s - 10.0).abs() < 0.1, "{file:?}: {s}");
    }
}

#[test]
fn a_mix_of_loud_tracks_does_not_clip() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("loud.mkv");
    let ok = t.cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30:duration=3",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=3,volume=16dB",
            "-f", "lavfi", "-i", "sine=frequency=570:duration=3,volume=16dB",
            "-map", "0:v", "-map", "1:a", "-map", "2:a", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "pcm_s16le"])
        .arg(&src).status().unwrap();
    assert!(ok.success());
    let mode = Mode::Shrink { target_bytes: 400 * KIB, format: None };
    let out = run_ok(&jobs_for(&src, dir.path(), &[(0.0, 3.0)], mode, &[0, 1], Encoder::X264)[0]);
    let log = t.cmd(Tool::Ffmpeg)
        .args(["-hide_banner", "-i"]).arg(&out)
        .args(["-af", "volumedetect", "-vn", "-f", "null", "-"]).output().unwrap();
    let log = String::from_utf8_lossy(&log.stderr).into_owned();
    let peak: f64 = log.split("max_volume: ").nth(1).and_then(|s| s.split(' ').next()).unwrap().parse().unwrap();
    // without the limiter this mix is flattened at 0 dB
    assert!((-6.0..-0.3).contains(&peak), "peak {peak} dB");
}

/// Value of one video stream field of `file`, as ffprobe prints it.
fn stream_field(t: &Tools, file: &Path, field: &str) -> String {
    let out = t.cmd(Tool::Ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", &format!("stream={field}"), "-of", "csv=p=0"])
        .arg(file).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().trim_end_matches(',').to_string()
}

#[test]
fn a_rotated_phone_video_keeps_its_shape() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("phone.mp4");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-display_rotation:v:0", "90", "-i"]).arg(common::fixture_no_audio())
        .args(["-c", "copy"]).arg(&src).status().unwrap();
    assert!(ok.success());
    let info = probe(&t, &src).unwrap();
    assert_eq!((info.width, info.height, info.rotated), (360, 640, true));

    let small = shrink_lib::engine::quality::Format { width: 180, height: 320, fps: 30.0 };
    for (format, size) in [(None, (360, 640)), (Some(small), (180, 320))] {
        let mode = Mode::Shrink { target_bytes: 300 * KIB, format };
        let out = run_ok(&jobs_for(&src, dir.path(), &[(1.0, 4.0)], mode, &[], Encoder::X264)[0]);
        let made = probe(&t, &out).unwrap();
        assert_eq!((made.width, made.height, made.rotated), (size.0, size.1, false));
    }
}

#[test]
fn hdr_becomes_labelled_normal_colour() {
    let t = common::tools();
    for transfer in ["smpte2084", "arib-std-b67"] {
        let dir = common::out_dir();
        let src = dir.path().join("hdr.mp4");
        let ok = t.cmd(Tool::Ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=3", "-vf",
                &format!("format=yuv420p10le,setparams=range=tv:color_trc={transfer}:color_primaries=bt2020:colorspace=bt2020nc"),
                "-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&src).status().unwrap();
        assert!(ok.success());
        assert!(probe(&t, &src).unwrap().hdr, "{transfer}");
        let small = shrink_lib::engine::quality::Format { width: 320, height: 180, fps: 30.0 };
        for format in [None, Some(small)] {
            let mode = Mode::Shrink { target_bytes: 300 * KIB, format };
            let out = run_ok(&jobs_for(&src, dir.path(), &[(0.5, 2.5)], mode, &[], Encoder::X264)[0]);
            assert_eq!(stream_field(&t, &out, "color_transfer"), "bt709");
            assert_eq!(stream_field(&t, &out, "pix_fmt"), "yuv420p");
            assert!(!probe(&t, &out).unwrap().hdr);
        }
        let copy = run_ok(&jobs_for(&src, dir.path(), &[(0.0, 2.0)], Mode::Original, &[], Encoder::X264)[0]);
        assert!(probe(&t, &copy).unwrap().hdr, "a lossless copy stays HDR");
    }
}

#[test]
fn private_tags_stay_behind_and_rotation_does_not() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("tagged.mp4");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-display_rotation:v:0", "90", "-i"]).arg(common::fixture_two_tracks())
        .args(["-map", "0", "-c", "copy", "-metadata", "location=+12.3456-065.4321/", "-metadata", "title=SECRET",
            "-metadata", "comment=SECRET", "-metadata", "artist=SECRET", "-metadata", "creation_time=2026-01-01T00:00:00Z"])
        .arg(&src).status().unwrap();
    assert!(ok.success());
    let tags = |file: &Path| {
        let out = t.cmd(Tool::Ffprobe).args(["-v", "error", "-show_entries", "format_tags:stream_tags", "-of", "json"])
            .arg(file).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(tags(&src).contains("SECRET") && tags(&src).contains("12.34"), "{}", tags(&src));

    for mode in [Mode::Original, Mode::Shrink { target_bytes: 300 * KIB, format: None }] {
        let original = mode == Mode::Original;
        let jobs = jobs_for(&src, dir.path(), &[(1.0, 3.0), (5.0, 7.0)], mode, &[0, 1], Encoder::X264);
        let single = run_ok(&jobs[0]);
        let joined = shrink_lib::engine::runner::prepare_file(&t, vec![jobs[0].clone(), jobs[1].clone()]
            .into_iter().map(|mut j| { j.output = dir.path().join(format!("p{}.mp4", j.clip_number)); j }).collect(),
            &CancelFlag::new(), &mut |_| {}).unwrap();
        for file in [&single, &joined] {
            let left = tags(file);
            assert!(!left.contains("SECRET") && !left.contains("12.34") && !left.contains("2026-01-01"), "{left}");
            let info = probe(&t, file).unwrap();
            assert_eq!((info.width, info.height), (360, 640), "still upright");
            assert_eq!(info.rotated, original);
        }
        std::fs::remove_file(single).unwrap();
        std::fs::remove_file(joined).unwrap();
    }
}

#[test]
}

#[test]
#[test]
fn lost_picture_fails_but_a_recording_that_ends_on_a_still_picture_is_fine() {
    let t = common::tools();
    let dir = common::out_dir();
    let make = |name: &str, seconds: &str| {
        let file = dir.path().join(name);
        let ok = t.cmd(Tool::Ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", &format!("testsrc2=size=320x180:rate=30:duration={seconds}"),
                "-f", "lavfi", "-i", "sine=frequency=440:duration=10", "-c:v", "libx264", "-preset", "ultrafast",
                "-g", "30", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&file).status().unwrap();
        assert!(ok.success());
        file
    };
    let shrink = || Mode::Shrink { target_bytes: 400 * KIB, format: None };

    // the picture simply ends after 6 of 10 seconds
    let still = make("still.mkv", "6");
    for mode in [Mode::Original, shrink()] {
        run_ok(&jobs_for(&still, dir.path(), &[(0.0, 10.0)], mode, &[0], Encoder::X264)[0]);
    }

    // everything after 6 seconds is there but can't be decoded
    let broken = dir.path().join("broken.mkv");
    let ok = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-i"]).arg(make("whole.mkv", "10"))
        .args(["-map", "0", "-c", "copy", "-bsf:v", "noise=amount='if(gte(n,180),1,0)'"]).arg(&broken).status().unwrap();
    assert!(ok.success());
    let job = jobs_for(&broken, dir.path(), &[(0.0, 10.0)], shrink(), &[0], Encoder::X264).remove(0);
    let r = run_job(&t, &job, &CancelFlag::new(), &mut |_| {});
    assert!(matches!(r, Err(EngineError::Damaged(_))), "{r:?}");
    assert!(!job.output.exists());
}
