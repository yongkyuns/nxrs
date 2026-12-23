"""Check the complete recorded Motion Tracker run in a browser worker."""
import argparse
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import re
import struct
from pathlib import Path
import threading

from playwright.sync_api import sync_playwright

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("site", type=Path)
parser.add_argument("--browser", choices=("chromium", "webkit", "firefox"), default="chromium")
parser.add_argument("--repeat", type=int, default=1)
parser.add_argument("--executable", type=Path)
args = parser.parse_args()
manifest = json.loads((args.site / "drive/manifest.json").read_text())
offset, _ = next(iter(manifest["map"]["tiles"].values()))
with (args.site / "drive/tiles.bin").open("rb") as tiles:
    tiles.seek(offset + 14)
    palette = [color for color in struct.unpack(">16H", tiles.read(32)) if color]
colors = [
    (round((color >> 11) * 255 / 31) << 16)
    | (round(((color >> 5) & 63) * 255 / 63) << 8)
    | round((color & 31) * 255 / 31)
    for color in palette
]
handler = functools.partial(SimpleHTTPRequestHandler, directory=str(args.site.resolve()))
with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with sync_playwright() as playwright:
            browser = getattr(playwright, args.browser).launch(executable_path=str(args.executable) if args.executable else None)
            for attempt in range(args.repeat):
                page = browser.new_page()
                errors = []
                page.on("pageerror", lambda error: errors.append(str(error)))
                page.on("console", lambda msg: print(msg.text, flush=True))
                page.add_init_script("""
                    window.messages = [];
                    const OriginalWorker = window.Worker;
                    window.Worker = class extends OriginalWorker {
                        constructor(...args) {
                            super(...args);
                            this.addEventListener('message', ({ data }) => {
                                if (data.type === 'frame' || data.type === 'sample') return;
                                if (data.type === 'state' || data.type === 'error') console.log(JSON.stringify(data));
                                messages.push({ ...data, wallMs: data.wallMs ?? performance.now(),
                                                text: data.output?.trim() });
                            });
                        }
                    };
                """)
                page.goto(f"http://127.0.0.1:{server.server_port}/")
                page.wait_for_selector("#status[data-phase=ready]", timeout=30_000)

                def point(x, y):
                    return page.locator("#panel").evaluate(
                        """(panel, [x,y]) => {
                            const b = panel.getBoundingClientRect();
                            return [b.x + panel.clientLeft + (x+.5)*panel.clientWidth/320,
                                    b.y + panel.clientTop + (y+.5)*panel.clientHeight/240];
                        }""", [x, y])

                def tabs(selected):
                    page.mouse.move(*point(160, 6))
                    page.mouse.down()
                    page.mouse.move(*point(160, 65), steps=9)
                    page.mouse.up()
                    page.wait_for_function("""x => {
                        const p = document.querySelector('#panel').getContext('2d').getImageData(x,33,1,1).data;
                        return p[0] === 82 && p[1] === 255 && p[2] === 165;
                    }""", arg=selected, timeout=6000)

                try:
                    tabs(38)
                    page.mouse.click(*point(281, 20))
                    page.wait_for_selector("#status[data-phase=paired]", timeout=30_000)
                    # Pairing returns to the sensor tab. Open the map while the
                    # simulation is still paced in real time.
                    tabs(38)
                    page.mouse.click(*point(159, 20))
                    page.locator("#fast").check()
                    page.wait_for_function("() => messages.some(m => ['firmware-exit','abort','error'].includes(m.type))", timeout=180_000)
                    page.wait_for_timeout(100)
                finally:
                    messages = page.evaluate("messages")
                    (args.site.parent / f"{args.browser}-{attempt + 1}.jsonl").write_text(
                        "\n".join(json.dumps(item) for item in messages) + "\n"
                    )
                    page.screenshot(path=str(args.site.parent / f"{args.browser}-{attempt+1}.png"))
                texts = [item.get("text") or "" for item in messages]
                assert any("NUTTX_WASM_PROBE samples=1000" in line for line in texts), texts[-10:]
                assert "NUTTX_WASM_PROBE task restart passed" in texts
                assert texts.count("MOTION_TRACKER start") == 1, "speed change must not restart firmware"
                assert any("stopped inputs=431290" in line and "continuity_resets=0" in line for line in texts), texts[-10:]
                assert not any("queue drops:" in line for line in texts), "sensor delivery loss"
                assert not any(re.search(r"gaps=[1-9]|rejected=[1-9]|rejected=0/[1-9]", line) for line in texts), "fusion continuity or rejection"
                for index in (1, 2):
                    reports = [line for line in texts if f"IMU {index} " in line and "seq=" in line]
                    assert reports and "Running" in reports[-1] and "usable=true" in reports[-1] and "/3710" in reports[-1]
                assert not any(item["type"] in ("abort", "error") for item in messages), messages[-10:]
                # The current app raises a sensor fault when all recorded sources retire.
                assert any(item["type"] == "firmware-exit" and item["status"] == 1 for item in messages), messages[-10:]
                assert any("sensor acquisition failed or an IMU never reported" in line for line in texts)
                assert not errors, errors
                complete = next(item for item in messages if item["type"] == "complete")
                assert complete["samples"] >= 2100 and complete["tiles"] >= 80, complete
                assert complete["h4Tx"] > 0 and complete["h4Rx"] > 0 and complete["touchReads"] > 50_000, complete
                assert page.locator("#status").get_attribute("data-phase") == "complete"
                # The map has been drawn by the firmware's real SPI driver.
                assert page.locator("#panel").evaluate("""(panel, palette) => {
                    const pixels = panel.getContext('2d').getImageData(75,38,170,170).data;
                    const colors = new Set(palette);
                    let matching = 0;
                    for (let i=0; i<pixels.length; i+=4) {
                        if (colors.has((pixels[i]<<16)|(pixels[i+1]<<8)|pixels[i+2])) matching++;
                    }
                    return matching > 28000;
                }""", colors), "recorded map missing from SPI display"
                print(f"{args.browser} run {attempt + 1}: 431290 inputs, {json.dumps(complete)}", flush=True)
                page.close()
            browser.close()
    finally:
        server.shutdown()
