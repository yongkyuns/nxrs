#!/usr/bin/env python3
"""Run the same IMU qualification image in the ESP-EMU WebAssembly emulator."""

import argparse
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory
from threading import Thread

from playwright.sync_api import sync_playwright

from checks import BUSES, SENSORS, verify, verify_selection


PROBE = r"""async ({ timeoutMs }) => {
    const { default: init, WasmEmulator } = await import('./esp_emu.js');
    await init({ module_or_path: new URL('./emulator.wasm', location.href) });
    const machine = new WasmEmulator('esp32s3');
    machine.load_default_rom();
    machine.set_boot_from_rom(true);
    const response = await fetch('./nuttx.bin');
    if (!response.ok) throw new Error(`Cannot read NuttX image (${response.status})`);
    machine.load_firmware(new Uint8Array(await response.arrayBuffer()));
    const encoder = new TextEncoder();
    const runs = [];
    let failure = '';
    for (const command of [null, 'uname', 'imu_qemu', 'echo NXRS_STATUS_$?']) {
        if (command) machine.uart_input(encoder.encode(command + '\n'));
        let output = '';
        const deadline = performance.now() + timeoutMs;
        while (performance.now() < deadline) {
            output += machine.run_until(250000);
            if (machine.faulted() || machine.needs_restart() || output.length > 131072 ||
                output.endsWith('nsh> ') || output.endsWith('nsh> \x1b[K')) break;
        }
        runs.push({ command, console: output.replaceAll('\r', '') });
        if (machine.faulted() || machine.needs_restart()) {
            failure = machine.faulted() ? machine.fault_report() : 'guest restarted';
            break;
        }
        if (!output.endsWith('nsh> ') && !output.endsWith('nsh> \x1b[K')) {
            failure = `missing shell prompt after ${command ?? 'boot'}`;
            break;
        }
    }
    const result = { runs, failure, cores: machine.num_harts(), cycles: machine.cycles() };
    machine.free();
    return result;
}"""


def run(args):
    verify_selection(args.output, args.sensor, args.bus)
    image = args.output / "nuttx/nuttx.merged.bin"
    image_sha256 = hashlib.sha256(image.read_bytes()).hexdigest()
    with TemporaryDirectory(prefix="imu-esp-emu-") as directory:
        site = Path(directory)
        copyfile(args.glue, site / "esp_emu.js")
        devices = args.glue.with_name("browser_devices.js")
        if devices.is_file():
            copyfile(devices, site / devices.name)
        copyfile(args.wasm, site / "emulator.wasm")
        copyfile(image, site / "nuttx.bin")
        (site / "index.html").write_text("<!doctype html><title>IMU qualification</title>\n")
        handler = partial(SimpleHTTPRequestHandler, directory=directory)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            thread = Thread(target=server.serve_forever)
            thread.start()
            try:
                with sync_playwright() as playwright:
                    browser = playwright.chromium.launch(executable_path=args.browser)
                    try:
                        page = browser.new_page()
                        origin = f"http://127.0.0.1:{server.server_port}/"
                        page.route("**/*", lambda route: route.continue_()
                                   if route.request.url.startswith(origin) else route.abort())
                        page.goto(origin)
                        result = page.evaluate(PROBE, {"timeoutMs": args.timeout * 1000})
                        result["chromium"] = browser.version
                    finally:
                        browser.close()
            finally:
                server.shutdown()
                thread.join()

    result.update(sensor=args.sensor, bus=args.bus, image_sha256=image_sha256, success=False)
    result["wasm_sha256"] = hashlib.sha256(args.wasm.read_bytes()).hexdigest()
    report = args.output / "browser-results.json"
    try:
        for invocation in result["runs"]:
            print(invocation["console"], end="\n")
        # This fixture uses single-core NuttX even on the dual-core ESP32-S3.
        if result["failure"] or result["cores"] != 1 or len(result["runs"]) != 4:
            raise RuntimeError(f"ESP-EMU failed ({result['cores']} cores): {result['failure']}. See {report}")
        _, identity, workload, status = (invocation["console"] for invocation in result["runs"])
        if identity.splitlines().count("NuttX") != 1:
            raise RuntimeError("missing or duplicate NuttX uname response")
        verify(workload, status, args.sensor, args.bus)
        if hashlib.sha256(image.read_bytes()).hexdigest() != image_sha256:
            raise RuntimeError("firmware image changed during the test")
        result["success"] = True
    finally:
        report.write_text(json.dumps(result, indent=2) + "\n")
    print(f"PASS: {args.sensor}/{args.bus} in Chromium {result['chromium']}; {report}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="existing IMU qualification build output")
    parser.add_argument("--sensor", choices=SENSORS, default="bmi270")
    parser.add_argument("--bus", choices=BUSES, default="i2c")
    parser.add_argument("--glue", type=Path, required=True, help="ESP-EMU esp_emu.js")
    parser.add_argument("--wasm", type=Path, required=True, help="paired UART-patched ESP-EMU module")
    parser.add_argument("--browser", help="local Chromium or Chrome executable")
    parser.add_argument("--timeout", type=int, default=60, help="wall seconds per guest command")
    run(parser.parse_args())
