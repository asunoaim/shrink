# shrink

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

People cut gameplay recordings to share a moment in a chat, save highlights or build a montage.

## Product purpose

Quick sharing comes first. Users can mark a moment, fit the clip within a chat's file size limit and paste it without choosing a save folder.

## Positioning

shrink puts trimming, size limits and a preview of the compressed video in one editor. Users can compare the result with the recording and copy the same clip without compressing it again.

## Operating context

shrink is a Windows desktop app with a web interface. The editor opens at 1180 by 820 pixels and supports windows as small as 820 by 600.

Users open a local recording and drag on the timeline or press **I** and **O** to mark highlights. They can loop a cut to check its timing and undo edits before they share it.

## Capabilities and constraints

- **Original quality** copies the video without compressing it again. A cut can include extra footage before the chosen start.
- **Shrink to size** sets a limit per output file, including audio. **Compare** lets users drag a divider across the original and compressed video.
- **Copy** puts the selected highlight on the clipboard. Once the button says **Copied**, users can paste it with **Ctrl+V**.
- **Combine and copy** joins two or more highlights in timeline order. With **Shrink to size**, one limit covers the combined video.
- **Export** saves a separate file for each highlight. Users can turn off automatic clipboard copying in **Settings**.

## Evidence on hand

- [The editor screenshot](docs/screenshot.png) shows three highlights in a sample recording made from a generated rally image.
- [The usage guide](README.md#using-it) lists the controls and keyboard shortcuts.
- [The release notes](docs/releases/) record which changes shipped. [The style guide](docs/releases/STYLE.md) covers their short, self-deprecating voice.

## Product principles

- Keep copying a single highlight one click away.
- Show how a smaller file affects quality before users export.
- Make it clear whether a size limit covers one highlight or the whole combined video.
- Let users save clips without changing their clipboard.
