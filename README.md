<p align="center"><img src="assets/icon.png" width="112" alt="shrink logo"></p>

<h1 align="center">shrink</h1>

A small Windows app for gameplay clips. Mark your highlights, then either

- **save them losslessly**, without re-encoding, in the original quality (for montages), or
- **shrink them to a size you pick**, e.g. 20 MB for Discord, with the best quality shrink can fit.

It uses your graphics card to encode (NVIDIA, AMD or Intel) and falls back to the CPU.

![shrink with three highlights and the second clip selected](docs/screenshot.png)

<sub>The editor screenshot uses a sample recording made from a generated rally image.</sub>

## Download

Get the installer from the [latest release](https://github.com/asunoaim/shrink/releases/latest). shrink tells you when a new version is out and updates with one click.

Windows may show "Windows protected your PC" because the installer isn't signed with a paid certificate. Click **More info → Run anyway**.

## Using it

1. Drop a clip on the window, or right-click a video → **Show more options → Open in shrink**.
2. Drag across the timeline to mark a highlight, or press **I** (start) and **O** (end). Repeat to mark more highlights.
3. Open the output menu at the bottom left. Choose **Original quality** or **Shrink to size** and pick a size per output file. If the size is tight for a clip, shrink lowers its resolution, or its frame rate when that is not enough. The bar shows the change, and a menu there brings back the recording's own format.
4. To check compression, select a highlight and click **Compare**. Drag the divider to compare the recording with the compressed video. While the preview is preparing, click **Copy** to copy the clip as soon as it’s ready and skip opening the comparison. Click **Close comparison** to return to the recording.
5. Click **Copy** to prepare the selected highlight. Once the button says **Copied**, paste the file with Ctrl+V. Changing the cut, size, format or audio clears the status.
   With two or more clips, click the arrow beside **Copy** and choose **Combine and copy** to paste one video in timeline order. Original quality can include extra footage before each cut. Shrink to size applies the limit to the whole combined video. Export still applies it to each separate file.
6. Click **Export** to save all highlights. Settings control the folder and whether Export also copies the files.

Copy and Compare use temporary files. shrink removes files older than seven days the next time it starts. **Settings** shows how much space they use and can clear them. Use Export to keep a permanent copy.

Shared clips leave out the title, comments, location, dates and track names stored in the recording. shrink works on your PC and never uploads a clip. It contacts GitHub to look for updates.


| Key | Action |
|---|---|
| Space | Play or pause. Playback continues past the highlight unless Loop is on. |
| L | Start looping the active highlight from its start. Press L again to keep playing past the end. |
| Ctrl+Z | Undo a highlight edit. Each drag counts as one edit. |
| Ctrl+Y or Ctrl+Shift+Z | Redo a highlight edit. Reopening a recording brings its highlights and history back until you close shrink. |
| E / Q | Jump to the next / previous highlight's start |
| Click a highlight | Select it; the playhead goes where you clicked |
| Mouse wheel on the timeline | Skip 1 s (Shift: 5 s) |
| Ctrl + mouse wheel, or + / - | Zoom the timeline, down to 2 s. Scroll sideways or drag the bar above it to move along. |
| 0 | Show the whole recording |
| ← / → | One frame back / forward |
| Shift + ← / → | One second |
| I / O | Start / end of a highlight |
| Delete | Remove the selected highlight |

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
