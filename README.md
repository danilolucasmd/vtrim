# vtrim

A keyboard-first video trimmer for Linux with vim bindings. The whole app is one window: the video fills it and a timeline with frame thumbnails floats at the bottom.

Mark the parts you want to keep, press `s`, and vtrim writes a new file with only those parts joined together. Cuts are frame-accurate and fast: whole keyframe groups are copied untouched and only the partial groups at each cut edge are re-encoded.

## Usage

```sh
vtrim video.mp4
```

It is meant to be launched from a file manager such as yazi, with the highlighted file as the argument.

## Keys

| Key | Action |
| --- | --- |
| `space` | Play / pause |
| `h` / `l` (hold) | Slide the playhead back / forward across a third of the visible timeline per second |
| `,` / `.` | Previous / next frame |
| `gg` or `0` | Jump to start |
| `G` or `$` | Jump to end |
| `v` | Start a selection; `v`, `enter` or `esc` keeps it |
| `x` / `d` | Delete the mark under the playhead |
| `u` / `ctrl+r` | Undo / redo |
| `+` / `-` | Zoom the timeline in / out around the playhead |
| `s` | Save: pick Override or Save as `name (1).ext` with `j` / `k`, confirm with `enter`, cancel with `esc` |
| `y` | Copy the open video file to the clipboard |

Marks never nest. Selecting over an existing mark extends it, and a selection fully inside one does nothing.

## Mouse

- Click or drag the timeline to seek.
- Drag the edge of a mark to resize it; shift+drag to create one.
- Scroll over the timeline to zoom; shift+scroll to pan.
- Click the video to play or pause.

## Requirements

- libmpv
- ffmpeg and ffprobe (with libx264 / libx265 for H.264 and HEVC sources)
- wl-clipboard (or xclip on X11) for `y`

## Build

```sh
cargo build --release
```

The binary lands in `target/release/vtrim`.

## How saving works

H.264 and HEVC sources are smart cut: for each kept range, the GOPs that fall entirely inside it are stream copied, and the frames before the first and after the last keyframe are re-encoded with a matching codec and pixel format. Keyframes that start open GOPs are not used as copy points, so those ranges are re-encoded instead. Other codecs are fully re-encoded. Audio is always re-encoded with sample-accurate trims, and the display rotation and metadata of the source are preserved.
