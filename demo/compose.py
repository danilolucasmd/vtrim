"""Adds the animated keycaps and step captions to the recording and writes docs/demo.gif."""

import subprocess
from pathlib import Path

import gfx

HERE = Path(__file__).resolve().parent
W = HERE / ".work"
OV = W / "overlays"
GIF = HERE.parent / "docs" / "demo.gif"
FADE_IN, FADE_OUT, MIN_SHOWN = 0.14, 0.2, 0.5


def lines(name: str) -> list[list[str]]:
    return [line.split("|") for line in (W / name).read_text().splitlines() if line]


def main() -> None:
    OV.mkdir(parents=True, exist_ok=True)
    rec = W / "rec.mp4"
    duration = float(subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(rec)], text=True))
    steps = [(float(t), s) for t, s in lines("steps.txt")]
    offset = duration - steps[-1][0]
    steps = [(t + offset, s) for t, s in steps]
    keys = [(float(a) + offset, float(b) + offset, k) for a, b, k in lines("keys.txt")]

    items = []  # (png, start, end, top, rise)
    for i, (t, text) in enumerate(steps[:-1]):
        png = OV / f"c{i}.png"
        gfx.caption(text, png)
        items.append((png, t, steps[i + 1][0] - 0.05, 14, 8))
    for i, (a, b, label) in enumerate(keys):
        png = OV / f"k{i}.png"
        gfx.keys(label, png)
        end = max(b, a + MIN_SHOWN)
        if i + 1 < len(keys):
            end = min(end, keys[i + 1][0] + 0.02)
        items.append((png, a - 0.03, end, 455, 14))

    args = ["ffmpeg", "-v", "error", "-y", "-i", str(rec)]
    graph, prev = [], "0:v"
    for n, (png, start, end, top, rise) in enumerate(items, start=1):
        d = end - start + FADE_OUT
        args += ["-loop", "1", "-framerate", "30", "-t", f"{d:.3f}", "-i", str(png)]
        graph.append(f"[{n}:v]format=rgba,fade=t=in:st=0:d={FADE_IN}:alpha=1,"
                     f"fade=t=out:st={d - FADE_OUT:.3f}:d={FADE_OUT}:alpha=1,setpts=PTS-STARTPTS+{start:.3f}/TB[o{n}]")
        y = f"{top}+{rise}*max(0\\,1-(t-{start:.3f})/0.18)"
        graph.append(f"[{prev}][o{n}]overlay=x=(W-w)/2:y={y}:eval=frame:eof_action=pass[m{n}]")
        prev = f"m{n}"
    graph_file = W / "graph.txt"
    graph_file.write_text(";\n".join(graph))
    mp4 = W / "demo.mp4"
    subprocess.run(args + ["-/filter_complex", str(graph_file), "-map", f"[{prev}]", "-c:v", "libx264",
                           "-crf", "20", "-preset", "slow", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
                           str(mp4)], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(mp4), "-vf",
                    "fps=10,scale=760:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=160:stats_mode=diff[p];"
                    "[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle", str(GIF)], check=True)
    print(f"wrote {mp4} and {GIF}")


if __name__ == "__main__":
    main()
