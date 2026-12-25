<p align="center"><img src="assets/icon.png" width="112" alt="shrink logo"></p>

<h1 align="center">shrink</h1>

A small Windows app for gameplay clips. Mark the good parts, then either

- **save them losslessly**, without re-encoding, in the original quality (for montages), or
- **shrink them to a size you pick**, e.g. 20 MB for Discord, with the best quality shrink can fit.

It uses your graphics card to encode (NVIDIA, AMD or Intel) and falls back to the CPU.

![shrink with three clips marked and the second one selected](docs/screenshot.png)

<sub>The editor screenshot uses a sample recording made from a generated rally image.</sub>

## Download

Get the installer from the [latest release](https://github.com/asunoaim/shrink/releases/latest). shrink tells you when a new version is out and updates with one click.

Windows may show "Windows protected your PC" because the installer isn't signed with a paid certificate. Click **More info → Run anyway**.

## Using it

1. Drop a clip on the window, or right-click a video → **Show more options → Open in shrink**.
2. Drag across the timeline to mark a clip, or press **I** (start) and **O** (end). Repeat to mark more clips. They line up in the sidebar.
3. Pick the largest size a file may have: type it, use the slider, or choose a common one from the arrow. **Original** keeps the full quality. If the size is tight for a clip, shrink lowers its resolution, or its frame rate when that is not enough. The **Picture** menu shows the change and lets you pick something else.
4. Click **Copy** next to a clip. Once the button says **Copied**, paste the file with Ctrl+V. Changing the clip, size, picture or sound clears the status.
5. With two or more clips, switch from **clips** to **1 video** to join them in timeline order. The size then counts for the whole video, and **Copy video** and **Save video** make one file. Each side of the switch remembers its own size.
6. To check the quality, select a clip and click **Compare**. Drag the line to compare the original with the shrunk video. Click **Compare** again to go back. If you click **Copy** while the comparison is still being made, shrink copies the clip as soon as it's ready.
7. Click **Save** to keep the files. Settings control the folder and whether saving also copies them.

In original quality a clip can start a little before your mark, because a video can only be cut without compressing it at certain pictures. Stripes on the timeline show how much is added.

Copy and Compare use temporary files. shrink removes files older than seven days the next time it starts. **Settings** shows how much space they use and can clear them. Use Save to keep a permanent copy.

Shared clips leave out the title, comments, location, dates and track names stored in the recording. shrink works on your PC and never uploads a clip. It contacts GitHub to look for updates.


| Key | Action |
|---|---|
| Space | Play or pause. Playback continues past the clip unless Loop is on. |
| L | Start looping the selected clip from its start. Press L again to keep playing past the end. |
| Ctrl+Z | Undo an edit. Each drag counts as one edit. |
| Ctrl+Y or Ctrl+Shift+Z | Redo an edit. Reopening a recording brings its clips and history back until you close shrink. |
| E / Q | Jump to the next / previous clip's start |
| Click a clip on the timeline | Select it; the playhead goes where you clicked |
| Mouse wheel on the timeline | Skip 1 s (Shift: 5 s) |
| Ctrl + mouse wheel, or + / - | Zoom the timeline, down to 2 s. Scroll sideways or drag the bar below it to move along. |
| 0 | Show the whole recording |
| ← / → | One frame back / forward |
| Shift + ← / → | One second |
| I / O | Start / end of a clip |
| Delete | Remove the selected clip |

## Ideas and bugs

[Open an issue](https://github.com/asunoaim/shrink/issues). Feature requests are welcome.

## Building

Needs Node 20+, Rust (stable, MSVC) and the Visual Studio C++ build tools.

```powershell
npm install
powershell -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1   # once, downloads the bundled ffmpeg
npm run tauri dev      # run
npm run tauri build    # installer in src-tauri/target/release/bundle/nsis/
```

Tests: `npm test` (screen logic) and `cargo test --manifest-path src-tauri/Cargo.toml` (engine; needs ffmpeg on the PATH or installed via WinGet).

Publish from **Actions → Release → Run workflow** on `main`. The workflow checks the repository and the packaged app before uploading.

## License

GPL-3.0-or-later.

shrink ships [FFmpeg](https://ffmpeg.org), using the GPL "essentials" build from [gyan.dev](https://www.gyan.dev/ffmpeg/builds/). Its license is installed as `ffmpeg/LICENSE-ffmpeg.txt`. Every release includes the matching FFmpeg source code and the list of libraries in that build. For the source of any other bundled component, open an issue and it will be provided.
