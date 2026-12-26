"""Source admission and archive rejection; no hardware or network access."""
import ctypes
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class TlsSdkTests(unittest.TestCase):
    def test_trusted_usb_supervisor_controls(self):
        subprocess.run([sys.executable, str(ROOT/'tests/nuttx-std/stream/tls_provision.py')],
                       check=True, capture_output=True, timeout=10)

    def test_nuttx_factory_rejects_unqualified_sources_and_uses_nonblocking(self):
        rp = {'BUILD_FLAT', 'ARCH_CHIP_RP23XX', 'RP23XX_RNG',
              'DEV_RANDOM', 'DEV_URANDOM_ARCH'}
        s3 = {'BUILD_FLAT', 'ARCH_CHIP_ESP32S3', 'ESP32S3_RNG',
              'DEV_RANDOM', 'ESPRESSIF_WIFI'}
        cases = [(rp, True),
                 (rp - {'RP23XX_RNG'}, False),
                 (rp | {'SMP'}, False),
                 (rp | {'DEV_URANDOM_RANDOM_POOL'}, False),
                 (s3, True),
                 (s3 | {'SMP'}, True)]
        cases.extend((s3 - {required}, False) for required in s3)
        cases.extend((s3 | {unsupported}, False)
                     for unsupported in ('PM', 'ESPRESSIF_AUTO_SLEEP',
                                         'ESP32S3_AUTO_SLEEP'))
        qemu = (s3 - {'ESPRESSIF_WIFI'}) | {'ESP32S3_QEMU_IMAGE'}
        cases.extend([(qemu, True), (qemu, False), (qemu - {'DEV_RANDOM'}, False)])
        with tempfile.TemporaryDirectory() as temporary:
            work = Path(temporary)
            (work/'nuttx').mkdir()
            for index, (config, expected) in enumerate(cases):
                defines = [f'#define CONFIG_{name} 1' for name in config]
                if 'RP23XX_RNG' in config:
                    defines.append('#define CONFIG_RP23XX_RNG_POLL_TIMEOUT 100000')
                (work/'nuttx/config.h').write_text('\n'.join(defines)+'\n')
                library = work/f'gate{index}.so'
                marker = work/'marker.c'
                is_qemu = expected and 'ESP32S3_QEMU_IMAGE' in config
                marker.write_text('#include <stdbool.h>\nbool esp32s3_qemu_entropy_available(void) { return '
                                  + str(int(is_qemu)) + '; }\n')
                chip = next((chip for chip in ('rp23xx', 'esp32s3')
                             if f'ARCH_CHIP_{chip.upper()}' in config), 'unbound')
                ffi = ROOT/'shared/tls/src/platform/nuttx/ffi'
                subprocess.run(['cc', '-shared', '-fPIC', '-Wall', '-Wextra', '-Werror',
                                '-I'+str(work), str(ffi/'rng.c'), str(ffi/'chips'/chip/'rng.c'),
                                str(marker), '-o', str(library)], check=True, capture_output=True)
                gate = ctypes.CDLL(str(library))
                gate.tls_rng_admitted.restype = ctypes.c_bool
                self.assertEqual(gate.tls_rng_admitted(), expected,
                                 f'configuration {sorted(config)}')
                self.assertEqual(gate.tls_entropy_open_flags(), os.O_NONBLOCK)
