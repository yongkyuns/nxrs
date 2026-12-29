#!/usr/bin/env python3
"""Render zero-based charts from the matched NuttX std qualification records."""
import argparse
import json
from pathlib import Path
from xml.sax.saxutils import escape


HERE = Path(__file__).resolve().parent
RESULTS = HERE.parents[2] / "tests/rtos-bench/std-overhead/results/mps2-an521.json"
PALETTES = {
    "light": dict(bg="#ffffff", ink="#142331", muted="#475569", line="#dce5ed",
             native="#2563a5", rust="#ad4c19"),
    "dark": dict(bg="#111a23", ink="#f0f5fa", muted="#b1bfcb", line="#354757",
                  native="#65aaf2", rust="#ffae74"),
}


def chart_rows(records):
    cases = {(row["case"], row["observation_build"], row["rust_panic_policy"]): row
             for row in records["cases"] if not row.get("network_enabled")
             and not row.get("c_float_printf")}
    plain = lambda name: cases[name, False, "immediate-abort"]

    def flash(row, kind):
        section = row["sections"][kind]
        return section["text_bytes"] + section["data_bytes"]

    def linked(name, baseline="empty"):
        return tuple(flash(plain(name), kind) - flash(plain(baseline), kind)
                     for kind in ("c", "rust_std"))

    def heap(mode, phase):
        row = cases["vec-reserved", True, "immediate-abort"]
        deltas = []
        for kind in ("c", "rust"):
            run, = [r for r in row["runs"][kind] if r["mode"] == mode]
            points = run["heap_used_bytes"]
            repeats = {points[i + phase] - points[i] for i in range(0, len(points), 3)}
            amount, = repeats
            deltas.append(amount)
        return tuple(deltas)

    def panic(policy):
        rust = flash(cases["panic", False, policy], "rust_std")
        return (rust - flash(plain("panic"), "rust_std"),)

    charts = {
        "formatting": ("Added linked bytes", range(0, 3001, 1000), 3300, [
            ("First integer site", linked("fmt-fixed")),
            ("Second site", linked("fmt-two-sites", "fmt-fixed")),
            ("Owned text", linked("fmt-owned")),
            ("First stdout write", linked("fmt-stdout")),
        ]),
        "buffers": ("Occupied heap above baseline, bytes", range(0, 601, 200), 610, [
            ("One live buffer", heap("normal", 1)),
            ("Four live buffers", heap("four-live", 1)),
            ("After release", heap("four-live", 2)),
        ]),
        "panic": ("Added linked bytes over immediate abort", range(0, 150001, 50000), 165000, [
            ("Immediate abort", panic("immediate-abort")),
            ("Address-only backtrace", panic("trace-only")),
            ("Full diagnostics", panic("diagnostics")),
        ]),
        "filesystem": ("Added linked bytes", range(0, 8001, 2000), 8800, [
            ("Fixed read", linked("fs-file")),
            ("Whole-file read", linked("fs-read")),
            ("Staged replacement", linked("fs-replace")),
        ]),
    }
    return charts


def palette_rules(theme):
    return " ".join(f"--{key}: {value};" for key, value in PALETTES[theme].items())


def draw(unit, ticks, limit, rows):
    palette = {key: f"var(--{key})" for key in PALETTES["light"]}
    width, left, right = 640, 22, 573
    bottom = 50 + 68 * len(rows)
    height = bottom + 30
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}" role="img" aria-label="{escape(unit)}">',
        f'<style>:root {{ {palette_rules("light")} }}'
        f' @media (prefers-color-scheme: dark) {{ :root {{ {palette_rules("dark")} }} }}</style>',
        f'<rect width="{width}" height="{height}" rx="12" fill="{palette["bg"]}"/>',
        '<g font-family="system-ui, sans-serif">',
    ]

    def label(x, y, content, style="ink", size=18, anchor="start"):
        parts.append(f'<text x="{x:.1f}" y="{y}" text-anchor="{anchor}" font-size="{size}" '
                     f'fill="{palette[style]}">{escape(content)}</text>')

    def bar(x, y, length, style):
        parts.append(f'<rect x="{x:.1f}" y="{y}" width="{length:.1f}" height="13" rx="3" '
                     f'fill="{palette[style]}"/>')

    label(left, 26, unit)
    paired = len(rows[0][1]) == 2
    if paired:
        bar(447, 15, 15, "native")
        label(468, 27, "C/POSIX", size=17)
        bar(550, 15, 15, "rust")
        label(571, 27, "Rust", size=17)

    for tick in ticks:
        x = left + tick / limit * (right - left)
        parts.append(f'<path d="M{x:.1f} 40V{bottom}" stroke="{palette["line"]}"/>')
        label(x, bottom + 22, f"{tick:,}", "muted", size=15,
              anchor="middle" if tick else "start")

    for index, (name, values) in enumerate(rows):
        y = 59 + index * 68
        label(left + 4, y, name)
        colors = ("native", "rust") if paired else ("rust",)
        for offset, (style, value) in enumerate(zip(colors, values, strict=True)):
            length = value / limit * (right - left)
            start = y + 7 + 17 * offset
            bar(left, start, length, style)
            label(left + length + 7, start + 12, f"{value:,}", size=16)

    return "\n".join((*parts, "</g>", "</svg>")) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    rows = chart_rows(json.loads(RESULTS.read_text()))
    for name, values in rows.items():
        path = HERE / f"{name}.svg"
        content = draw(*values)
        if args.check:
            if not path.is_file() or path.read_text() != content:
                raise SystemExit(f"regenerate {path}")
        else:
            path.write_text(content)


if __name__ == "__main__":
    main()
