"""Check the complete recorded Motion Tracker run in a browser worker."""
import argparse
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import re
import struct
from pathlib import Path
import threading
import time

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
                    window.positionCounts = {fused:0, raw:0, fusedWithoutGnss:0, distinct:0, invalid:0, last:null, stream:0, epochs:[]};
                    const OriginalWorker = window.Worker;
                    window.Worker = class extends OriginalWorker {
                        constructor(...args) {
                            super(...args);
                            this.addEventListener('message', ({ data }) => {
                                if (data.type === 'frame' || data.type === 'map-assets') return;
                                if (data.type === 'sample') {
                                    window.lastSummary = data.sample;
                                    if (data.sample.gnss.state === 'live') positionCounts.raw++;
                                    return;
                                }
                                if (data.type === 'position') {
                                    const counts = window.positionCounts, point = data.position;
                                    counts.stream++;
                                    const gnss = window.lastSummary?.gnss;
                                    if (point != null) {
                                        if (!Number.isSafeInteger(point.timestamp_us)
                                            || !Number.isFinite(point.lat_deg) || !Number.isFinite(point.lon_deg)
                                            || ![1, 2].includes(point.imu)) counts.invalid++;
                                        else {
                                            counts.fused++;
                                            if (gnss?.state !== 'live') counts.fusedWithoutGnss++;
                                            if (gnss?.state === 'live' && (point.lat_deg !== gnss.lat_deg || point.lon_deg !== gnss.lon_deg)) counts.distinct++;
                                            if (!counts.last || point.timestamp_us > counts.last.timestamp_us) counts.last = point;
                                            counts.epochs.push([performance.now(), point.timestamp_us]);
                                        }
                                    }
                                    return;
                                }
                                if (data.type === 'state' || data.type === 'error') console.log(JSON.stringify(data));
                                messages.push({ ...data, wallMs: data.wallMs ?? performance.now(),
                                                text: data.output?.trim() });
                            });
                        }
                    };
                """)
                # Inspect the rendered LCD near the end of the actual recording,
                # before the finite sources retire and the firmware clears its fix.
                page.add_init_script(
                    f"window.recordedMapColors = {json.dumps(colors)}; "
                    f"window.recordedMapMinSequence = {0.99 * manifest['streams']['imu']['rows']}; "
                    """window.lastLiveMapSequence = 0;
                    window.recordedMapVisible = () => {
                        const ctx=document.querySelector('#panel').getContext('2d');
                        const tab=ctx.getImageData(159,33,1,1).data;
                        const menu=tab[0]===82 && tab[1]===255 && tab[2]===165;
                        const side=menu ? 138 : 170;
                        const pixels=ctx.getImageData((320-side)/2,menu ? 70 : 38,side,side).data;
                        const palette=new Set(window.recordedMapColors);
                        let matching=0;
                        for(let i=0;i<pixels.length;i+=4){
                            if(palette.has((pixels[i]<<16)|(pixels[i+1]<<8)|pixels[i+2]))matching++;
                        }
                        return matching*28900>28000*side*side;
                    };
                    const nativePaint=CanvasRenderingContext2D.prototype.putImageData;
                    CanvasRenderingContext2D.prototype.putImageData=function(...args){
                        nativePaint.apply(this,args);
                        const imu=window.lastSummary?.imu[0];
                        if(this.canvas.id==='panel' && imu?.state==='live' &&
                            imu.seq>=window.recordedMapMinSequence && window.recordedMapVisible()){
                            window.lastLiveMapSequence=imu.seq;
                        }
                    };""")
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
                    speed = page.locator("#speed")
                    # Measure both rate changes on the actual telemetry stream.
                    speed.fill("3")  # 10×
                    page.wait_for_function("() => Number(document.querySelector('#imu1').dataset.sequence) > 1200")
                    sequence = lambda: int(page.locator("#imu1").get_attribute("data-sequence"))
                    before = sequence()
                    start = time.monotonic()
                    page.wait_for_function("n => Number(document.querySelector('#imu1').dataset.sequence) >= n + 1000", arg=before)
                    fast_rate = (sequence() - before) / 100 / (time.monotonic() - start)
                    assert 5 <= fast_rate <= 20, fast_rate
                    speed.fill("0")  # 1×
                    page.wait_for_timeout(1100)
                    before = sequence()
                    start = time.monotonic()
                    page.wait_for_function("n => Number(document.querySelector('#imu1').dataset.sequence) >= n + 200", arg=before)
                    slow_rate = (sequence() - before) / 100 / (time.monotonic() - start)
                    assert 0.6 <= slow_rate <= 2, slow_rate
                    print(f"live playback rate: {fast_rate:.2f}×, then {slow_rate:.2f}×", flush=True)
                    speed.fill("6")  # Advance to the first valid fused position.
                    page.wait_for_function("() => positionCounts.fused > 20", timeout=30000)
                    speed.fill("0")
                    page.wait_for_timeout(1000)
                    page.evaluate("positionCounts.epochs = []")
                    # The 100.5 ms IMU publication and 100 ms transport slots can
                    # drift in and out of phase. Measure sustained cadence and bound
                    # the delay between distinct epochs rather than relying on 3 seconds.
                    page.wait_for_timeout(15_000)
                    epochs = page.evaluate("positionCounts.epochs")
                    assert len(epochs) >= 120, epochs
                    elapsed_ms = epochs[-1][0] - epochs[0][0]
                    rate = (len(epochs) - 1) / (elapsed_ms / 1000)
                    assert 8 <= rate <= 11, rate
                    assert all(b[1] >= a[1] for a,b in zip(epochs, epochs[1:])), epochs
                    source_rate = (epochs[-1][1] - epochs[0][1]) / (elapsed_ms * 1000)
                    assert 0.8 <= source_rate <= 1.2, epochs
                    distinct = [point for index, point in enumerate(epochs)
                                if index == 0 or point[1] != epochs[index - 1][1]]
                    assert len(distinct) >= 120, epochs
                    gaps_ms = [b[0] - a[0] for a,b in zip(distinct, distinct[1:])]
                    gaps_ms.append(epochs[-1][0] - distinct[-1][0])
                    assert max(gaps_ms) <= 400, epochs
                    print(f"position stream {rate:.2f} Hz at 1×", flush=True)
                    speed.fill("7")  # Max
                    assert page.locator("#speed-value").inner_text() == "Max"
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
                # Pairing starts after the first device samples. The peer
                # checks every received per-source sequence throughout the run.
                imu1, imu2, gnss = complete["sensorCounts"]
                assert min(imu1, imu2) >= 0.99 * manifest["streams"]["imu"]["rows"], complete
                assert gnss >= 0.99 * manifest["streams"]["gnss"]["rows"], complete
                assert complete["h4Tx"] > 0 and complete["h4Rx"] > 0 and complete["touchReads"] > 50_000, complete
                assert page.locator("#status").get_attribute("data-phase") == "complete"
                # Use the exact same coverage floor on the native map viewport
                # in the last 1% of playback. After sensor retirement, verify
                # the truthful terminal fault display if the map is unavailable.
                assert page.evaluate("window.lastLiveMapSequence") >= 0.99 * manifest["streams"]["imu"]["rows"]
                if not page.evaluate("window.recordedMapVisible()"):
                    assert any("IMU 1 fault, IMU 2 fault, GNSS fault" in line for line in texts)
                    assert page.evaluate("""() => {
                        const d=document.querySelector('#panel').getContext('2d').getImageData(0,216,320,24).data;
                        let red=0;
                        for(let i=0;i<d.length;i+=4)if(d[i]===255 && d[i+1]===97 && d[i+2]===107)red++;
                        return red>20;
                    }""")
                assert page.locator("#count").get_attribute("data-sensor-counts") == ",".join(map(str,complete["sensorCounts"]))
                counts = page.evaluate("window.positionCounts")
                assert counts["fused"] > 1000 and counts["raw"] > 100 and counts["invalid"] == 0, counts
                assert counts["fusedWithoutGnss"] > 0 and counts["distinct"] > 0, counts
                route = page.locator("#route")
                assert 100 < int(route.get_attribute("data-fused-points")) <= counts["fused"]
                assert 100 < int(route.get_attribute("data-raw-points")) <= counts["raw"]
                assert int(route.get_attribute("data-raw-segments")) >= 3
                assert route.get_attribute("data-fused-marker") == "true"
                assert route.get_attribute("data-raw-marker") == "true"
                assert page.locator("#position-status").inner_text().startswith("Last fused position")
                assert page.locator("#position-coordinates").inner_text() == page.evaluate(
                    "() => window.positionCounts.last.lat_deg.toFixed(6) + '°, ' + window.positionCounts.last.lon_deg.toFixed(6) + '°'"
                )
                assert route.evaluate("""canvas => {
                    const pixels = canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
                    let fused = 0, raw = 0;
                    for (let i=0; i<pixels.length; i+=4) {
                        const color = (pixels[i]<<16)|(pixels[i+1]<<8)|pixels[i+2];
                        if (color === 0x086c65) fused++;
                        if (color === 0xc44a13) raw++;
                    }
                    return fused > 20 && raw > 20;
                }"""), "companion map traces missing from canvas"
                counts.pop("epochs", None)
                print(f"{args.browser} run {attempt + 1}: 431290 inputs, {json.dumps(complete)}, positions={json.dumps(counts)}", flush=True)
                page.close()
            browser.close()
    finally:
        server.shutdown()
