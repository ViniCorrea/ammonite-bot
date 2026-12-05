#!/usr/bin/env python3
"""Mestre do logo do AMMOnite: a concha de câmaras. Os SVGs versionados saem daqui.

    python3 scripts/logo.py              # src/assets/logo{,-small}.svg e public/favicon.svg
    python3 scripts/logo.py --tiles DIR  # também os quadros 1024x1024 para `tauri icon`
"""
import math
import pathlib
import sys

UI = pathlib.Path(__file__).resolve().parent.parent
MINT, DARK, EDGE = "#8ee6c4", "#0b0c0f", "#1f232a"
VIEWBOX = "-36 -34 84 72"
# Cheio: 18 câmaras finas. Pequeno (até 32 px): menos câmaras, traços grossos, miolo mais claro.
FULL = {"per_turn": 7.5, "count": 18, "dim": 0.32, "septum": 1.0, "separator": 2.8, "fill": 0.76}
SMALL = {"per_turn": 5.0, "count": 10, "dim": 0.5, "septum": 1.8, "separator": 5.0, "fill": 0.92}
LIT = [1, 0.9, 0.8, 0.7, 0.6]  # as cinco de fora: os cinco personagens


def radius(t):
    """t <= 0; t = 0 é a boca da concha e cada volta para dentro divide o raio por 2.7."""
    return 46 * 2.7 ** (t / math.tau)


def point(rad, t):
    return f"{rad * math.cos(t + 0.25):.2f},{rad * math.sin(t + 0.25):.2f}"


def chamber(t0, t1, steps=24):
    ts = [t0 + (t1 - t0) * i / steps for i in range(steps + 1)]
    outer = [point(radius(t), t) for t in ts]
    inner = [point(radius(t - math.tau), t) for t in reversed(ts)]
    return "M" + " L".join(outer + inner) + " Z"


def mark(spec):
    step = math.tau / spec["per_turn"]
    out = []
    for i in range(spec["count"]):
        t = -i * step
        opacity = LIT[i] if i < len(LIT) else spec["dim"]
        out.append(f'<path d="{chamber(-(i + 1) * step, t)}" fill="{MINT}" fill-opacity="{opacity}"/>')
        width = max(0.5, 2.6 * radius(t) / 46) * spec["septum"]
        start, end = point(radius(t - math.tau), t), point(radius(t), t)
        bend = point((radius(t) + radius(t - math.tau)) / 2, t + 0.32)
        out.append(f'<path d="M{start} Q{bend} {end}" fill="none" stroke="{DARK}" stroke-width="{width:.2f}"/>')
    ts = [-3 * math.tau * i / 300 for i in range(301)]
    whorl = " L".join(point(radius(t - math.tau), t) for t in ts)
    out.append(
        f'<path d="M{whorl}" fill="none" stroke="{DARK}" '
        f'stroke-width="{spec["separator"]}" stroke-linecap="round"/>'
    )
    return "".join(out)


def svg(spec):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{VIEWBOX}">{mark(spec)}</svg>\n'


def tile(spec):
    """Quadro arredondado do ícone do app; `fill` é a fração da largura que a marca ocupa."""
    side = round(1024 * spec["fill"])
    inset = (1024 - side) // 2
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">'
        f'<rect x="52" y="52" width="920" height="920" rx="170" fill="{DARK}" stroke="{EDGE}" stroke-width="28"/>'
        f'<svg x="{inset}" y="{inset}" width="{side}" height="{side}" viewBox="{VIEWBOX}">{mark(spec)}</svg></svg>\n'
    )


def main():
    (UI / "src/assets/logo.svg").write_text(svg(FULL))
    (UI / "src/assets/logo-small.svg").write_text(svg(SMALL))
    (UI / "public/favicon.svg").write_text(svg(SMALL))
    if sys.argv[1:2] == ["--tiles"]:
        out = pathlib.Path(sys.argv[2])
        out.mkdir(parents=True, exist_ok=True)
        (out / "tile.svg").write_text(tile(FULL))
        (out / "tile-small.svg").write_text(tile(SMALL))


if __name__ == "__main__":
    main()
