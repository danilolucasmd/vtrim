"""Keycap and caption overlays for the demo, drawn as SVG and rendered with rsvg-convert."""

import html
import subprocess
from pathlib import Path

FONT = "JetBrains Mono"
SHADOW = '<feDropShadow dx="0" dy="4" stdDeviation="5" flood-color="#000" flood-opacity="0.45"/>'


def _render(svg: str, path: Path) -> None:
    svg_path = path.with_suffix(".svg")
    svg_path.write_text(svg)
    subprocess.run(["rsvg-convert", str(svg_path), "-o", str(path)], check=True)


def _keycap(label: str, x: int) -> tuple[int, str]:
    fs, h = 30, 64
    w = max(64, int(len(label) * fs * 0.6) + 44)
    return w, f'''
  <g transform="translate({x},0)" filter="url(#sh)">
    <rect width="{w}" height="{h}" rx="13" fill="#b9bec7"/>
    <rect width="{w}" height="{h - 6}" rx="13" fill="url(#top)"/>
    <rect x="1" y="1" width="{w - 2}" height="{h - 8}" rx="12" fill="none" stroke="#fff" stroke-opacity="0.9"/>
    <text x="{w / 2}" y="{(h - 6) / 2 + fs * 0.36}" font-family="{FONT}" font-weight="700" font-size="{fs}"
          fill="#24272d" text-anchor="middle">{html.escape(label)}</text>
  </g>'''


def keys(label: str, path: Path) -> None:
    """`shift+H` draws two caps joined by a plus; a lone `+` is the plus key itself."""
    labels = [label] if label == "+" else label.split("+")
    pad, x, parts = 20, 0, []
    for i, part in enumerate(labels):
        if i:
            parts.append(f'<text x="{x + 16}" y="43" font-family="{FONT}" font-weight="700" font-size="30" '
                         f'fill="#fff" text-anchor="middle" filter="url(#sh)">+</text>')
            x += 32
        w, g = _keycap(part, x)
        parts.append(g)
        x += w
    _render(f'''<svg xmlns="http://www.w3.org/2000/svg" width="{x + 2 * pad}" height="{64 + 2 * pad}">
  <defs>
    <linearGradient id="top" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#e6e9ee"/>
    </linearGradient>
    <filter id="sh" x="-30%" y="-30%" width="160%" height="180%">{SHADOW}</filter>
  </defs>
  <g transform="translate({pad},{pad})">{''.join(parts)}</g>
</svg>''', path)


def caption(text: str, path: Path) -> None:
    fs, h, pad = 22, 44, 16
    w = int(len(text) * fs * 0.6) + 40
    _render(f'''<svg xmlns="http://www.w3.org/2000/svg" width="{w + 2 * pad}" height="{h + 2 * pad}">
  <defs><filter id="sh" x="-20%" y="-40%" width="140%" height="200%">{SHADOW}</filter></defs>
  <g transform="translate({pad},{pad})" filter="url(#sh)">
    <rect width="{w}" height="{h}" rx="{h / 2}" fill="#121216" fill-opacity="0.78"/>
    <rect x="0.5" y="0.5" width="{w - 1}" height="{h - 1}" rx="{h / 2 - 0.5}" fill="none" stroke="#fff" stroke-opacity="0.12"/>
    <text x="{w / 2}" y="{h / 2 + fs * 0.36}" font-family="{FONT}" font-weight="500" font-size="{fs}"
          fill="#f2f2f2" text-anchor="middle">{html.escape(text)}</text>
  </g>
</svg>''', path)
