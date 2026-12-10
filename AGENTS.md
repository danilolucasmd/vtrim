# AGENTS.md

vtrim is a keyboard-first video trimmer for Linux with vim bindings, written in Rust on egui (as a canvas only) and libmpv, with ffmpeg for thumbnails and export.

## Build and test

```sh
cargo build --release
cargo test
```

The export pipeline has an ignored integration test that cuts a real file; see `real_export` in `src/export.rs` for how to run it.

## Keep the demo GIF in sync

`docs/demo.gif` at the top of the README must always show how vtrim works today. Whenever a change affects anything the demo shows or should show (a keybinding, a mode, the timeline, the save prompt, playback behavior, or a new feature worth demonstrating), update the demo in the same piece of work:

1. Update the steps in `demo/record.sh`: what is pressed, the caption for each step (`step`), and the keycap label for each key (`key`).
2. If the keycap or caption look needs to change, edit `demo/gfx.py`.
3. Run `demo/make.sh` to re-record and rebuild the GIF.
4. Watch the result (`demo/.work/demo.mp4`) and check that every caption and keycap matches what happens on screen before handing it over.
5. Update the keys tables in `README.md` to match.

`demo/make.sh` needs a Hyprland session with `wtype`, `wf-recorder`, `rsvg-convert`, `ffmpeg` and the JetBrains Mono font. It opens vtrim in a floating 1280x720 window and takes keyboard focus for about 35 seconds, so tell the user before running it. The footage is the Sintel trailer (CC BY 3.0, Blender Foundation), downloaded once into `demo/.work/`, which is not committed. Keep the attribution line under the GIF in the README.
