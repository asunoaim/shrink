mod common;

use shrink_lib::engine::encoder::Encoder;
use shrink_lib::engine::preview::{
    can_remux_for_preview, load_cached_waveform, proxy_job, proxy_remux_job, save_cached_waveform, thumbnail_strip,
};
use shrink_lib::engine::probe::probe;
use shrink_lib::engine::runner::{run_job, CancelFlag};
use shrink_lib::engine::tools::Tool;

#[test]
fn thumbnail_strip_is_one_row_of_count_thumbs() {
    let t = common::tools();
    let dir = common::out_dir();
    let info = probe(&t, &common::fixture_two_tracks()).unwrap();
    let png = dir.path().join("strip.png");
    thumbnail_strip(&t, &info, &png, 12, 90).unwrap();

    let out = t
        .cmd(Tool::Ffprobe)
        .args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"])
        .arg(&png)
        .output()
        .unwrap();
    let dims = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // 640x360 scaled to 90 px tall = 160 px wide, 12 of them side by side
    assert_eq!(dims, "1920,90");
}

#[test]
fn proxy_is_small_seekable_h264() {
    let t = common::tools();
    let dir = common::out_dir();
    let info = probe(&t, &common::fixture_two_tracks()).unwrap();
    let job = proxy_job(&info, &dir.path().join("proxy.mp4"), Encoder::X264);
    let out = run_job(&t, &job, &CancelFlag::new(), &mut |_| {}).unwrap();

    let p = probe(&t, &out).unwrap();
    assert_eq!(p.video_codec, "h264");
    assert!(p.height <= 720);
    assert!((p.duration - info.duration).abs() < 0.2);
    assert_eq!(p.audio_tracks.len(), 1);
    // a keyframe every half second makes scrubbing smooth
    assert!(p.keyframes.len() >= 19, "{:?}", p.keyframes);
}

#[test]
fn timeline_has_audio_peaks_or_falls_back_to_thumbnails() {
    let tools = common::tools();
    let info = probe(&tools, &common::fixture_two_tracks()).unwrap();
    let peaks = shrink_lib::engine::preview::waveform(&tools, &info).unwrap();
    assert_eq!(peaks.len(), 320);
    assert!(peaks.iter().any(|&v| v > 0));
    let silent = probe(&tools, &common::fixture_no_audio()).unwrap();
    assert!(shrink_lib::engine::preview::waveform(&tools, &silent).unwrap().is_empty());

    let dir = common::out_dir();
    let cache = dir.path().join("wave.bin");
    save_cached_waveform(&cache, &peaks).unwrap();
    assert_eq!(load_cached_waveform(&cache), Some(peaks));
}

#[test]
fn mkv_h264_remuxes_losslessly_for_preview() {
    let t = common::tools();
    let dir = common::out_dir();
    let mkv = dir.path().join("obs.mkv");
    let status = t
        .cmd(Tool::Ffmpeg)
        .args(["-hide_banner", "-v", "error", "-y", "-i"])
        .arg(common::fixture_two_tracks())
        .args(["-c", "copy"])
        .arg(&mkv)
        .status()
        .unwrap();
    assert!(status.success());

    let info = probe(&t, &mkv).unwrap();
    assert!(can_remux_for_preview(&info));
    let out = run_job(&t, &proxy_remux_job(&info, &dir.path().join("proxy.mp4")), &CancelFlag::new(), &mut |_| {}).unwrap();
    let p = probe(&t, &out).unwrap();
    assert_eq!(p.video_codec, "h264");
    assert_eq!(p.audio_tracks.len(), 1);
    assert!((p.duration - info.duration).abs() < 0.2);
}

#[test]
fn parallel_jpeg_thumbnail_strip_has_exact_dimensions() {
    let t = common::tools();
    let dir = common::out_dir();
    // 16s clip triggers the parallel chunked thumbnail path (>= 15s)
    let clip = dir.path().join("long16.mp4");
    let status = t
        .cmd(Tool::Ffmpeg)
        .args([
            "-hide_banner", "-v", "error", "-y",
            "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=16",
            "-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(status.success());

    let info = probe(&t, &clip).unwrap();
    let jpg = dir.path().join("strip.jpg");
    thumbnail_strip(&t, &info, &jpg, 12, 72).unwrap();

    let out = t
        .cmd(Tool::Ffprobe)
        .args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"])
        .arg(&jpg)
        .output()
        .unwrap();
    let dims = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // 640x360 scaled to 72 px tall = 128 px wide, 12 tiles = 1536x72
    assert_eq!(dims, "1536,72");
}

#[test]
fn zoomed_waveform_shows_where_the_sound_is() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("beep.mkv");
    // silence, then a tone from 4 s to 6 s
    let ok = t.cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=30:duration=10",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=10,volume=enable='lt(t,4)+gt(t,6)':volume=0",
            "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
        .arg(&src).status().unwrap();
    assert!(ok.success());
    let info = probe(&t, &src).unwrap();
    let part = shrink_lib::engine::preview::waveform_part(&t, &info, 3.0, 4.0).unwrap();
    assert_eq!(part.len(), 1200);
    let loud = |second: f64| part[((second - 3.0) / 4.0 * 1200.0) as usize] > 500;
    assert!(!loud(3.5) && loud(4.5) && loud(5.5) && !loud(6.5));
    assert!(shrink_lib::engine::preview::waveform_part(&t, &info, 0.0, 9999.0).unwrap().is_empty());
}

#[test]
fn thumbnails_fill_the_strip_after_the_last_keyframe() {
    let t = common::tools();
    let dir = common::out_dir();
    let src = dir.path().join("sparse.mp4");
    // one keyframe in 8 s of white
    let ok = t.cmd(Tool::Ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i", "color=white:size=320x180:rate=30:duration=8",
            "-c:v", "libx264", "-preset", "ultrafast", "-g", "9999", "-pix_fmt", "yuv420p"])
        .arg(&src).status().unwrap();
    assert!(ok.success());
    let strip = dir.path().join("strip.jpg");
    thumbnail_strip(&t, &probe(&t, &src).unwrap(), &strip, 24, 72).unwrap();
    let out = t.cmd(Tool::Ffmpeg).args(["-v", "error", "-i"]).arg(&strip)
        .args(["-vf", "crop=iw/24:ih:iw*23/24:0,scale=1:1", "-pix_fmt", "gray", "-f", "rawvideo", "-"]).output().unwrap();
    assert!(out.stdout[0] > 200, "last picture is dark: {}", out.stdout[0]);
}
