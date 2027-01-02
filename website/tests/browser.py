#!/usr/bin/env python3
"""Browser checks for the static NXRS site, without external applications."""
from __future__ import annotations
import argparse
import base64
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import struct
import wave
import os
from pathlib import Path
import re
import sys
import threading
from urllib.parse import urljoin, urlsplit
from urllib.request import urlopen
from playwright.sync_api import sync_playwright, expect

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/browser/tracker-demo/sim"))
from position_cadence import check_position_cadence


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, directory, prefix, **kwargs):
        self.prefix = prefix
        super().__init__(*args, directory=directory, **kwargs)

    def translate_path(self, path):
        route = urlsplit(path).path
        if not route.startswith(self.prefix):
            return str(Path(self.directory) / '__outside_site__')
        return super().translate_path('/' + route[len(self.prefix):])

    def log_message(self, *_):
        pass


def check_demo_theme(page, frame):
    theme = page.locator('html').get_attribute('data-theme')
    assert theme in ('light', 'dark')
    for expected in (theme, 'dark' if theme == 'light' else 'light', theme):
        if page.locator('html').get_attribute('data-theme') != expected:
            page.locator('#theme-toggle').click()
        expect(frame.locator('html')).to_have_attribute('data-theme', expected)
        color = page.locator('html').evaluate("e => getComputedStyle(e).getPropertyValue('--bg')")
        assert frame.locator('html').evaluate("e => getComputedStyle(e).getPropertyValue('--bg')") == color


def tap_tracker_tab(page, frame, x):
    panel = frame.locator('#panel')
    panel.scroll_into_view_if_needed()
    box = panel.bounding_box()
    left, top, width, height = panel.evaluate('e => [e.clientLeft,e.clientTop,e.clientWidth,e.clientHeight]')
    def point(x, y):
        return box['x'] + left + (x + 0.5) * width / 320, box['y'] + top + (y + 0.5) * height / 240
    page.mouse.move(*point(160, 6))
    page.mouse.down()
    page.mouse.move(*point(160, 65), steps=9)
    page.mouse.up()
    frame.wait_for_function("""() => {const d = document.querySelector('#panel').getContext('2d')
        .getImageData(38,33,1,1).data;return d[0]===82 && d[1]===255 && d[2]===165;}""", timeout=6000)
    page.mouse.click(*point(x, 20))


def check_wearable_demos(page, url, output):
    page.set_viewport_size({'width': 1440, 'height': 1000})
    page.goto(url + 'guide/smartwatch/', wait_until='networkidle')
    expect(page.locator('.wearable-demo iframe')).not_to_have_attribute('src', re.compile('.+'))
    page.locator('.wearable-demo summary').click()
    watch = page.frame_locator('.wearable-demo iframe')
    expect(watch.locator('#watch-page')).to_have_text('Home')
    assert watch.locator('#panel').evaluate('e => e.width === 240 && e.clientWidth === 240')
    check_demo_theme(page, watch)
    watch.locator('#watch-inputs summary').click()
    watch.locator('#watch-pause').click()
    watch.locator('#activity').select_option('1')
    watch.locator('#activity').select_option('0')
    watch.locator('#watch-minute').click()
    expect(watch.locator('#watch-pulse')).to_have_text(re.compile(r'(7[0-9]|8[0-9]) bpm'))
    watch.locator('#skin-contact').uncheck()
    expect(watch.locator('#watch-pulse')).to_have_text('Unavailable')
    watch.locator('#skin-contact').check()
    watch.get_by_role('button', name='Alerts', exact=True).click()
    watch.locator('#alert-shortcuts').get_by_role('button', name='Alarm', exact=True).click()
    expect(watch.locator('#watch-alarm')).to_have_text('Armed')
    watch.locator('#watch-minute').click()
    expect(watch.locator('#watch-alarm')).to_have_text('Fired')
    watch.locator('#watch-connect').check()
    watch.locator('#watch-notice').click()
    expect(watch.locator('#watch-notification')).to_have_text('MEETING AT 10')
    watch.get_by_role('button', name='Dismiss notice').click()
    expect(watch.locator('#watch-notice-status')).to_have_text('Dismissal requested')
    watch.locator('#watch-ack').click()
    expect(watch.locator('#watch-notification')).to_have_text('None')
    watch.get_by_role('button', name='Activity', exact=True).click()
    watch.get_by_role('button', name='Grant / revoke sync').click()
    watch.locator('#watch-pause').click()
    watch.locator('#watch-sync').click()
    expect(watch.locator('#watch-synced')).to_have_text('2')
    expect(watch.locator('#watch-records tr')).to_have_count(2)
    expect(watch.locator('#watch-records')).to_contain_text(re.compile(r'31\.[678][0-9]'))
    watch.locator('#watch-connect').uncheck()
    expect(watch.locator('#watch-grant')).to_have_text('Denied')
    watch.locator('#watch-reboot').click()
    expect(watch.locator('#watch-history')).to_have_text('2')
    expect(watch.locator('#watch-page')).to_have_text('Home')
    expect(watch.locator('#watch-connect')).not_to_be_checked()
    expect(watch.locator('#watch-synced')).to_have_text('2')
    page.locator('.wearable-demo').scroll_into_view_if_needed()
    page.screenshot(path=output / 'smartwatch-demo.png')
    page.locator('.wearable-demo summary').click()
    expect(page.locator('.wearable-demo iframe')).not_to_have_attribute('src', re.compile('.+'))

    page.goto(url + 'guide/voice-wearable/', wait_until='networkidle')
    page.locator('.wearable-demo summary').click()
    voice = page.frame_locator('.wearable-demo iframe')
    expect(voice.locator('#voice-feedback')).to_have_text('Idle')
    check_demo_theme(page, voice)
    voice.locator('#voice-connect').check()
    voice.locator('#voice-hold').click()
    expect(voice.locator('#indicator')).to_have_attribute('aria-label', 'Recording LED on')
    expect(voice.locator('#voice-accepted')).to_have_text(re.compile('[1-9][0-9]{4,}'))
    expect(voice.locator('#voice-phone-activity')).to_have_text('Receiving live audio')
    voice.locator('#voice-hold').click()
    expect(voice.locator('#voice-phone-activity')).to_have_text('Timer set · 5 min')
    expect(voice.locator('#voice-outcome')).to_have_text('Replied(Timer(300))')
    voice.locator('#voice-sync').click()
    expect(voice.locator('#voice-message')).to_have_text('History: Unavailable')
    for _ in range(3):
        voice.locator('#voice-tap').click()
    voice.locator('#voice-hold').click()
    page.wait_for_timeout(450)
    voice.locator('#voice-hold').click()
    voice.locator('#voice-sync').click()
    expect(voice.locator('#voice-transfer-detail')).to_contain_text('record offset')
    voice.locator('#voice-connect').uncheck()
    expect(voice.locator('#voice-download')).to_contain_text('Interrupted')
    voice.locator('#voice-connect').check()
    voice.locator('#voice-sync').click()
    expect(voice.locator('#voice-download')).to_have_text('History: Unavailable')
    for _ in range(3):
        voice.locator('#voice-tap').click()
    voice.locator('#voice-hold').click()
    page.wait_for_timeout(450)
    voice.locator('#voice-hold').click()
    voice.locator('#voice-sync').click()
    expect(voice.locator('#voice-play')).to_be_enabled()
    expect(voice.locator('#voice-microphone')).to_have_text('Idle (closed)')
    retained = voice.locator('#voice-committed').inner_text()
    voice.locator('#voice-inputs summary').click()
    voice.locator('#voice-reboot').click()
    expect(voice.locator('#voice-retained')).to_have_text(retained)
    expect(voice.locator('#voice-feedback')).to_have_text('Idle')
    expect(voice.locator('#voice-connect')).not_to_be_checked()
    expect(voice.locator('#voice-play')).to_be_enabled()
    expect(voice.locator('#voice-clip-title')).to_have_text('Saved voice clip')
    page.set_viewport_size({'width': 390, 'height': 844})
    expect(voice.locator('#voice-demo')).to_be_visible()
    assert voice.locator('html').evaluate('e => e.scrollWidth <= e.clientWidth')
    page.locator('.wearable-demo').scroll_into_view_if_needed()
    page.screenshot(path=output / 'voice-wearable-mobile.png')
    page.set_viewport_size({'width': 1440, 'height': 1000})


def check_live_microphone(page, url, output):
    # Chromium's real getUserMedia and AudioWorklet path receives a
    # known tone from its fake input device. Observe tracks and decoded playback.
    page.add_init_script("""(() => {
        if (!location.pathname.endsWith('/demos/wearable/') || !navigator.mediaDevices || !window.AudioContext) return;
        window.microphoneTracks = [];
        const capture = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
        navigator.mediaDevices.getUserMedia = async (...args) => {
            const stream = await capture(...args);
            microphoneTracks.push(...stream.getTracks());
            return stream;
        };
        const createBuffer = AudioContext.prototype.createBuffer;
        AudioContext.prototype.createBuffer = function(...args) {
            return window.receivedClip = createBuffer.apply(this, args);
        }; })()""")
    page.goto(url + 'guide/voice-wearable/')
    embed = page.locator('.wearable-demo')
    embed.locator('summary').click()
    voice = embed.locator('iframe').element_handle().content_frame()
    expect(voice.locator('#voice-feedback')).to_have_text('Idle')
    voice.locator('#voice-connect').check()
    voice.locator('#voice-source').select_option('microphone')
    expect(voice.locator('#voice-source-status')).to_contain_text('Microphone ready', timeout=15000)
    assert voice.evaluate("microphoneTracks.length === 1 && microphoneTracks[0].readyState === 'ended'")
    expect(voice.locator('#voice-reply')).not_to_be_checked()
    voice.locator('#voice-hold').click()
    expect(voice.locator('#voice-microphone')).to_have_text('Capturing', timeout=10000)
    voice.wait_for_function("Number(document.querySelector('#voice-accepted').textContent) >= 16000")
    assert voice.evaluate("microphoneTracks.some(t => t.readyState === 'live')")
    embed.locator('iframe').screenshot(path=output / 'voice-live-microphone.png')
    voice.locator('#voice-hold').click()
    expect(voice.locator('#voice-microphone')).to_have_text('Idle (closed)')
    assert voice.evaluate("microphoneTracks.every(t => t.readyState === 'ended')")
    voice.locator('#voice-inputs summary').click()
    voice.locator('#voice-idle').click() # expire the unanswered live command
    for _ in range(3):
        voice.locator('#voice-tap').click()
    voice.locator('#voice-hold').click()
    page.wait_for_timeout(450)
    voice.locator('#voice-hold').click()
    voice.locator('#voice-sync').click()
    expect(voice.locator('#voice-play')).to_be_enabled()
    voice.locator('#voice-play').click()
    voice.wait_for_function('window.receivedClip != null')
    decoded = voice.evaluate("""() => {
        const d = receivedClip.getChannelData(0);
        let crossings = 0, peak = 0;
        for (let i = 1; i < d.length; i++) {
            if (d[i] >= 0 && d[i-1] < 0) crossings++;
            peak = Math.max(peak, Math.abs(d[i]));
        }
        return {samples: d.length, rate: receivedClip.sampleRate,
                frequency: crossings * receivedClip.sampleRate / d.length, peak};
    }""")
    assert decoded['rate'] == 16000 and decoded['samples'] >= 16000, decoded
    assert 400 < decoded['frequency'] < 480 and decoded['peak'] > 0.03, decoded
    # Reboot during a second recording must release the host input.
    voice.locator('#voice-tap').click()
    voice.locator('#voice-hold').click()
    expect(voice.locator('#voice-microphone')).to_have_text('Capturing')
    voice.locator('#voice-reboot').click()
    expect(voice.locator('#voice-feedback')).to_have_text('Idle')
    expect(voice.locator('#voice-source')).to_have_value('sample')
    assert voice.evaluate("microphoneTracks.every(t => t.readyState === 'ended')")
    # A backgrounded document cannot continue a live recording.
    voice.locator('#voice-source').select_option('microphone')
    expect(voice.locator('#voice-source-status')).to_contain_text('Microphone ready')
    voice.locator('#voice-hold').click()
    expect(voice.locator('#voice-microphone')).to_have_text('Capturing')
    voice.evaluate("""() => {
        Object.defineProperty(document, 'hidden', {configurable: true, value: true});
        document.dispatchEvent(new Event('visibilitychange'));
        delete document.hidden;
    }""")
    expect(voice.locator('#voice-source')).to_have_value('sample')
    expect(voice.locator('#voice-end')).to_have_text('CaptureFailed')
    assert voice.evaluate("microphoneTracks.every(t => t.readyState === 'ended')")
    # A denied permission leaves the sample mode usable with visible feedback.
    voice.evaluate("""() => {
        navigator.mediaDevices.getUserMedia = async () => {
            throw new DOMException('Permission denied', 'NotAllowedError');
        };
    }""")
    voice.locator('#voice-source').select_option('microphone')
    expect(voice.locator('#voice-source-status')).to_contain_text('Microphone unavailable')
    expect(voice.locator('#voice-source')).to_have_value('sample')
    assert voice.evaluate("microphoneTracks.every(t => t.readyState === 'ended')")
    embed.locator('summary').click()
    (output / 'voice-microphone.json').write_text(json.dumps(decoded, indent=2) + '\n')


def check_imu_demo(page, url, site, output):
    manifest = json.loads((site / 'demos/imu/manifest.json').read_text())
    requested = []
    def observe(request):
        requested.append(urlsplit(request.url).path)
    page.on('request', observe)
    page.goto(url + 'guide/sensor-bus/', wait_until='networkidle')
    embed = page.locator('.imu-demo')
    embed.scroll_into_view_if_needed()
    frame = page.frame_locator('.imu-demo iframe')
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready')
    expect(frame.get_by_text('Firmware console', exact=True)).to_be_visible()
    expect(frame.locator('#sensor')).to_be_visible()
    expect(frame.locator('#bus')).to_be_visible()
    check_demo_theme(page, frame)
    assert not any(path.endswith(('.bin', '.wasm', '/worker.mjs')) for path in requested), requested
    page.remove_listener('request', observe)
    frame.locator('#status').evaluate('''element => {
        element.observedPhases = [];
        new MutationObserver(records => {
            for (const record of records) element.observedPhases.push(record.oldValue);
        }).observe(element, {attributes: true, attributeFilter: ['data-phase'], attributeOldValue: true});
    }''')
    for variant in manifest['variants'].values():
        frame.locator('#sensor').select_option(variant['sensor'])
        frame.locator('#bus').select_option(variant['bus'])
        expect(frame.locator('#driver')).to_have_text(variant['driver'])
        expect(frame.locator('#endpoint')).to_have_text(variant['endpoint'])
        frame.locator('#status').evaluate('element => element.observedPhases = []')
        frame.locator('#run').click()
        expect(frame.locator('#status')).to_have_attribute('data-phase', re.compile('complete|error'), timeout=150000)
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'complete')
        phases = frame.locator('#status').evaluate('element => element.observedPhases')
        assert phases[-4:] == ['downloading', 'booting', 'initializing', 'playing'], phases
        expect(frame.locator('#count')).to_contain_text(f"{variant['samples']} / {variant['samples']} samples")
        expect(frame.locator('#console')).to_contain_text(f"IMU_PLAYBACK PASS samples={variant['samples']}")
        expect(frame.locator('#console')).to_contain_text('NXRS_STATUS_0')
        # Compare the final displayed values with the source-derived SI sample.
        expected = manifest['recording']['models'][variant['sensor']]['last']
        for index, label in enumerate(('accel-values', 'gyro-values')):
            values = [float(value) for value in re.findall(r'[XYZ] (-?\d+\.\d+)', frame.locator('#' + label).inner_text())]
            assert len(values) == 3
            assert all(abs(actual - wanted) < (0.006 if index == 0 else 0.0006)
                       for actual, wanted in zip(values, expected[index * 3:index * 3 + 3])), (variant, values, expected)
    embed.locator('iframe').screenshot(path=str(output / 'imu-playback-desktop.png'))
    page.set_viewport_size({'width': 390, 'height': 844})
    page.reload(wait_until='networkidle')
    embed.scroll_into_view_if_needed()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready')
    frame.locator('#run').click()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'playing', timeout=30000)
    frame.locator('#stop').click()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'stopped')
    assert frame.locator('main').evaluate('(e) => e.scrollWidth <= e.clientWidth + 1')
    embed.locator('iframe').screenshot(path=str(output / 'imu-playback-mobile.png'))


def check_tracker_roundtrip(page, url, output):
    page.set_viewport_size({'width': 1440, 'height': 1000})
    # Observe real firmware frames rendered late in the recording, and compare
    # the finished UI counters with the authoritative worker result.
    page.add_init_script("""(() => {
        if (!location.pathname.endsWith('/demos/motion-tracker/')) return;
        let sequence = 0;
        window.lastLiveMapSequence = 0;
        window.trackerMapVisible = () => {
            const ctx=document.querySelector('#panel').getContext('2d');
            const tab=ctx.getImageData(159,33,1,1).data;
            const menu=tab[0]===82 && tab[1]===255 && tab[2]===165;
            const side=menu ? 138 : 170;
            const d=ctx.getImageData((320-side)/2,menu ? 70 : 38,side,side).data;
            let n=0, roads=0;
            const colors=new Set([0xefebe6,0xb5ce9c,0x9ccade,0xb5aaa5,0xfffff7,0xffca84,0xbda694]);
            for(let i=0;i<d.length;i+=4){const c=(d[i]<<16)|(d[i+1]<<8)|d[i+2];
                if(colors.has(c))n++;if(c===0xffca84 || c===0xb5aaa5)roads++;}
            return n*28900>28000*side*side && roads>100;
        };
        const NativeWorker = window.Worker;
        window.Worker = class extends NativeWorker {
            constructor(...args) {
                super(...args);
                this.addEventListener('message', ({data}) => {
                    if (data.type === 'sample' && data.sample.imu[0].state === 'live') {
                        sequence = data.sample.imu[0].seq;
                    }
                    if (data.type === 'complete') window.completedSensorCounts = data.sensorCounts;
                });
            }
        };
        const nativePaint = CanvasRenderingContext2D.prototype.putImageData;
        CanvasRenderingContext2D.prototype.putImageData = function(...args) {
            nativePaint.apply(this, args);
            if (this.canvas.id === 'panel' && sequence >= 0.99*213790 && window.trackerMapVisible()) {
                window.lastLiveMapSequence = sequence;
            }
        };
    })()""")
    page.goto(url + 'guide/motion-tracker/')
    figure = page.locator('#tracker-telemetry-flow')
    initial_theme = page.locator('html').get_attribute('data-theme')
    for width, height in [(1440, 1000), (390, 844), (320, 800)]:
        page.set_viewport_size({'width': width, 'height': height})
        palette_images = []
        for theme in ('light', 'dark'):
            if page.locator('html').get_attribute('data-theme') != theme:
                page.locator('#theme-toggle').click()
            image = figure.locator('img')
            expected = 'nxrs-motion-tracker-telemetry' + ('-mobile' if width <= 600 else '') + '.svg'
            figure.scroll_into_view_if_needed()
            expect(image).to_be_visible()
            page.wait_for_function('(name) => document.querySelector("#tracker-telemetry-flow img").currentSrc.endsWith(name)', arg=expected)
            expect(image).to_have_js_property('complete', True)
            assert image.evaluate('(img) => img.naturalWidth > 0 && img.clientWidth <= img.closest(".prose").clientWidth')
            palette_images.append(image.screenshot(path=output / f'tracker-telemetry-{width}-{theme}.png'))
        assert palette_images[0] != palette_images[1]
        assert page.locator('html').evaluate('(e) => e.scrollWidth <= e.clientWidth + 1')
    if page.locator('html').get_attribute('data-theme') != initial_theme:
        page.locator('#theme-toggle').click()
    page.set_viewport_size({'width': 1440, 'height': 1000})
    embed = page.locator('.tracker-demo')
    embed.locator('summary').click()
    frame = embed.locator('iframe').element_handle().content_frame()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready', timeout=30000)
    panel = frame.locator('#panel')
    panel.scroll_into_view_if_needed()

    # The default is the complete firmware in NuttX SIM. Keep real-time
    # pacing through the touch/QR/ATT handshake, then accelerate the recording.
    expect(frame.locator('#scenario')).to_have_value('drive')
    expect(frame.locator('#telemetry-title')).to_have_text('Paired Phone')
    assert not frame.locator('#sensor-readings').evaluate('e => e.open')
    assert abs(panel.bounding_box()['width'] - frame.locator('#route').bounding_box()['width']) < 2
    assert abs(panel.bounding_box()['height'] - frame.locator('#route').bounding_box()['height']) < 2
    tap_tracker_tab(page, frame, 281)
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired', timeout=30000)
    expect(frame.locator('#cores')).to_have_attribute('data-count', '1')
    expect(frame.locator('#imu1-state')).to_have_text('Live', timeout=12000)
    expect(frame.locator('#gnss-state')).to_have_text('waiting')
    before = int(frame.locator('#count').get_attribute('data-samples'))
    check_demo_theme(page, frame)
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired')
    assert int(frame.locator('#count').get_attribute('data-samples')) >= before
    frame.locator('#sensor-readings summary').click()
    expect(frame.locator('#imu1')).to_be_visible()
    frame.locator('#sensor-readings summary').click()
    tap_tracker_tab(page, frame, 159)
    frame.locator('#speed').fill('7')
    expect(frame.locator('#speed-value')).to_have_text('Max')
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'complete', timeout=90000)
    assert int(frame.locator('#count').get_attribute('data-samples')) >= 2100
    imu1, imu2, gnss = map(int, frame.locator('#count').get_attribute('data-sensor-counts').split(','))
    assert [imu1, imu2, gnss] == frame.evaluate('() => window.completedSensorCounts')
    assert min(imu1, imu2) >= 0.99 * 213790 and gnss >= 0.99 * 3710
    assert int(frame.locator('#map-count').get_attribute('data-count')) >= 80
    expect(frame.locator('#replay-time')).to_have_text('35:48 / 35:48')
    expect(frame.locator('#imu1-state')).to_have_text('Finished')
    expect(frame.locator('#serial')).to_contain_text(re.compile(r'stopped inputs=431290 outputs=\d+ continuity_resets=0'))
    # The companion plots the firmware's own fused position independently
    # from raw receiver fixes and keeps the completed route on its map.
    route = frame.locator('#route')
    assert int(route.get_attribute('data-fused-points')) > 100
    assert int(route.get_attribute('data-raw-points')) > 100
    assert int(route.get_attribute('data-raw-segments')) >= 3
    expect(route).to_have_attribute('data-fused-marker', 'true')
    expect(route).to_have_attribute('data-raw-marker', 'true')
    expect(frame.locator('#position-status')).to_contain_text('Last fused position')
    assert route.evaluate("""canvas => {
        const pixels = canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
        const colors=getComputedStyle(document.documentElement);
        const fusedColor=parseInt(colors.getPropertyValue('--fused-track').trim().slice(1),16);
        const rawColor=parseInt(colors.getPropertyValue('--raw-track').trim().slice(1),16);
        let fused=0,raw=0;
        for(let i=0;i<pixels.length;i+=4){
            const color=(pixels[i]<<16)|(pixels[i+1]<<8)|pixels[i+2];
            if(color===fusedColor) fused++;
            if(color===rawColor) raw++;
        }
        return fused>20 && raw>20;
    }""")
    # Require full geographic tile coverage in the last 1% of the drive.
    # Finite playback can end with the real firmware displaying its sensor
    # fault state after acquisition closes; keep that terminal frame truthful.
    assert frame.evaluate('() => window.lastLiveMapSequence') >= 0.99 * 213790
    if not frame.evaluate('() => window.trackerMapVisible()'):
        expect(frame.locator('#serial')).to_contain_text('IMU 1 fault, IMU 2 fault, GNSS fault')
        expect(frame.locator('#serial')).to_contain_text('MOTION_TRACKER complete ok=0')
        assert frame.evaluate("""() => {
            const d=document.querySelector('#panel').getContext('2d').getImageData(0,216,320,24).data;
            let red=0;
            for(let i=0;i<d.length;i+=4)if(d[i]===255 && d[i+1]===97 && d[i+2]===107)red++;
            return red>20;
        }""")
    embed.locator('iframe').screenshot(path=str(output / 'tracker-recorded-map.png'))

    # Exercise the instruction-emulated sensor and radio devices too.
    frame.locator('#scenario').select_option('quick')
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready', timeout=30000)
    expect(frame.locator('#cores')).to_have_attribute('data-count', '2')
    assert frame.locator('#sensor-readings').evaluate('e => e.open')
    tap_tracker_tab(page, frame, 281)
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired', timeout=30000)
    expect(frame.locator('#count')).to_have_attribute('data-samples', re.compile(r'[1-9]\d*'), timeout=12000)
    tap_tracker_tab(page, frame, 159)
    frame.wait_for_function('() => Number(document.querySelector("#map-count").dataset.count) >= 4', timeout=35000)
    frame.wait_for_function("""() => {const d = document.querySelector('#panel').getContext('2d')
        .getImageData(75,38,170,170).data;let n=0;const colors=new Set([0xc5df94,0xfffff7,0x8cb28c,0x7baeff]);
        for(let i=0;i<d.length;i+=4)if(colors.has((d[i]<<16)|(d[i+1]<<8)|d[i+2]))n++;return n>28000;}""", timeout=35000)
    before = int(frame.locator('#count').get_attribute('data-samples'))
    frame.wait_for_function('n => Number(document.querySelector("#count").dataset.samples)>n', arg=before, timeout=12000)
    embed.locator('iframe').screenshot(path=str(output / 'tracker-map.png'))
    embed.locator('summary').click()


def check_tracker_mapbox(browser, url, site, output):
    # Exercise the actual pinned Mapbox renderer, but substitute a test style
    # and local responses for live tiles, sessions and the public token.
    source = (site / 'demos/motion-tracker/mapbox-view.mjs').read_text()
    cdn = re.search(r"const cdn = '([^']+)';", source)[1]
    assets = {}
    for name in ('mapbox-gl.js', 'mapbox-gl.css'):
        for attempt in range(2):
            try:
                with urlopen(cdn + name, timeout=20) as response:
                    assets[name] = response.read()
                break
            except OSError:
                if attempt:
                    raise
    token = 'pk.' + base64.urlsafe_b64encode(b'{"u":"nxrs-test","a":"test"}').decode().rstrip('=') + '.test'
    context = browser.new_context(viewport={'width': 1440, 'height': 1000}, color_scheme='dark')
    page = context.new_page()
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.add_init_script("""let gl; Object.defineProperty(window, 'mapboxgl', {
        configurable: true, get: () => gl, set(value) {
            gl=value; const NativeMap=value.Map;
            value.Map=class extends NativeMap { constructor(...args) { super(...args); window.testMap=this; } };
        }
    });
    window.positionEpochs = [];
    const NativeWorker=window.Worker;
    window.Worker=class extends NativeWorker {constructor(...args){super(...args);
        this.addEventListener('message', ({data})=>{
            if (data.type === 'position' && data.position) positionEpochs.push([performance.now(), data.position.timestamp_us]);
        });
    }};""")
    styles = []
    def intercept(route):
        address = route.request.url
        headers = {'Access-Control-Allow-Origin': '*'}
        if address.startswith(cdn) and address.split('/')[-1] in assets:
            name = address.split('/')[-1]
            return route.fulfill(body=assets[name], headers=headers,
                                 content_type='application/javascript' if name.endswith('.js') else 'text/css')
        if '/styles/v1/' in address:
            theme = 'dark' if 'dark-v11' in address else 'light'
            assert f'{theme}-v11' in address, address
            styles.append(theme)
            return route.fulfill(headers=headers, json={'version': 8, 'sources': {}, 'layers': [
                {'id': 'background', 'type': 'background', 'paint': {'background-color': '#262c32' if theme == 'dark' else '#edf1e6'}}]})
        return route.fulfill(headers=headers, json={})
    try:
        page.route('https://api.mapbox.com/**', intercept)
        page.route('https://events.mapbox.com/**', intercept)
        page.route('**/mapbox-config.json', lambda route: route.fulfill(json={'token': token}))
        page.goto(url + 'guide/motion-tracker/')
        embed = page.locator('.tracker-demo')
        embed.locator('summary').click()
        frame = embed.locator('iframe').element_handle().content_frame()
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready', timeout=30000)
        expect(frame.locator('#mapbox-route')).to_have_attribute('data-ready', 'true', timeout=30000)
        assert styles == ['dark'], styles
        tap_tracker_tab(page, frame, 281)
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired', timeout=30000)
        # GNSS starts after 104 recorded seconds. At 10×, the test reaches
        # the first fused points quickly without racing the end of the drive.
        frame.locator('#speed').fill('3')
        frame.wait_for_function("""() => {
            if (Number(document.querySelector('#route').dataset.fusedPoints) <= 3) return false;
            const speed = document.querySelector('#speed');
            speed.value = '0';
            speed.dispatchEvent(new Event('input', {bubbles: true}));
            return true;
        }""", timeout=60000)
        expect(frame.locator('#speed-value')).to_have_text('1×')
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired')
        frame.wait_for_timeout(1000)
        marker = frame.locator('.map-position.fused')
        expect(marker).to_be_visible()
        frame.evaluate("() => { window.originalMarker = document.querySelector('.map-position.fused'); window.markerMissing = false; }")
        frame.evaluate("""() => testMap.on('render', () => {
            if (document.querySelector('#route').dataset.fusedMarker === 'true' &&
                (originalMarker.hidden || !originalMarker.isConnected)) window.markerMissing = true;
        })""")
        start_ms = frame.evaluate('() => { positionEpochs = []; return performance.now(); }')
        frame.wait_for_timeout(15_000)
        epochs, end_ms = frame.evaluate('() => [positionEpochs, performance.now()]')
        check_position_cadence(epochs, start_ms, end_ms)
        assert not frame.evaluate('markerMissing')
        expect(marker).to_have_attribute('data-heading', 'true')
        before = int(frame.locator('#route').get_attribute('data-fused-points'))
        frame.evaluate('() => { window.originalMap = testMap; }')
        centered = r"""() => {const p=document.querySelector('#position-coordinates').textContent.match(/-?\d+\.\d+/g).map(Number), c=testMap.getCenter(); return Math.abs(c.lat-p[0])<0.00001&&Math.abs(c.lng-p[1])<0.00001}"""
        frame.wait_for_function(centered)
        zoom = frame.evaluate('testMap.getZoom()')
        frame.locator('.mapboxgl-ctrl-zoom-in').click()
        frame.wait_for_function('zoom => testMap.getZoom() > zoom + 0.5', arg=zoom)
        expect(frame.locator('#follow-position')).to_be_checked()
        frame.wait_for_function(centered)
        for theme, color in (('light', '#086c65'), ('dark', '#38cfb3')):
            page.locator('#theme-toggle').click()
            expect(frame.locator('html')).to_have_attribute('data-theme', theme)
            frame.wait_for_function("color => testMap.getLayer('fused-line') && testMap.getPaintProperty('fused-line','line-color') === color", arg=color)
            expect(frame.locator('#mapbox-route')).to_have_attribute('data-ready', 'true')
            assert frame.evaluate("testMap === originalMap && document.querySelector('.map-position.fused') === originalMarker")
            assert int(frame.locator('#route').get_attribute('data-fused-points')) >= before
            expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired')
            frame.wait_for_function(centered)
        assert styles == ['dark', 'light', 'dark'], styles
        mapbox = frame.locator('#mapbox-route')
        mapbox.scroll_into_view_if_needed()
        box = mapbox.bounding_box()
        x, y = box['x'] + box['width']/2, box['y'] + box['height']/2
        page.mouse.move(x, y)
        page.mouse.down()
        page.mouse.move(x+80, y+40, steps=10)
        page.mouse.up()
        expect(frame.locator('#follow-position')).not_to_be_checked()
        frame.locator('#follow-position').check()
        frame.wait_for_function(centered)
        frame.locator('#fit-route').click()
        expect(frame.locator('#follow-position')).not_to_be_checked()
        embed.locator('iframe').screenshot(path=str(output / 'tracker-mapbox-dark.png'))
        frame.evaluate("testMap.fire('error', {error: new Error('network unavailable'), sourceId: 'test-tiles'})")
        expect(mapbox).to_be_hidden()
        assert int(frame.locator('#route').get_attribute('data-fused-points')) >= before
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'paired')
        assert not errors, errors
    finally:
        context.close()


def check_camera_demo(page, url, output):
    page.set_viewport_size({'width': 1440, 'height': 1000})
    requested = []
    def observe(request):
        requested.append(urlsplit(request.url).path)
    page.on('request', observe)
    page.goto(url + 'guide/home-cam/', wait_until='networkidle')
    embed = page.locator('.camera-demo')
    embed.scroll_into_view_if_needed()
    frame = page.frame_locator('.camera-demo iframe')
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready')
    check_demo_theme(page, frame)
    assert not any(path.endswith(('.bin', '.wasm', '/worker.mjs')) for path in requested), requested
    page.remove_listener('request', observe)
    sizes = []
    for quality in ('60', '95'):
        frame.locator('#quality').select_option(quality)
        frame.locator('#run').click()
        expect(frame.locator('#status')).to_have_attribute('data-phase', re.compile('complete|error'), timeout=150000)
        expect(frame.locator('#status')).to_have_attribute('data-phase', 'complete')
        expect(frame.locator('#count')).to_have_text('40 / 40 frames')
        expect(frame.locator('#console')).to_contain_text('PIL_QEMU_STOPPED')
        expect(frame.locator('#console')).to_contain_text('NXRS_STATUS_0')
        video = frame.locator('#video')
        expect(video).to_have_attribute('data-sequence', re.compile(r'\d+'))
        assert video.evaluate('''canvas => {
            const pixels = canvas.getContext('2d').getImageData(0, 0, 160, 120).data;
            return new Set(pixels).size > 32 && pixels[3] === 255;
        }''')
        sizes.append(int(re.sub(r'[^0-9]', '', frame.locator('#mean').inner_text())))
    assert sizes[0] < sizes[1], sizes
    embed.locator('iframe').screenshot(path=str(output / 'home-cam-desktop.png'))
    page.set_viewport_size({'width': 390, 'height': 844})
    page.reload(wait_until='networkidle')
    embed.scroll_into_view_if_needed()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'ready')
    frame.locator('#run').click()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'streaming', timeout=60000)
    frame.locator('#stop').click()
    expect(frame.locator('#status')).to_have_attribute('data-phase', 'stopped')
    assert frame.locator('main').evaluate('(e) => e.scrollWidth <= e.clientWidth + 1')
    embed.locator('iframe').screenshot(path=str(output / 'home-cam-mobile.png'))


def click_sidebar_link(page, name):
    link = page.locator('#sidebar').get_by_role('link', name=name, exact=True, include_hidden=True)
    for group in link.locator('xpath=ancestor::details').all():
        if group.get_attribute('open') is None:
            group.locator(':scope > summary').click()
    link.click()


def run(site: Path, prefix: str, output: Path) -> dict:
    output.mkdir(parents=True, exist_ok=True)
    handler = partial(Handler, directory=str(site.resolve()), prefix=prefix)
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    origin = f'http://127.0.0.1:{server.server_port}'
    url = origin + prefix
    report = {'checks': []}
    errors, external_requests, failed_responses = [], [], []
    search = json.loads((site / 'search.json').read_text())
    guides = [item for item in search if item['section'] == 'User guide']
    libraries = [item for item in search if item['section'] == 'Rust API']

    def observe_request(request):
        parsed = urlsplit(request.url)
        if parsed.scheme in ('http', 'https') and f'{parsed.scheme}://{parsed.netloc}' != origin:
            if request.resource_type in ('document', 'script', 'xhr', 'fetch'):
                external_requests.append(request.url)

    def observe_response(response):
        if response.url.startswith(origin + '/') and response.status >= 400:
            failed_responses.append({'url': response.url, 'status': response.status})

    try:
        with sync_playwright() as p:
            microphone_file = output / 'microphone-test.wav'
            with wave.open(str(microphone_file), 'wb') as audio:
                audio.setnchannels(1)
                audio.setsampwidth(2)
                audio.setframerate(16000)
                samples = (round(6000 * math.sin(math.tau * 440 * i / 16000)) for i in range(48000))
                audio.writeframes(struct.pack('<48000h', *samples))
            launch = {'headless': True, 'args': ['--no-sandbox', '--use-fake-device-for-media-stream',
                      '--use-fake-ui-for-media-stream', f'--use-file-for-fake-audio-capture={microphone_file.resolve()}']}
            if os.environ.get('NXRS_CHROMIUM'):
                launch['executable_path'] = os.environ['NXRS_CHROMIUM']
            browser = p.chromium.launch(**launch)
            report['browser'] = browser.version
            context = browser.new_context(viewport={'width': 1440, 'height': 1000}, color_scheme='light')
            context.on('request', observe_request)
            context.on('response', observe_response)
            page = context.new_page()
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.goto(url, wait_until='networkidle')
            expect(page.locator('h1')).to_have_text('Develop modular firmware in Rust.')
            expect(page.locator('.lead')).to_contain_text('experimental')
            assert page.locator('body').inner_text().lower().count('experimental') == 1
            expect(page.locator('.project-message').get_by_role('link', name='Get started')).to_have_attribute('href', prefix + 'guide/getting-started/')
            expect(page.locator('.project-message a')).to_have_count(1)
            expect(page.get_by_role('link', name='Current target support')).to_be_visible()
            expect(page.locator('#examples .path-grid a')).to_have_count(4)
            expect(page.locator('.project-cover')).to_have_js_property('complete', True)
            assert page.locator('.project-cover').evaluate('(img) => img.naturalWidth > 0')
            expect(page.locator('.project-cover')).to_have_attribute('src', prefix + 'assets/docs/assets/nxrs-cover.svg')
            expect(page.locator('.project-home a[href$=".svg"]')).to_have_count(0)
            assert 'fusion' not in page.locator('main').inner_text().lower()
            assert page.locator('iframe').count() == 0
            assert page.locator('.brand img').evaluate('(img) => img.complete && img.naturalWidth > 0')
            expect(page.locator('.brand img')).to_have_attribute('src', prefix + 'assets/docs/assets/nxrs-logo.svg')
            expect(page.locator('link[rel="icon"]')).to_have_attribute('href', prefix + 'assets/docs/assets/nxrs-mark.svg')
            page.screenshot(path=str(output / 'home-light.png'), full_page=True)
            report['checks'].append('general-purpose homepage, introductory status and approved artwork')

            page.locator('#theme-toggle').click()
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            page.reload(wait_until='networkidle')
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            page.screenshot(path=str(output / 'home-dark.png'), full_page=True)
            page.locator('#theme-toggle').click()
            report['checks'].append('theme toggle and persisted preference')

            page.keyboard.press('/')
            expect(page.locator('#search-dialog')).to_be_visible()
            for query, title in (('configure NuttX', 'Configure NuttX'),
                                 ('install Rust', 'Getting started'),
                                 ('logging and telemetry', 'Logging and telemetry'),
                                 ('rust std overhead', 'What Rust std costs on NuttX'),
                                 ('sync_channel', 'Bounded Rust channels on NuttX')):
                page.locator('#search-input').fill(query)
                expect(page.locator('#search-results a').first.locator('strong')).to_have_text(title)
            page.locator('#search-input').fill('create a source project')
            expect(page.locator('#search-results a').first).to_have_attribute('href', prefix + 'guide/getting-started/#create-a-source-project')
            page.locator('#search-input').fill('led::Led')
            expect(page.locator('#api-symbol-search')).to_have_attribute('href', re.compile(r'/api/led/index\.html\?search=led%3A%3ALed$'))
            page.keyboard.press('Escape')
            expect(page.locator('#search-dialog')).not_to_be_visible()
            expect(page.locator('.search-open')).to_be_focused()
            report['checks'].append('keyboard search, ranked results and focus restoration')

            main_nav = page.get_by_role('navigation', name='Main navigation')
            main_nav.get_by_role('link', name='Tutorials', exact=True).click()
            expect(page).to_have_url(url + 'guide/getting-started/')
            expect(page.locator('h1')).to_have_text('Getting started')
            expect(page.locator('#sidebar .nav-group')).to_have_count(5)
            expect(page.locator('#sidebar .nav-heading').first).to_have_accessible_name('Tutorials')
            expect(page.locator('#sidebar details[open]')).to_have_count(1)
            expect(page.locator('#sidebar details[open] .nav-heading')).to_have_accessible_name('Tutorials')
            architecture = page.locator('#sidebar .nav-group').nth(2)
            expect(architecture.locator('summary')).to_have_accessible_name('Architecture')
            architecture.locator('summary').focus()
            page.keyboard.press('Enter')
            expect(architecture).to_have_attribute('open', '')
            expect(architecture.get_by_role('link', name='Services and concurrency')).to_be_visible()
            page.keyboard.press('Enter')
            expect(architecture.get_by_role('link', name='Services and concurrency', include_hidden=True)).not_to_be_visible()
            expect(architecture.locator('summary')).to_be_focused()
            expect(page.locator('#create-a-source-project')).to_be_visible()
            expect(page.locator('#build-and-run-on-the-host')).to_be_visible()
            assert page.locator('.page-footer, .footer').count() == 0
            for item in guides:
                expect(page.locator(f'#sidebar a[href="{item["url"]}"]')).to_have_count(1)
            expect(page.locator('#sidebar a[aria-current="page"]')).to_have_text('Getting started')
            expect(page.locator('#sidebar a[href$="/reference/event-driven-demo/"]')).not_to_be_visible()
            page.screenshot(path=str(output / 'getting-started.png'), full_page=True)
            click_sidebar_link(page, 'Architecture overview')
            expect(page.locator('h1')).to_have_text('Architecture overview')
            expect(page.locator('.breadcrumb')).to_contain_text('Architecture')
            assert page.locator('.page-navigation').count() == 0
            page.screenshot(path=str(output / 'motivation-desktop.png'), full_page=True)
            click_sidebar_link(page, 'RTOS performance comparisons')
            expect(page.locator('h1')).to_have_text('RTOS performance comparisons')
            expect(page.locator('#sidebar a[aria-current="page"]')).to_have_text('RTOS performance comparisons')
            comparison = page.get_by_role('region', name='Compare development models')
            for environment in ('FreeRTOS', 'Zephyr', 'Embassy'):
                expect(comparison).to_contain_text(environment)
            expect(page.locator('.toc a')).to_have_count(page.locator('.prose h2').count())
            page.screenshot(path=str(output / 'execution-models.png'), full_page=True)
            expect(page.locator('.breadcrumb')).to_contain_text('Reference')
            report['checks'].append('architecture navigation and RTOS comparisons under Reference')
            click_sidebar_link(page, 'Platforms and qualification')
            expect(page.locator('h1')).to_have_text('Platforms and qualification')
            expect(page.locator('#sidebar details[open] .nav-heading')).to_have_accessible_name('Reference')
            expect(page.locator('#completed-validation')).to_be_visible()
            assert page.locator('.page-navigation a[rel="next"]').count() == 0
            main_nav.get_by_role('link', name='Examples', exact=True).click()
            expect(page.locator('h1')).to_have_text('NXRS examples')
            expect(page.locator('#basic-firmware')).to_be_visible()
            expect(page.locator('#iot-camera')).to_be_visible()
            assert page.locator('#experimental-iot-camera').count() == 1
            assert page.locator('#navigation-and-service-composition').count() == 1
            report['checks'].append('primary navigation, grouped sidebar, breadcrumbs, pagination and existing example anchors')
            page.goto(url + 'guide/motivation/#what-portability-promises')
            expect(page).to_have_url(url + 'guide/overview/#why-nxrs-what-portability-promises')
            expect(page.locator('#why-nxrs-what-portability-promises')).to_have_count(1)
            page.goto(url + 'reference/static-device-composition/#permanent-device-objects-and-temporary-sessions')
            expect(page).to_have_url(url + 'reference/peripheral-composition/#static-device-composition-permanent-device-objects-and-temporary-sessions')
            expect(page.locator('#static-device-composition-permanent-device-objects-and-temporary-sessions')).to_have_count(1)
            page.goto(url + 'guide/start-here/#choose-your-next-task')
            expect(page).to_have_url(url + 'guide/getting-started/#getting-started-choose-your-next-task')
            expect(page.locator('#getting-started-choose-your-next-task')).to_have_count(1)
            page.goto(url + 'guide/first-application/#build-and-run-on-the-host')
            expect(page).to_have_url(url + 'guide/getting-started/#first-application-build-and-run-on-the-host')
            expect(page.locator('#first-application-build-and-run-on-the-host')).to_have_count(1)
            report['checks'].append('consolidated routes forward old section links')
            main_nav.get_by_role('link', name='Examples', exact=True).click()

            page.get_by_role('link', name='CoreS3 and M135 setup', exact=True).click()
            expect(page).to_have_url(url + 'reference/m5stack-cores3/')
            expect(page.locator('.breadcrumb')).to_contain_text('How-to guides')
            page.locator('.prose').get_by_role('link', name='Tracker relay', exact=True).click()
            expect(page).to_have_url(url + 'reference/motion-tracker/relay/#public-live-aiding')
            expect(page.locator('#public-live-aiding')).to_be_visible()
            report['checks'].append('physical Motion Tracker setup leads to public GNSS aiding')
            main_nav.get_by_role('link', name='Examples', exact=True).click()
            page.get_by_role('link', name='Simulated Matter light', exact=True).click()
            expect(page).to_have_url(url + 'reference/matter/led-example/')
            expect(page.locator('.breadcrumb')).to_contain_text('Tutorials')
            expect(page.locator('h1')).to_have_text('Switch an Nxrs LED from Home Assistant')
            expect(page.locator('#adapt-it-to-your-own-project')).to_be_visible()
            report['checks'].append('examples lead directly to the standalone Matter light tutorial')

            main_nav.get_by_role('link', name='Tutorials', exact=True).click()
            expect(page).to_have_url(url + 'guide/getting-started/')
            expect(page.locator('h1')).to_contain_text('Getting started')
            expect(page.locator('.prose')).to_contain_text('cargo new ../hello')
            assert page.locator('.copy-code').count() > 0
            code_block = page.locator('.code-block').first
            copy_button = code_block.locator('.copy-code')
            page.mouse.move(0, 0)
            expect(copy_button).to_have_css('opacity', '0')
            height = code_block.bounding_box()['height']
            code_block.hover()
            expect(copy_button).to_have_css('opacity', '1')
            assert code_block.bounding_box()['height'] == height
            page.mouse.move(0, 0)
            copy_button.focus()
            expect(copy_button).to_have_css('opacity', '1')
            page.screenshot(path=str(output / 'guide-desktop.png'), full_page=True)
            expect(page.locator('.prose pre').filter(has_text='cargo new ../hello')).to_be_visible()
            expect(page.locator('.prose pre').filter(has_text='Hello from NXRS').first).to_be_visible()
            expect(page.locator('.page-navigation a[rel="next"]')).to_have_attribute('href', prefix + 'guide/firmware/')
            page.locator('.page-navigation a[rel="next"]').click()
            expect(page).to_have_url(url + 'guide/firmware/')
            expect(page.locator('.page-navigation a[rel="next"]')).to_have_attribute('href', prefix + 'guide/blinky/')
            page.screenshot(path=str(output / 'firmware-tutorial.png'), full_page=True)
            click_sidebar_link(page, 'Rust APIs and I/O')
            expect(page.locator('h1')).to_have_text('Rust APIs and I/O')
            expect(page.locator('#networking-and-storage')).to_be_visible()
            click_sidebar_link(page, 'Logging and telemetry')
            expect(page).to_have_url(url + 'guide/logging-telemetry/')
            expect(page.locator('h1')).to_have_text('Logging and telemetry')
            assert page.locator('.page-navigation').count() == 0
            main_nav.get_by_role('link', name='How-to guides', exact=True).click()
            expect(page).to_have_url(url + 'guide/profiles/')
            expect(page.locator('h1')).to_have_text('Configure and build')
            expect(page.locator('.breadcrumb')).to_contain_text('How-to guides')
            page.screenshot(path=str(output / 'build-workflow-desktop.png'), full_page=True)
            report['checks'].append('neutral onboarding, new subsystem guides, code controls and source-backed example')
            report['checks'].append('tutorial pagination stays in the learning path and task guides use direct navigation')

            click_sidebar_link(page, 'Services and concurrency')
            assert page.locator('.page-navigation').count() == 0
            expect(page.locator('.breadcrumb')).to_contain_text('Architecture')
            click_sidebar_link(page, 'Run a worker with Rust threads')
            expect(page.locator('.page-navigation a[rel="next"]')).to_have_attribute('href', prefix + 'guide/controller/')
            page.locator('.page-navigation a[rel="next"]').click()
            expect(page).to_have_url(url + 'guide/controller/')
            expect(page.locator('h1')).to_have_text('Build a controller')
            controller_figure = page.locator('.architecture-art').first
            controller_figure.scroll_into_view_if_needed()
            controller_image = controller_figure.locator('img')
            controller_image.evaluate('(img) => img.decode()')
            expect(controller_image).to_be_visible()
            controller_src = controller_image.evaluate('(img) => img.currentSrc')
            light = controller_image.screenshot(path=output / 'controller-light.png')
            page.locator('#theme-toggle').click()
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            dark = controller_image.screenshot(path=output / 'controller-dark.png')
            assert light != dark and controller_image.evaluate('(img) => img.currentSrc') == controller_src
            page.locator('#theme-toggle').click()
            report['checks'].append('controller command-flow SVG changes palette without changing source')

            page.goto(url + 'reference/architecture/', wait_until='networkidle')
            expect(page.locator('.reference-note a')).to_have_text('Architecture overview')
            expect(page.locator('#sidebar .reference-nav-group[open] > summary')).to_have_text('Architecture contracts')
            expect(page.locator('#sidebar a[aria-current="page"]')).to_have_text('Architecture and source ownership')
            page.goto(url + 'guide/overview/', wait_until='networkidle')
            architecture_image = page.locator('.prose .architecture-art img').first
            expect(architecture_image).to_be_visible()
            architecture_image.evaluate('(img) => img.decode()')
            page.screenshot(path=output / 'architecture-overview.png')
            report['checks'].append('engineering reference links back to guide and architecture diagram')

            for reference in ('rtos-comparison', 'concurrency-event-communication', 'rust-std-overhead'):
                page.goto(url + f'reference/{reference}/', wait_until='networkidle')
                picture = page.locator('.prose figure img').first
                picture.scroll_into_view_if_needed()
                picture.evaluate('(img) => img.decode()')
                expect(picture).to_be_visible()
                src = picture.evaluate('(img) => img.currentSrc')
                light = picture.screenshot(path=output / f'{reference}-light.png')
                page.locator('#theme-toggle').click()
                dark = picture.screenshot(path=output / f'{reference}-dark.png')
                assert light != dark and picture.evaluate('(img) => img.currentSrc') == src
                page.locator('#theme-toggle').click()
            report['checks'].append('reference figures render in both palettes from one SVG')

            main_nav.get_by_role('link', name='Reference', exact=True).click()
            expect(page.locator('.reference-category h2').first).to_have_text('Architecture contracts')
            expected = sorted(item['url'] for item in search if item['section'] == 'Reference' and item['purpose'] == 'Reference')
            actual = sorted(page.locator('.reference-category .reference-list a').evaluate_all('(links) => links.map(a => a.getAttribute("href"))'))
            assert actual == expected, (actual, expected)
            sidebar_reference_links = sorted(page.locator('#sidebar .reference-nav-group a').evaluate_all('(links) => links.map(a => a.getAttribute("href"))'))
            assert sidebar_reference_links == sorted(item['url'] for item in search if item['section'] == 'Reference')
            page.screenshot(path=str(output / 'reference-index.png'), full_page=True)
            report['checks'].append('categorized reference index retains every source exactly once')

            click_sidebar_link(page, 'Rust API reference')
            expect(page.locator('h1')).to_have_text('Rust API reference')
            expect(page.locator('.api-catalog tbody tr')).to_have_count(len(libraries))
            expect(page.locator('#api-navigation td').last).to_contain_text('ble')
            expect(page.locator('#api-telemetry td').last).to_contain_text('collector-tls')
            expect(page.locator('#api-led th')).to_have_text('led')
            page.screenshot(path=str(output / 'api-catalog-desktop.png'), full_page=True)
            page.keyboard.press('/')
            page.locator('#search-input').fill('led')
            page.locator(f'#search-results a[href="{prefix}api/led/index.html"]').click()
            expect(page).to_have_url(url + 'api/led/index.html')
            expect(page.locator('h1')).to_contain_text('led')
            page.locator('main a.trait[href="trait.Led.html"]').click()
            expect(page.locator('[id="tymethod.set"]')).to_contain_text('fn set')
            api_nav = page.get_by_role('navigation', name='NXRS documentation')
            expect(api_nav.get_by_role('link', name='User guide', exact=True)).to_be_visible()
            expect(api_nav.get_by_role('link', name='NXRS home')).to_be_visible()
            # The site has an explicit light preference from the earlier theme checks.
            expect(page.locator('html')).to_have_attribute('data-theme', 'light')
            for theme in ('light', 'dark'):
                if page.locator('html').get_attribute('data-theme') != theme:
                    page.locator('#nxrs-api-theme').click()
                expect(page.locator('html')).to_have_attribute('data-theme', theme)
                assert page.evaluate("localStorage.getItem('nxrs-theme')") == theme
                assert page.locator('body').evaluate("(el) => getComputedStyle(el).color") == (
                    'rgb(24, 44, 61)' if theme == 'light' else 'rgb(234, 242, 248)')
                page.screenshot(path=str(output / f'api-led-{theme}.png'), full_page=True)
            source_link = page.locator('[id="tymethod.set"] a.src')
            source_url = urljoin(page.url, source_link.get_attribute('href'))
            source_link.click()
            expect(page).to_have_url(source_url)
            expect(page.locator('pre.rust')).to_contain_text('fn set')
            api_nav.get_by_role('link', name='NXRS API reference', exact=True).click()
            expect(page).to_have_url(url + 'api/index.html')
            expect(page.locator('h1')).to_have_text('Rust API reference')
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            page.locator('#theme-toggle').click()
            page.goto(url + 'api/led/trait.Led.html', wait_until='networkidle')
            expect(page.locator('html')).to_have_attribute('data-theme', 'light')
            # System theme changes still work when the user restores that preference.
            page.goto(url + 'api/settings.html', wait_until='networkidle')
            page.locator('input[name="theme"][value="dark"]').check()
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            assert page.evaluate("localStorage.getItem('nxrs-theme')") == 'dark'
            page.locator('input[name="theme"][value="system preference"]').check()
            assert page.evaluate("localStorage.getItem('nxrs-theme')") is None
            page.emulate_media(color_scheme='dark')
            expect(page.locator('html')).to_have_attribute('data-theme', 'dark')
            page.emulate_media(color_scheme='light')
            expect(page.locator('html')).to_have_attribute('data-theme', 'light')
            report['checks'].append('API catalog, public trait and method, source link, shared palette and theme preference')

            # Check public routes for acquisition, shared I/O and protocol modules.
            for route in ('camera/capture/', 'camera/replay/', 'media_recording/recording/',
                          'person_detection/wire/', 'media_stream/wire/',
                          'connectivity/ble/', 'recording/', 'ppg/', 'temperature/'):
                page.goto(url + 'api/' + route + 'index.html', wait_until='networkidle')
                expect(page.locator('h1')).to_contain_text(route.rstrip('/').split('/')[-1])
                expect(api_nav.get_by_role('link', name='NXRS API reference', exact=True)).to_be_visible()
            report['checks'].append('documented capture, replay, recording and protocol modules are readable')

            page.goto(url + 'api/peripheral/imu/trait.Imu.html', wait_until='networkidle')
            for crate in ('bmi270', 'lsm6dso'):
                expect(page.locator(f'#implementors-list a[href$="{crate}/struct.Device.html"]').first).to_be_visible()
            report['checks'].append('cross-crate chip implementations load into the peripheral contract')

            page.goto(url + 'api/imu/index.html', wait_until='networkidle')
            # Current rustdoc creates its search form when search is opened.
            page.keyboard.press('/')
            symbol_search = page.get_by_role('searchbox', name='Run search in the documentation')
            symbol_search.click()
            page.wait_for_function("() => typeof document.querySelector('.search-form')?.onsubmit === 'function'")
            symbol_search.fill('led::LedSet')
            symbol_search.press('Enter')
            symbol = page.locator('#search .search-results.active a[href$="led/struct.LedSet.html"]').first
            expect(symbol).to_be_visible()
            symbol.click()
            expect(page).to_have_url(url + 'api/led/struct.LedSet.html')
            expect(page.locator('#main-content h1')).to_contain_text('LedSet')
            api_nav.get_by_role('link', name='NXRS API reference', exact=True).click()
            expect(page.locator('h1')).to_have_text('Rust API reference')
            report['checks'].append('native rustdoc symbol search finds and opens an item in another crate')

            check_wearable_demos(page, url, output)
            report['checks'].append('wearable demos: recorded health, received audio, peer interactions, restart retention and responsive theme')
            check_live_microphone(page, url, output)
            report['checks'].append('live microphone through browser audio capture, ordered recording, decoding, release on stop/reboot and permission refusal')
            check_imu_demo(page, url, site, output)
            check_camera_demo(page, url, output)
            check_tracker_roundtrip(page, url, output)
            mapbox_browser = p.chromium.launch(**{**launch, 'args': [*launch['args'], '--enable-unsafe-swiftshader', '--use-angle=swiftshader']})
            try:
                check_tracker_mapbox(mapbox_browser, url, site, output)
            finally:
                mapbox_browser.close()
            report['checks'].append('Motion Tracker telemetry diagram adapts to desktop and phone widths in both themes')
            report['checks'].append('Motion Tracker quick and recorded drive pairing, live sensor data and map replies rendered on the firmware display')
            report['checks'].append('shared light/dark theme across all demos; real Mapbox renderer, position follow, live style switch and offline recovery')
            report['checks'].append('Home Cam firmware, JPEG decode and quality comparison, deferred loading and mobile stop')
            report['checks'].append('inline IMU selectors, deferred firmware loading, four recorded firmware runs, sample count and values, mobile stop')

            page.set_viewport_size({'width': 390, 'height': 844})
            routes = ['', 'reference/', 'api/'] + [item['url'][len(prefix):] for item in guides]
            routes += [f'reference/{name}/' for name in ('rtos-comparison', 'std-channel-performance', 'rust-std-footprint', 'nuttx-std', 'camera-performance', 'emulation')]
            for route in routes:
                page.goto(url + route, wait_until='networkidle')
                width = page.evaluate('({viewport: innerWidth, document: document.documentElement.scrollWidth})')
                assert width['document'] <= width['viewport'] + 1, (route, width)
                if route == 'guide/motion-tracker/':
                    frame = page.locator('.tracker-demo iframe')
                    assert page.locator('iframe').count() == 1
                    assert frame.get_attribute('src') is None
                    assert frame.get_attribute('data-src') == prefix + 'demos/motion-tracker/'
                elif route == 'guide/sensor-bus/':
                    frame = page.locator('.imu-demo iframe')
                    assert page.locator('iframe').count() == 1
                    assert frame.get_attribute('src') == prefix + 'demos/imu/'
                    assert frame.get_attribute('loading') == 'lazy'
                elif route == 'guide/home-cam/':
                    frame = page.locator('.camera-demo iframe')
                    assert page.locator('iframe').count() == 1
                    assert frame.get_attribute('src') == prefix + 'demos/home-cam/'
                    assert frame.get_attribute('loading') == 'lazy'
                elif route in ('guide/smartwatch/', 'guide/voice-wearable/'):
                    frame = page.locator('.wearable-demo iframe')
                    app = 'watch' if route == 'guide/smartwatch/' else 'voice'
                    assert page.locator('iframe').count() == 1
                    assert frame.get_attribute('src') is None
                    assert frame.get_attribute('data-src') == prefix + 'demos/wearable/?app=' + app
                else:
                    assert page.locator('iframe').count() == 0
                expect(page.locator('#menu-toggle')).to_be_visible()
                assert page.locator('.header').evaluate('(header) => header.getBoundingClientRect().height <= 70')
                expect(main_nav).not_to_be_visible()
                if route == 'guide/design-tradeoffs/':
                    table = page.get_by_role('region', name='Compare development models')
                    expect(table).to_be_visible()
                    assert table.evaluate('(e) => e.scrollWidth <= e.clientWidth + 1')
                    expect(table.locator('td[data-label="Hardware and configuration"]').first).to_be_visible()
                    numeric = page.locator('.prose table').first
                    if numeric.evaluate('(e) => e.scrollWidth > e.clientWidth + 1'):
                        numeric.focus()
                        page.keyboard.press('ArrowRight')
                        expect(numeric).not_to_have_js_property('scrollLeft', 0)
                if route == 'reference/rtos-comparison/':
                    mobile_figure = page.locator('.prose figure')
                    mobile_figure.scroll_into_view_if_needed()
                    mobile_figure.locator('img').evaluate('(img) => img.decode()')
                    mobile_figure.screenshot(path=str(output / 'rtos-comparison-mobile.png'))
            page.set_viewport_size({'width': 320, 'height': 800})
            page.goto(url + 'guide/design-tradeoffs/', wait_until='networkidle')
            assert page.locator('html').evaluate('(e) => e.scrollWidth <= e.clientWidth + 1')
            expect(page.get_by_role('region', name='Compare development models')).to_be_visible()
            page.set_viewport_size({'width': 390, 'height': 844})
            page.goto(url + 'guide/getting-started/', wait_until='networkidle')
            expect(page.locator('.mobile-toc')).to_be_visible()
            assert page.locator('.mobile-toc').evaluate(
                "(toc) => Boolean(toc.compareDocumentPosition(document.querySelector('article h1')) & Node.DOCUMENT_POSITION_PRECEDING)"
            )
            page.locator('.mobile-toc summary').click()
            section_link = page.locator('.mobile-toc a').first
            section_target = section_link.get_attribute('href')
            section_link.click()
            expect(page).to_have_url(url + 'guide/getting-started/' + section_target)
            expect(page.locator(section_target)).to_be_visible()
            page.locator('#menu-toggle').click()
            expect(page.locator('#menu-toggle')).to_have_attribute('aria-expanded', 'true')
            expect(page.locator('#sidebar')).to_be_visible()
            page.keyboard.press('Escape')
            expect(page.locator('#menu-toggle')).to_have_attribute('aria-expanded', 'false')
            expect(page.locator('#menu-toggle')).to_be_focused()
            page.screenshot(path=str(output / 'guide-mobile.png'), full_page=True)
            page.locator('#menu-toggle').click()
            click_sidebar_link(page, 'Architecture overview')
            expect(page).to_have_url(url + 'guide/overview/')
            expect(page.locator('#menu-toggle')).to_have_attribute('aria-expanded', 'false')
            page.goto(url, wait_until='networkidle')
            page.screenshot(path=str(output / 'home-mobile.png'), full_page=True)
            page.locator('#menu-toggle').click()
            for label in ('Tutorials', 'How-to guides', 'Architecture', 'Examples', 'Reference', 'GitHub ↗'):
                expect(main_nav.get_by_role('link', name=label, exact=True)).to_be_visible()
            page.keyboard.press('Escape')
            report['checks'].append(f'mobile layout without page overflow on {len(routes)} routes; compact header, menu, Escape and navigation')

            page.goto(url + 'api/led/trait.Led.html', wait_until='networkidle')
            width = page.evaluate('({viewport: innerWidth, document: document.documentElement.scrollWidth})')
            assert width['document'] <= width['viewport'] + 1, width
            expect(api_nav.get_by_role('link', name='NXRS API reference', exact=True)).to_be_visible()
            page.screenshot(path=str(output / 'api-led-mobile.png'), full_page=True)
            page.set_viewport_size({'width': 320, 'height': 844})
            page.goto(url + 'api/imu/trait.Device.html', wait_until='networkidle')
            for theme in ('light', 'dark'):
                if page.locator('html').get_attribute('data-theme') != theme:
                    page.locator('#nxrs-api-theme').click()
                expect(page.locator('html')).to_have_attribute('data-theme', theme)
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth + 1')
                page.screenshot(path=str(output / f'api-imu-320-{theme}.png'), full_page=True)
            page.emulate_media(color_scheme='light')
            api_nav.get_by_role('link', name='User guide', exact=True).click()
            expect(page).to_have_url(url + 'guide/getting-started/')
            report['checks'].append('generated API mobile layout and return to the guide')

            touch = browser.new_context(viewport={'width': 320, 'height': 844}, has_touch=True, is_mobile=True)
            phone = touch.new_page()
            phone.goto(url + 'guide/firmware/', wait_until='networkidle')
            first_block = phone.locator('.code-block').first
            touch_copy = first_block.get_by_role('button', name='Copy code', exact=True)
            expect(touch_copy).to_have_css('opacity', '1')
            code_bounds = first_block.locator('pre').bounding_box()
            button_bounds = touch_copy.bounding_box()
            assert code_bounds['x'] + code_bounds['width'] <= button_bounds['x'], (code_bounds, button_bounds)
            assert button_bounds['width'] >= 44 and button_bounds['height'] >= 44
            touch.close()
            report['checks'].append('touch copy button remains accessible beside code without obscuring text')

            no_js = browser.new_context(java_script_enabled=False, viewport={'width': 390, 'height': 844})
            no_js.on('request', observe_request)
            no_js.on('response', observe_response)
            plain = no_js.new_page()
            plain.goto(url + 'guide/getting-started/')
            expect(plain.locator('h1')).to_have_text('Getting started')
            expect(plain.locator('#sidebar')).to_be_visible()
            plain.locator('.mobile-toc summary').click()
            expect(plain.locator('.mobile-toc nav')).to_be_visible()
            click_sidebar_link(plain, 'Building for NuttX')
            expect(plain.locator('h1')).to_have_text('Building for NuttX')
            click_sidebar_link(plain, 'NXRS examples')
            expect(plain.locator('h1')).to_have_text('NXRS examples')
            assert plain.locator('iframe').count() == 0
            click_sidebar_link(plain, 'Rust API reference')
            expect(plain.locator('h1')).to_have_text('Rust API reference')
            plain.locator('#api-led a').click()
            plain.locator('main a.trait[href="trait.Led.html"]').click()
            expect(plain.locator('[id="tymethod.set"]')).to_contain_text('fn set')
            plain.get_by_role('navigation', name='NXRS documentation').get_by_role('link', name='User guide', exact=True).click()
            expect(plain.locator('h1')).to_have_text('Getting started')
            no_js.close()
            report['checks'].append('mobile reading, grouped navigation and public API reading without JavaScript')

            assert not external_requests, external_requests
            assert not failed_responses, failed_responses
            assert not errors, errors
            report['checks'].append('no failed local resources or external requests in default offline site and demo paths')
            context.close()
            browser.close()
        report['result'] = 'passed'
    finally:
        server.shutdown()
        server.server_close()
        report['page_errors'] = errors
        report['external_requests'] = external_requests
        report['failed_responses'] = failed_responses
        (output / 'browser-report.json').write_text(json.dumps(report, indent=2) + '\n')
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--site', required=True, type=Path)
    parser.add_argument('--base-path', default='/nxrs/')
    parser.add_argument('--out', default=Path('target/website-browser'), type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.site, args.base_path, args.out), indent=2))
