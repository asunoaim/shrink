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

Users open a local recording and drag on the timeline or press **I** and **O** to mark clips. They can loop a clip to check its timing and undo edits before they share it.

## Capabilities and constraints

- **Original quality** copies the video without compressing it again. A cut can include extra footage before the chosen start.
- **A size limit** shrinks each file to fit, including sound. **Compare** lets users drag a divider across the original and the shrunk video.
- **Copy** puts a clip on the clipboard. Once the button says **Copied**, users can paste it with **Ctrl+V**.
- The switch between **clips** and **1 video** decides whether two or more clips stay separate or get joined in timeline order. Each side remembers its own size. For one video, the limit covers the whole video.
- **Save** writes the separate files or the joined video to a folder. Users can turn off automatic clipboard copying in **Settings**.

## Evidence on hand

- [The editor screenshot](docs/screenshot.png) shows three clips in a sample recording made from a generated rally image.
- [The usage guide](README.md#using-it) lists the controls and keyboard shortcuts.
- [The release notes](docs/releases/) record which changes shipped. [The style guide](docs/releases/STYLE.md) covers their short, self-deprecating voice.

## Product principles

Use this order when priorities compete.

1. Minimize the time from opening a recording to sharing a clip. Keep **Copy** one click away.
2. Fit the upload limit while preserving as much quality as possible. Make it clear whether the limit covers each clip or the whole video.
3. Make sharing easy without any knowledge of compression. Choose sensible defaults and let people adjust them when they want to.

Keep **Compare** easy to find and optional. Preparing a preview should never delay a quick copy. Let people save clips without changing their clipboard.

## Scope

Keep shrink focused on clipping and sharing. Improve speed, reliability and quality before adding features. Leave unrelated editing tasks to other tools.
