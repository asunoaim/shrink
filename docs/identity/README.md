# shrink identity studies

Open [the HTML mockups](index.html) in a desktop browser. Choose View Roll or View Cut to switch layouts without losing your edits. Both use a generated rally still and a sample waveform. They run offline.

## Cut

Cut gives the timeline the full window width. Export uses the highlight outlined in mint. The Output menu starts at 10 MB. Choose another target or Original quality there.

## Roll

Roll lists each highlight beside the recording. You can compare durations before exporting several files. The list takes 260 to 300 pixels away from the preview.

## Mark and type

The [scalable mark](shrink.svg) redraws the [original orange sketch](shrink.png) with straight cuts and square film perforations. Use the scalable mark in the title bar. Keep the two diagonal gaps open. The wordmark uses Segoe UI Bold. Controls use Segoe UI. Time values use fixed-width numbers so playback never shifts the controls.

| Use | Cut | Roll |
| --- | --- | --- |
| Window | #111417 | #F6F8F9 |
| Text | #F1F5F7 | #122B30 |
| Mark | #82E6CF | #3C6A5F |
| Timeline selection | #82E6CF | #82E6CF |
| Copy | #82E6CF | #122B30 |

## Copy or export

Copy prepares only the selected clip in either layout. It uses the current size and audio settings. During simulated compression, the Copy button shows a percentage and a progress bar. Original quality skips compression. The button reads Copied until you change the selected clip, trim points, size or audio. These edits also cancel a pending copy in the demo. Playback and comparison leave the status alone. The demo leaves your files and clipboard untouched. The delay illustrates the sequence. Actual compression time depends on the clip and computer.

Export saves the selected clip in Cut or all highlights in Roll. You can also choose to copy the exported files.

## Try a cut

Click the waveform inside the second highlight. Press I to move its start or O to move its end. The demo rounds to whole seconds and keeps five seconds per highlight so the sample controls stay readable. These limits apply only to the mockups. Choose Export to review the selected clip and change the clipboard option. Roll previews all three files. The demo leaves your clipboard and files untouched.

## Compare quality

Select Compare and drag the divider or use the arrow keys. The left side shows the source still. The right side simulates detail loss by reducing the sample resolution. It cannot predict motion artifacts or show the actual export.

The warning uses the selected highlight in both layouts. It follows the video data budget and quality thresholds in [quality.rs](../../src-tauri/src/engine/quality.rs) for the sample recording at 1440p and 60 frames per second. Try changing the 18 second highlight from 10 MB to 25 MB. Original quality turns off comparison.
