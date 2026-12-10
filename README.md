# vtrim

![vtrim demo](docs/demo.gif)

<sub>Demo footage: [Sintel](https://durian.blender.org) trailer, © Blender Foundation, CC BY 3.0. Cropped and trimmed.</sub>

A keyboard-first video trimmer for Linux with vim bindings. The whole app is one window: the video fills it and a timeline with frame thumbnails floats at the bottom.

The video opens with one selection covering all of it. Selections are what you keep: shrink, split, add or delete them, press `s`, and vtrim writes a new file with only the selected parts joined together. Cuts are frame-accurate and fast: whole keyframe groups are copied untouched and only the partial groups at each cut edge are re-encoded.

## Usage

```sh
vtrim video.mp4
```

It is meant to be launched from a file manager such as yazi, with the highlighted file as the argument.

## Keys

### Normal mode

| Key | Action |
| --- | --- |
| `space` | Play / pause. Playback skips the cut parts and stops after the last selection |
| `h` / `l` (hold) | Slide the playhead back / forward across a third of the visible timeline per second |
| `^` / `$` | Jump to the start / end of the video |
| `w` / `b` | Jump to the start of the next / previous selection |
| `v` | Visual mode: start a new selection at the playhead |
| `i` | Insert mode: edit the selection under the playhead |
| `c` | Split the selection under the playhead in two |
| `x` | Delete the selection under the playhead |
| `u` / `ctrl+r` | Undo / redo |
| `+` / `-` | Zoom the timeline in / out around the playhead |
| `s` | Save: pick Override or Save as `name (1).ext` with `j` / `k`, confirm with `enter`, cancel with `esc` |
| `y` | Copy the open video file to the clipboard |
| `?` | Show every key, as currently configured |

### Visual mode

| Key | Action |
| --- | --- |
| `h` / `l` (hold) | Extend the new selection |
| `space` | Play / pause, without skipping cut parts so you can watch them while selecting |
| `enter` | Keep the selection and go back to normal mode |
| `v` / `esc` | Cancel the selection and go back to normal mode |

Selections never nest: a new one that overlaps others joins them, and one fully inside another does nothing.

### Insert mode

| Key | Action |
| --- | --- |
| `h` / `l` (hold) | Move the active edge; the video shows the frame at that edge |
| `shift+h` / `shift+l` (hold) | Move the whole selection without resizing it |
| `^` / `$` | Switch to the start / end edge |
| `esc` | Back to normal mode |

Edges stop at neighbouring selections instead of merging into them.

## Mouse

- Click or drag the timeline to seek.
- Drag the edge of a mark to resize it; shift+drag to create one.
- Scroll over the timeline to zoom; shift+scroll to pan.
- Click the video to play or pause.

## Configuration

vtrim reads `~/.config/vtrim/config.toml` (or `$XDG_CONFIG_HOME/vtrim/config.toml`) if it exists. Every setting is optional, so the file only needs what you want to change. It covers the slide speed, skipping cut parts during playback, hardware decoding, the timeline's size and accent color, the zoom step, which save option is preselected, the re-encode quality at cuts, and every keybinding, per mode.

[`config.example.toml`](config.example.toml) lists every setting with its default. A mistake in the file (an unknown setting, a bad color or key name) is shown when vtrim opens, and the defaults are used instead.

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
