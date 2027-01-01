"""Pinned native stop/ownership source regressions; no DMA timing qualification."""
import os
from pathlib import Path
import re
import runpy
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
CAM = 'arch/xtensa/src/esp32s3/esp32s3_cam.c'
CAP = 'drivers/video/v4l2_cap.c'
QUEUE = 'drivers/video/video_framebuff.c'
PATCH = '0102-camera-stop-acknowledgement.patch'
IRQ_PATCH = '0125-esp32s3-camera-smp-irq-lifetime.patch'
CONTINUOUS_PATCH = '0190-camera-continuous-staged-capture.patch'


def function(source, name):
    match = re.search(r'^static[^;\n]*\b' + name + r'\([^;]*?\)\n\{', source, re.M)
    if match is None:
        raise ValueError('missing native function: ' + name)
    end = source.index('\n}\n', match.end()) + 3
    return source[match.start():end]


class CameraStopTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix='nxrs-camera-stop-')
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.directory = directory = Path(cls.temporary.name)
        series = runpy.run_path(str(ROOT / 'tools/apply-nuttx-patches.py'))['SERIES']['nuttx']
        assert series.count(PATCH) == series.count(IRQ_PATCH) == 1
        assert series.index(PATCH) < series.index(IRQ_PATCH)
        revision = subprocess.check_output(['git', 'rev-parse', ':external/nuttx'], cwd=ROOT, text=True).strip()
        def upstream(path):
            return subprocess.check_output(['git', '-C', str(ROOT / 'external/nuttx'),
                                            'show', f'{revision}:{path}'], text=True)
        for path in (CAM, CAP):
            target = directory / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(upstream(path))
        env = {**os.environ, 'GIT_CEILING_DIRECTORIES': str(directory.parent)}
        for name in series[:series.index(CONTINUOUS_PATCH)]:
            if name in (PATCH, IRQ_PATCH):
                continue
            subprocess.run(['git', 'apply', '--include=' + CAM, '--include=' + CAP,
                            str(ROOT / 'upstream/nuttx/patches' / name)], cwd=directory,
                           env=env, check=True, capture_output=True)
        # The register definitions are the actual pinned target header, not
        # fixture-selected masks. Only its SoC address/include dependency is stubbed.
        header = upstream('arch/xtensa/src/esp32s3/hardware/esp32s3_dma.h')
        (directory / 'dma_registers.h').write_text(header.replace(
            '#include "esp32s3_soc.h"', '#define DR_REG_GDMA_BASE 0\n#define BIT(n) (1u << (n))'))
        cls.binaries = {}
        for version, patch in (('baseline', None), ('stop-only', PATCH), ('current', IRQ_PATCH)):
            if version == 'current':
                # Reconstruct the current driver in its real patch order.
                for path in (CAM, CAP):
                    (directory / path).write_text(upstream(path))
                for name in series:
                    subprocess.run(['git', 'apply', '--include=' + CAM, '--include=' + CAP,
                                    str(ROOT / 'upstream/nuttx/patches' / name)], cwd=directory,
                                   env=env, check=True, capture_output=True)
            elif patch:
                subprocess.run(['git', 'apply', '--check', '--whitespace=error',
                                str(ROOT / 'upstream/nuttx/patches' / patch)], cwd=directory,
                               env=env, check=True, capture_output=True)
                subprocess.run(['git', 'apply', str(ROOT / 'upstream/nuttx/patches' / patch)],
                               cwd=directory, env=env, check=True, capture_output=True)
            for source, include, fixture, names in (
                (CAM, 'camera_stop', 'esp32s3_camera_stop',
                 ('cam_stop_dma', 'cam_prepare_frame', 'cam_interrupt',
                  'esp32s3_cam_config', 'esp32s3_cam_stop_capture', 'esp32s3_cam_uninit')),
                (CAP, 'v4l2_stop', 'v4l2_camera_stop',
                 ('stop_capture', 'start_capture', 'change_capture_state', 'cleanup_resources',
                  'complete_capture', 'capture_reqbufs', 'capture_qbuf', 'capture_streamoff',
                  'capture_takepict_stop', 'capture_open', 'capture_close', 'capture_unlink')),
            ):
                actual = (directory / source).read_text()
                if source == CAM and version == 'current':
                    names = ('cam_stop_dma', 'cam_prepare_frame', 'cam_complete_frame',
                             'cam_stop_copy', 'cam_copy_late', 'cam_copy_next',
                             'cam_stage_progress', 'cam_stage_end_rx', 'cam_frame_boundary',
                             'cam_gpio_interrupt', 'cam_interrupt',
                             'esp32s3_cam_config', 'esp32s3_cam_stop_capture', 'esp32s3_cam_uninit')
                selected = [function(actual, name) for name in names
                            if name != 'cam_stop_dma' or version != 'baseline']
                (directory / (include + '.inc')).write_text('\n'.join(selected))
                binary = directory / f'{fixture}-{version}'
                built = subprocess.run(['cc', '-std=c11', '-Wall', '-Werror', '-Wno-unused-function',
                                        *(['-DTEST_STAGED'] if version == 'current' and source == CAM else []),
                                        '-I', str(directory), str(ROOT / 'tests/host' / (fixture + '.c')),
                                        '-o', str(binary)], capture_output=True, text=True)
                if built.returncode:
                    raise AssertionError(f'{binary.name}:\n' + (built.stdout + built.stderr)[-12000:])
                cls.binaries[fixture, version] = binary
        # Active-high JPEG now uses the continuous DMA ring. Include the
        # actual interrupt and worker alongside the stop/edge functions.
        actual = (directory / CAM).read_text()
        names = ('cam_stop_dma', 'cam_prepare_frame', 'cam_complete_frame',
                 'cam_stop_copy', 'cam_copy_late', 'cam_copy_next',
                 'cam_stage_progress', 'cam_stage_end_rx', 'cam_jpeg_reset_ring',
                 'cam_jpeg_start_dma', 'cam_jpeg_receive', 'cam_jpeg_worker_done',
                 'cam_jpeg_publish', 'cam_jpeg_fault', 'cam_jpeg_worker',
                 'cam_jpeg_interrupt', 'cam_raw_interrupt', 'cam_frame_boundary', 'cam_gpio_interrupt',
                 'cam_interrupt', 'esp32s3_cam_config', 'esp32s3_cam_stop_capture',
                 'esp32s3_cam_uninit')
        (directory / 'camera_stop.inc').write_text('\n'.join(function(actual, name) for name in names))
        binary = directory / 'esp32s3_camera_stop-frame-high'
        built = subprocess.run(['cc', '-std=c11', '-Wall', '-Werror', '-Wno-unused-function',
                                '-DTEST_STAGED', '-DCONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH',
                                '-I', str(directory), str(ROOT / 'tests/host/esp32s3_camera_stop.c'),
                                '-o', str(binary)], capture_output=True, text=True)
        if built.returncode:
            raise AssertionError(f'{binary.name}:\n' + (built.stdout + built.stderr)[-12000:])
        cls.binaries['esp32s3_camera_stop', 'frame-high'] = binary

    def cases(self, fixture, cases, baseline_refuses=(), baseline='baseline', current='current'):
        for case in cases:
            with self.subTest(case=case):
                result = subprocess.run([str(self.binaries[fixture, current]), str(case)],
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        for case in baseline_refuses:
            with self.subTest(baseline=case):
                # Baseline must compile and reach a failed behavioral assertion.
                result = subprocess.run([str(self.binaries[fixture, baseline]), str(case)],
                                        capture_output=True, text=True, timeout=5)
                self.assertNotEqual(result.returncode, 0, 'baseline unexpectedly satisfied stop contract')
                self.assertIn('Assertion', result.stderr)

    def test_dma_acknowledgment_and_uninit_retention(self):
        self.cases('esp32s3_camera_stop', (0, 1, 2), baseline_refuses=(0, 1, 2))

    def test_isr_does_not_publish_or_rearm_pending_dma(self):
        self.cases('esp32s3_camera_stop', (3, 4), baseline_refuses=(3,))

    def test_camera_reopens_after_close_on_another_cpu(self):
        self.cases('esp32s3_camera_stop', (5,), baseline_refuses=(5,), baseline='stop-only')

    def test_staging_reuse_and_stalled_copy(self):
        self.cases('esp32s3_camera_stop', (6, 7, 8))

    def test_frame_high_jpeg_defers_publication_and_recycles_descriptors(self):
        self.cases('esp32s3_camera_stop', (14, 15, 16), current='frame-high')

    def test_staged_capture_waits_for_physical_edge(self):
        self.cases('esp32s3_camera_stop', (9, 10, 11))

    def test_frame_high_capture_arms_only_in_vertical_blanking(self):
        self.cases('esp32s3_camera_stop', (12, 13), baseline_refuses=(12,),
                   baseline='current', current='frame-high')

    def test_async_stop_partial_start_and_queue_ownership(self):
        self.cases('v4l2_camera_stop', (0, 1, 4, 5, 6, 7), baseline_refuses=(0, 1, 4, 5, 6))

    def test_ring_keeps_active_and_dequeued_buffers_disjoint(self):
        root = self.directory
        revision = subprocess.check_output(['git', 'rev-parse', ':external/nuttx'],
                                           cwd=ROOT, text=True).strip()
        source = subprocess.check_output(['git', '-C', str(ROOT / 'external/nuttx'),
                                          'show', f'{revision}:{QUEUE}'], text=True)
        target = root / QUEUE
        target.write_text(source)
        series = runpy.run_path(str(ROOT / 'tools/apply-nuttx-patches.py'))['SERIES']['nuttx']
        for name in series:
            subprocess.run(['git', 'apply', '--include=' + QUEUE,
                            str(ROOT / 'upstream/nuttx/patches' / name)], cwd=root,
                           env={**os.environ, 'GIT_CEILING_DIRECTORIES': str(root.parent)},
                           check=True, capture_output=True)
        actual = target.read_text()
        # Preserve function bodies from the patched native queue.
        bodies = [function(actual, name) for name in
                  ('is_last_one', 'dequeue_vbuf_unsafe')]
        for name in ('video_framebuff_queue_container',
                     'video_framebuff_dq_valid_container',
                     'video_framebuff_capture_done'):
            match = re.search(r'^[^;\n]*\b' + name + r'\([^;]*?\)\n\{', actual, re.M)
            self.assertIsNotNone(match, name)
            end = actual.index('\n}\n', match.end()) + 3
            bodies.append(actual[match.start():end])
        (root / 'camera_ring.inc').write_text('\n'.join(bodies))
        binary = root / 'camera_ring'
        subprocess.run(['cc', '-std=c11', '-Wall', '-Werror', '-I', str(root),
                        str(ROOT / 'tests/host/camera_ring.c'), '-o', str(binary)],
                       check=True, capture_output=True)
        subprocess.run([str(binary)], check=True, capture_output=True, timeout=5)

    def test_completion_timestamp_domain(self):
        self.cases('v4l2_camera_stop', (8,), baseline_refuses=(8,))

    def test_failed_consuming_close_retains_native_owners(self):
        self.cases('v4l2_camera_stop', (2, 3), baseline_refuses=(2, 3))


if __name__ == '__main__':
    unittest.main()
