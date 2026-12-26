"""Qualify math artifact checks with real ELF links and disassembly fixtures."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
CHECKER = ROOT / 'tools/build/nuttx/check-math.py'
SPEC = importlib.util.spec_from_file_location('nxrs_math_artifacts', CHECKER)
MATH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MATH)


def disassembly(target, modes):
    functions = []
    arm = target.startswith('thumb')
    xtensa = target.startswith('xtensa')
    for width in (32, 64):
        hardware = modes[f'f{width}'] == 'hardware'
        for operation in ('add', 'mul', 'div'):
            if hardware:
                if arm:
                    instruction = f'v{operation}.f{width} s0, s0, s1'
                elif xtensa and operation == 'div':
                    instruction = f'call8 __div{"sf" if width == 32 else "df"}3'
                elif xtensa:
                    instruction = f'{operation}.s f0, f0, f1'
                else:
                    register = 's' if width == 32 else 'd'
                    instruction = f'f{operation} {register}0, {register}0, {register}1'
            elif arm:
                instruction = f'bl __aeabi_{"f" if width == 32 else "d"}{operation}'
            else:
                instruction = f'call8 __{operation}{"sf" if width == 32 else "df"}3'
            functions.append((f'{operation}{width}', instruction))
        if arm and hardware:
            square_root = f'vsqrt.f{width} s0, s0'
        elif hardware and not xtensa:
            register = 's' if width == 32 else 'd'
            square_root = f'fsqrt {register}0, {register}0'
        else:
            square_root = f'bl {"sqrtf" if width == 32 else "sqrt"}'
        functions.extend([(f'sqrt{width}', square_root),
                          (f'sin{width}', f'bl {"sinf" if width == 32 else "sin"}')])
    return ''.join(f'{index * 16:08x} <math_probe_{name}>:\n  0:  0000  {code}\n'
                   for index, (name, code) in enumerate(functions))


class InstructionTests(unittest.TestCase):
    CASES = [
        ('thumbv8m.main-nuttx-eabihf', {'f32': 'hardware', 'f64': 'software'}),
        ('thumbv8m.main-nuttx-eabi', {'f32': 'software', 'f64': 'software'}),
        ('xtensa-esp32s3-nuttx', {'f32': 'hardware', 'f64': 'software'}),
        ('aarch64-nuttx-sim-darwin', {'f32': 'hardware', 'f64': 'hardware'}),
    ]

    def test_declared_hardware_and_explicit_software_paths(self):
        for target, modes in self.CASES:
            with self.subTest(target=target):
                MATH.check_instructions(disassembly(target, modes), target, modes)

    def test_missing_instruction_or_software_helper_is_rejected(self):
        for target, modes in self.CASES:
            for name in ('add32', 'mul32', 'div32', 'add64', 'mul64', 'div64'):
                with self.subTest(target=target, probe=name):
                    code = disassembly(target, modes)
                    body = MATH.bodies(code)[name]
                    code = code.replace(body, '  0:  0000  nop\n')
                    with self.assertRaisesRegex(AssertionError, name):
                        MATH.check_instructions(code, target, modes)

    def test_missing_function_is_rejected(self):
        target, modes = self.CASES[0]
        code = disassembly(target, modes).replace('<math_probe_mul32>', '<unrelated>')
        with self.assertRaisesRegex(AssertionError, 'missing compiled mul32'):
            MATH.check_instructions(code, target, modes)

    def test_missing_division_function_is_rejected(self):
        for target, modes in self.CASES:
            for name in ('div32', 'div64'):
                with self.subTest(target=target, probe=name):
                    code = disassembly(target, modes).replace(
                        f'<math_probe_{name}>', '<unrelated>')
                    with self.assertRaisesRegex(AssertionError, f'missing compiled {name}'):
                        MATH.check_instructions(code, target, modes)

    def test_hardware_division_cannot_silently_use_software_helper(self):
        for target, modes in (self.CASES[0], self.CASES[3]):
            with self.subTest(target=target):
                code = disassembly(target, modes)
                body = MATH.bodies(code)['div32']
                code = code.replace(body, '  0:  0000  bl __divsf3\n')
                with self.assertRaisesRegex(AssertionError, 'div32'):
                    MATH.check_instructions(code, target, modes)

    def test_transcendental_probe_must_reach_platform_symbol(self):
        target, modes = self.CASES[0]
        code = disassembly(target, modes).replace('bl sinf\n', 'bl private_portable_sinf\n')
        with self.assertRaisesRegex(AssertionError, 'sin32'):
            MATH.check_instructions(code, target, modes)

    def test_rust_hardware_sqrt_cannot_silently_use_software(self):
        target, modes = self.CASES[0]
        code = disassembly(target, modes).replace('vsqrt.f32 s0, s0', 'bl sqrtf')
        with self.assertRaisesRegex(AssertionError, 'sqrt32'):
            MATH.check_instructions(code, target, modes)

    def test_native_sqrt_call_requires_explicit_archive_verification_path(self):
        target, modes = self.CASES[0]
        code = disassembly(target, modes).replace('vsqrt.f32 s0, s0', 'bl sqrtf')
        MATH.check_instructions(code, target, modes, strict_sqrt=False)

    def test_native_sqrt_cannot_skip_instruction_and_platform_call(self):
        target, modes = self.CASES[0]
        code = disassembly(target, modes).replace('vsqrt.f32 s0, s0', 'nop')
        with self.assertRaisesRegex(AssertionError, 'sqrt32'):
            MATH.check_instructions(code, target, modes, strict_sqrt=False)

    def test_optimized_python_cannot_disable_gate(self):
        for optimized in ('argument', 'environment'):
            with self.subTest(optimized=optimized):
                command = [sys.executable]
                environment = os.environ.copy()
                environment.pop('PYTHONOPTIMIZE', None)
                if optimized == 'argument':
                    command.append('-O')
                else:
                    environment['PYTHONOPTIMIZE'] = '1'
                result = subprocess.run([*command, str(CHECKER), '--help'],
                                        env=environment, capture_output=True, text=True,
                                        timeout=10, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertRegex(result.stdout + result.stderr, r'(?i)python optimization')



# Captured from the pinned Espressif Rust compiler for xtensa-esp32s3-nuttx.
# Only the temporary object pathname is normalized; instruction/relocation
# records retain the compiler's per-function literal-pool layout.
XTENSA_RUST_PROBES = r"""math-probes.o: file format elf32-xtensa-le


Disassembly of section .text.math_probe_add32:

00000000 <math_probe_add32>:
   0:	004136        	entry	a1, 32
   3:	fa8350        	wfr	f8, a3
   6:	fa9250        	wfr	f9, a2
   9:	0a8980        	add.s	f8, f9, f8
   c:	fa2840        	rfr	a2, f8
   f:	f01d      	retw.n

Disassembly of section .literal.math_probe_add64:

00000000 <.literal.math_probe_add64>:
   0:	000000        	ill
			0: R_XTENSA_32	__adddf3
	...

Disassembly of section .text.math_probe_add64:

00000000 <math_probe_add64>:
   0:	004136        	entry	a1, 32
   3:	05dd      	mov.n	a13, a5
   5:	04cd      	mov.n	a12, a4
   7:	03bd      	mov.n	a11, a3
   9:	02ad      	mov.n	a10, a2
   b:	ffff81        	l32r	a8, 8 <math_probe_add64+0x8> (8102ad03 <math_probe_add64+0x8102ad03>)
			b: R_XTENSA_SLOT0_OP	.literal.math_probe_add64
   e:	0008e0        	callx8	a8
  11:	0a2d      	mov.n	a2, a10
  13:	0b3d      	mov.n	a3, a11
  15:	f01d      	retw.n

Disassembly of section .literal.math_probe_div32:

00000000 <.literal.math_probe_div32>:
   0:	000000        	ill
			0: R_XTENSA_32	__divsf3
	...

Disassembly of section .text.math_probe_div32:

00000000 <math_probe_div32>:
   0:	004136        	entry	a1, 32
   3:	03bd      	mov.n	a11, a3
   5:	02ad      	mov.n	a10, a2
   7:	ffff81        	l32r	a8, 4 <math_probe_div32+0x4> (8102ad03 <math_probe_div32+0x8102ad03>)
			7: R_XTENSA_SLOT0_OP	.literal.math_probe_div32
   a:	0008e0        	callx8	a8
   d:	0a2d      	mov.n	a2, a10
   f:	f01d      	retw.n

Disassembly of section .literal.math_probe_div64:

00000000 <.literal.math_probe_div64>:
   0:	000000        	ill
			0: R_XTENSA_32	__divdf3
	...

Disassembly of section .text.math_probe_div64:

00000000 <math_probe_div64>:
   0:	004136        	entry	a1, 32
   3:	05dd      	mov.n	a13, a5
   5:	04cd      	mov.n	a12, a4
   7:	03bd      	mov.n	a11, a3
   9:	02ad      	mov.n	a10, a2
   b:	ffff81        	l32r	a8, 8 <math_probe_div64+0x8> (8102ad03 <math_probe_div64+0x8102ad03>)
			b: R_XTENSA_SLOT0_OP	.literal.math_probe_div64
   e:	0008e0        	callx8	a8
  11:	0a2d      	mov.n	a2, a10
  13:	0b3d      	mov.n	a3, a11
  15:	f01d      	retw.n

Disassembly of section .text.math_probe_mul32:

00000000 <math_probe_mul32>:
   0:	004136        	entry	a1, 32
   3:	fa8350        	wfr	f8, a3
   6:	fa9250        	wfr	f9, a2
   9:	2a8980        	mul.s	f8, f9, f8
   c:	fa2840        	rfr	a2, f8
   f:	f01d      	retw.n

Disassembly of section .literal.math_probe_mul64:

00000000 <.literal.math_probe_mul64>:
   0:	000000        	ill
			0: R_XTENSA_32	__muldf3
	...

Disassembly of section .text.math_probe_mul64:

00000000 <math_probe_mul64>:
   0:	004136        	entry	a1, 32
   3:	05dd      	mov.n	a13, a5
   5:	04cd      	mov.n	a12, a4
   7:	03bd      	mov.n	a11, a3
   9:	02ad      	mov.n	a10, a2
   b:	ffff81        	l32r	a8, 8 <math_probe_mul64+0x8> (8102ad03 <math_probe_mul64+0x8102ad03>)
			b: R_XTENSA_SLOT0_OP	.literal.math_probe_mul64
   e:	0008e0        	callx8	a8
  11:	0a2d      	mov.n	a2, a10
  13:	0b3d      	mov.n	a3, a11
  15:	f01d      	retw.n

Disassembly of section .literal.math_probe_sin32:

00000000 <.literal.math_probe_sin32>:
   0:	000000        	ill
			0: R_XTENSA_32	sinf
	...

Disassembly of section .text.math_probe_sin32:

00000000 <math_probe_sin32>:
   0:	004136        	entry	a1, 32
   3:	02ad      	mov.n	a10, a2
   5:	ffff81        	l32r	a8, 4 <math_probe_sin32+0x4> (ffff8102 <math_probe_sin32+0xffff8102>)
			5: R_XTENSA_SLOT0_OP	.literal.math_probe_sin32
   8:	0008e0        	callx8	a8
   b:	0a2d      	mov.n	a2, a10
   d:	f01d      	retw.n

Disassembly of section .literal.math_probe_sin64:

00000000 <.literal.math_probe_sin64>:
   0:	000000        	ill
			0: R_XTENSA_32	sin
	...

Disassembly of section .text.math_probe_sin64:

00000000 <math_probe_sin64>:
   0:	004136        	entry	a1, 32
   3:	03bd      	mov.n	a11, a3
   5:	02ad      	mov.n	a10, a2
   7:	ffff81        	l32r	a8, 4 <math_probe_sin64+0x4> (8102ad03 <math_probe_sin64+0x8102ad03>)
			7: R_XTENSA_SLOT0_OP	.literal.math_probe_sin64
   a:	0008e0        	callx8	a8
   d:	0a2d      	mov.n	a2, a10
   f:	0b3d      	mov.n	a3, a11
  11:	f01d      	retw.n

Disassembly of section .literal.math_probe_sqrt32:

00000000 <.literal.math_probe_sqrt32>:
   0:	000000        	ill
			0: R_XTENSA_32	sqrtf
	...

Disassembly of section .text.math_probe_sqrt32:

00000000 <math_probe_sqrt32>:
   0:	004136        	entry	a1, 32
   3:	02ad      	mov.n	a10, a2
   5:	ffff81        	l32r	a8, 4 <math_probe_sqrt32+0x4> (ffff8102 <math_probe_sqrt32+0xffff8102>)
			5: R_XTENSA_SLOT0_OP	.literal.math_probe_sqrt32
   8:	0008e0        	callx8	a8
   b:	0a2d      	mov.n	a2, a10
   d:	f01d      	retw.n

Disassembly of section .literal.math_probe_sqrt64:

00000000 <.literal.math_probe_sqrt64>:
   0:	000000        	ill
			0: R_XTENSA_32	sqrt
	...

Disassembly of section .text.math_probe_sqrt64:

00000000 <math_probe_sqrt64>:
   0:	004136        	entry	a1, 32
   3:	03bd      	mov.n	a11, a3
   5:	02ad      	mov.n	a10, a2
   7:	ffff81        	l32r	a8, 4 <math_probe_sqrt64+0x4> (8102ad03 <math_probe_sqrt64+0x8102ad03>)
			7: R_XTENSA_SLOT0_OP	.literal.math_probe_sqrt64
   a:	0008e0        	callx8	a8
   d:	0a2d      	mov.n	a2, a10
   f:	0b3d      	mov.n	a3, a11
  11:	f01d      	retw.n
"""


class XtensaLiteralTests(unittest.TestCase):
    TARGET = 'xtensa-esp32s3-nuttx'
    MODES = {'f32': 'hardware', 'f64': 'software'}
    ENTRY = '0: R_XTENSA_32\tsqrtf'
    REFERENCE = 'R_XTENSA_SLOT0_OP\t.literal.math_probe_sqrt32'

    def check(self, text):
        MATH.check_instructions(text, self.TARGET, self.MODES)

    def reject(self, text):
        with self.assertRaisesRegex(AssertionError, 'sqrt32'):
            self.check(text)

    def test_captured_vendor_output_reaches_all_eight_indirect_helpers(self):
        self.check(XTENSA_RUST_PROBES)
        functions = MATH.bodies(XTENSA_RUST_PROBES)
        for name, symbol in [('sqrt32', 'sqrtf'), ('sqrt64', 'sqrt'),
                             ('sin32', 'sinf'), ('sin64', 'sin'),
                             ('add64', '__adddf3'), ('mul64', '__muldf3'),
                             ('div32', '__divsf3'), ('div64', '__divdf3')]:
            with self.subTest(probe=name):
                self.assertRegex(functions[name], rf'\b{symbol}\b')

    def test_division_wrong_width_helper_is_rejected(self):
        for width, expected, wrong in [(32, '__divsf3', '__divdf3'),
                                       (64, '__divdf3', '__divsf3')]:
            with self.subTest(width=width):
                text = XTENSA_RUST_PROBES.replace(
                    f'0: R_XTENSA_32\t{expected}', f'0: R_XTENSA_32\t{wrong}')
                with self.assertRaisesRegex(AssertionError, f'div{width}'):
                    self.check(text)

    def test_division_helper_at_unused_offset_is_not_evidence(self):
        for width, symbol in [(32, '__divsf3'), (64, '__divdf3')]:
            with self.subTest(width=width):
                text = XTENSA_RUST_PROBES.replace(
                    f'0: R_XTENSA_32\t{symbol}',
                    '0: R_XTENSA_32\t__muldf3\n   4:\t000000        \till\n'
                    f'\t\t\t4: R_XTENSA_32\t{symbol}')
                with self.assertRaisesRegex(AssertionError, f'div{width}'):
                    self.check(text)

    def test_division_without_literal_relocation_is_rejected(self):
        for width, symbol in [(32, '__divsf3'), (64, '__divdf3')]:
            with self.subTest(width=width):
                text = XTENSA_RUST_PROBES.replace(
                    f'0: R_XTENSA_32\t{symbol}', f'0: R_XTENSA_NONE\t{symbol}')
                with self.assertRaisesRegex(AssertionError, f'div{width}'):
                    self.check(text)

    def test_exact_nonzero_referenced_offset_is_followed(self):
        text = XTENSA_RUST_PROBES.replace(
            self.ENTRY, '0: R_XTENSA_32\tcosf\n   4:\t000000        \till\n'
                        '\t\t\t4: R_XTENSA_32\tsqrtf')
        text = text.replace(self.REFERENCE, self.REFERENCE + '+0x4')
        self.check(text)

    def test_expected_symbol_in_neighboring_pool_is_not_evidence(self):
        text = XTENSA_RUST_PROBES.replace(self.ENTRY, '0: R_XTENSA_32\tcosf')
        text = text.replace('0: R_XTENSA_32\tsqrt\n', '0: R_XTENSA_32\tsqrtf\n')
        self.reject(text)

    def test_expected_symbol_at_unused_offset_is_not_evidence(self):
        text = XTENSA_RUST_PROBES.replace(
            self.ENTRY, '0: R_XTENSA_32\tcosf\n   4:\t000000        \till\n'
                        '\t\t\t4: R_XTENSA_32\tsqrtf')
        self.reject(text)

    def test_wrong_referenced_offset_is_rejected(self):
        self.reject(XTENSA_RUST_PROBES.replace(self.REFERENCE, self.REFERENCE + '+0x4'))

    def test_wrong_referenced_section_is_rejected(self):
        self.reject(XTENSA_RUST_PROBES.replace(
            self.REFERENCE, 'R_XTENSA_SLOT0_OP\t.literal.math_probe_sqrt64'))

    def test_missing_literal_entry_relocation_is_rejected(self):
        self.reject(XTENSA_RUST_PROBES.replace(self.ENTRY, '0: R_XTENSA_NONE\tsqrtf'))

    def test_missing_function_literal_reference_is_rejected(self):
        self.reject(XTENSA_RUST_PROBES.replace(
            self.REFERENCE, 'R_XTENSA_NONE\t.literal.math_probe_sqrt32'))

    def test_wrong_referenced_math_symbol_is_rejected(self):
        self.reject(XTENSA_RUST_PROBES.replace(self.ENTRY, '0: R_XTENSA_32\tcosf'))

    def test_expected_symbol_in_trailing_section_header_is_not_evidence(self):
        text = XTENSA_RUST_PROBES.replace(self.ENTRY, '0: R_XTENSA_32\tcosf')
        # A following section name is not an instruction or a referenced entry.
        text = text.replace('.literal.math_probe_sqrt64', '.literal.sqrtf')
        self.reject(text)



# Captured from a Rust 1.100 AArch64 Mach-O object using LLVM's explicit
# --disassemble-symbols selection. This retains the exported probe name even
# when a local ltmp0 label shares its address.
MACHO_RUST_PROBES = r"""math-probes.o:	file format mach-o arm64

Disassembly of section __TEXT,__text:

0000000000000000 <_math_probe_add32>:
       0: 1e212800     	fadd	s0, s0, s1
       4: d65f03c0     	ret

0000000000000008 <_math_probe_add64>:
       8: 1e612800     	fadd	d0, d0, d1
       c: d65f03c0     	ret

0000000000000010 <_math_probe_div32>:
      10: 1e211800     	fdiv	s0, s0, s1
      14: d65f03c0     	ret

0000000000000018 <_math_probe_div64>:
      18: 1e611800     	fdiv	d0, d0, d1
      1c: d65f03c0     	ret

0000000000000020 <_math_probe_mul32>:
      20: 1e210800     	fmul	s0, s0, s1
      24: d65f03c0     	ret

0000000000000028 <_math_probe_mul64>:
      28: 1e610800     	fmul	d0, d0, d1
      2c: d65f03c0     	ret

0000000000000030 <_math_probe_sin32>:
      30: 14000000     	b	0x30 <_math_probe_sin32>
		0000000000000030:  ARM64_RELOC_BRANCH26	_sinf

0000000000000034 <_math_probe_sin64>:
      34: 14000000     	b	0x34 <_math_probe_sin64>
		0000000000000034:  ARM64_RELOC_BRANCH26	_sin

0000000000000038 <_math_probe_sqrt32>:
      38: 1e21c000     	fsqrt	s0, s0
      3c: d65f03c0     	ret

0000000000000040 <_math_probe_sqrt64>:
      40: 1e61c000     	fsqrt	d0, d0
      44: d65f03c0     	ret"""


class MachOProbeTests(unittest.TestCase):
    TARGET = 'aarch64-nuttx-sim-darwin'
    MODES = {'f32': 'hardware', 'f64': 'hardware'}

    def test_explicitly_selected_exported_probes_use_native_instructions(self):
        MATH.check_instructions(MACHO_RUST_PROBES, self.TARGET, self.MODES)

    def test_unnamed_local_alias_does_not_establish_the_exported_probe(self):
        text = MACHO_RUST_PROBES.replace('<_math_probe_add32>:', '<ltmp0>:')
        with self.assertRaisesRegex(AssertionError, 'missing compiled add32 probe'):
            MATH.check_instructions(text, self.TARGET, self.MODES)

    def test_named_probe_still_requires_its_own_hardware_instruction(self):
        text = MACHO_RUST_PROBES.replace('fadd\ts0, s0, s1', 'add\tw0, w0, w1')
        with self.assertRaisesRegex(AssertionError, 'add32: required hardware instruction missing'):
            MATH.check_instructions(text, self.TARGET, self.MODES)


class SimulatorImportTests(unittest.TestCase):
    def test_math_imports_name_platform_library(self):
        names = ['_sin', '_sinf', '_hypotf', '_hypotl', '___sincosf_stret']
        text = '\n'.join(f'                 (undefined) external {name} (from libSystem)'
                         for name in names)
        self.assertEqual(MATH.sim_math_imports(text), {name: 'libSystem' for name in names})

    def test_strong_hypot_override_is_rejected(self):
        text = '0000000000000100 (__TEXT,__text) external _hypotf'
        with self.assertRaisesRegex(AssertionError, '_hypotf does not import platform libSystem'):
            MATH.sim_math_imports(text)

    def test_unrelated_dynamic_library_cannot_supply_math(self):
        text = '                 (undefined) external _hypotf (from fallbackMath)'
        with self.assertRaisesRegex(AssertionError, '_hypotf does not import platform libSystem'):
            MATH.sim_math_imports(text)

    def test_dynamic_lookup_without_platform_owner_is_rejected(self):
        text = '                 (undefined) external _sqrtf (dynamically looked up)'
        with self.assertRaisesRegex(AssertionError, '_sqrtf does not import platform libSystem'):
            MATH.sim_math_imports(text)

    def test_unrelated_application_symbol_is_not_a_math_override(self):
        text = '0000000000000100 (__TEXT,__text) external _application_main'
        self.assertEqual(MATH.sim_math_imports(text), {})


class SquareRootPathTests(unittest.TestCase):
    def test_direct_hardware_instruction_in_selected_routine(self):
        library = Path('/selected/libm.a')
        for target, width, instruction in [
                ('thumbv8m.main-nuttx-eabihf', 32, 'vsqrt.f32 s0, s0'),
                ('xtensa-esp32s3-nuttx', 32, 'sqrt0.s f0, f1'),
                ('aarch64-nuttx-sim-darwin', 64, 'fsqrt d0, d0')]:
            with self.subTest(target=target):
                symbol = 'sqrtf' if width == 32 else 'sqrt'
                providers = {symbol: (library, instruction)}
                self.assertEqual(MATH.check_sqrt_path(providers.__getitem__, target, width),
                                 {symbol: str(library)})

    def test_selected_runtime_helper_is_followed(self):
        providers = {
            'sqrtf': (Path('/selected/libm.a'), '0: R_XTENSA_SLOT0_OP __ieee754_sqrtf'),
            '__ieee754_sqrtf': (Path('/selected/libgcc.a'), '0: sqrt0.s f0, f1'),
        }
        self.assertEqual(MATH.check_sqrt_path(providers.__getitem__, 'xtensa-esp32s3-nuttx', 32),
                         {symbol: str(value[0]) for symbol, value in providers.items()})

    def test_cycle_without_hardware_is_rejected(self):
        providers = {
            'sqrtf': (Path('/selected/libm.a'), '0: R_ARM_THM_CALL __ieee754_sqrtf'),
            '__ieee754_sqrtf': (Path('/selected/libm.a'), '0: R_ARM_THM_CALL sqrtf'),
        }
        visited = []

        def disassemble(symbol):
            visited.append(symbol)
            return providers[symbol]

        with self.assertRaisesRegex(AssertionError, 'lacks hardware square root'):
            MATH.check_sqrt_path(disassemble, 'thumbv8m.main-nuttx-eabihf', 32)
        self.assertEqual(visited, ['sqrtf', '__ieee754_sqrtf'])

    def test_missing_root_or_helper_provider_is_rejected(self):
        for providers in ({}, {
                'sqrtf': (Path('/selected/libm.a'), '0: R_ARM_THM_CALL __ieee754_sqrtf')}):
            with self.subTest(providers=sorted(providers)):
                with self.assertRaisesRegex(AssertionError, 'no selected toolchain square-root provider'):
                    MATH.check_sqrt_path(lambda name: providers.get(name, (None, '')),
                                         'thumbv8m.main-nuttx-eabihf', 32)

    def test_selected_provider_with_only_software_is_rejected(self):
        with self.assertRaisesRegex(AssertionError, 'lacks hardware square root'):
            MATH.check_sqrt_path(lambda _: (Path('/selected/libm.a'), '0: integer bit operations'),
                                 'thumbv8m.main-nuttx-eabihf', 32)

    def test_unrelated_hardware_routine_cannot_satisfy_square_root(self):
        providers = {
            'sqrtf': (Path('/selected/libm.a'), '0: R_ARM_THM_CALL unrelated'),
            'unrelated': (Path('/selected/libm.a'), '0: vsqrt.f32 s0, s0'),
        }
        with self.assertRaisesRegex(AssertionError, 'lacks hardware square root'):
            MATH.check_sqrt_path(providers.__getitem__, 'thumbv8m.main-nuttx-eabihf', 32)


class RuntimeSymbolTests(unittest.TestCase):
    def test_arithmetic_conversions_and_comparisons_are_in_scope(self):
        names = ['__divsf3', '__divdf3', '__adddf3', '__ieee754_sqrtf',
                 '__fixdfsi', '__fixunssfdi', '__floatdisf', '__floatundidf',
                 '__extendsfdf2', '__truncdfsf2', '__lesf2', '__unorddf2',
                 '__aeabi_fdiv', '__aeabi_d2iz', '__aeabi_ui2f', '__aeabi_cdcmpeq']
        text = '\n'.join(f'{index + 16:08x} T {name}' for index, name in enumerate(names))
        expected = {name: ('T', index + 16) for index, name in enumerate(names)}
        self.assertEqual(MATH.runtime_symbols(text), expected)

    def test_weak_and_absolute_runtime_definitions_keep_address_and_kind(self):
        text = '00000100 W __divsf3\n40002204 A __divdf3\n'
        self.assertEqual(MATH.runtime_symbols(text), {
            '__divsf3': ('W', 0x100), '__divdf3': ('A', 0x40002204)})

    def test_unrelated_integer_local_and_undefined_symbols_are_out_of_scope(self):
        text = ('00000100 T __divsi3\n00000110 T __muldi3\n'
                '00000120 t __divsf3\n         U __divdf3\n'
                '00000130 T application_divsf3\n00000140 T __divsf3_extra\n'
                '00000150 T memcpy\n')
        self.assertEqual(MATH.runtime_symbols(text), {})


class RuntimeProviderTests(unittest.TestCase):
    def setUp(self):
        self.archive = Path('/selected/toolchain/libgcc.a')
        self.directory = Path('/firmware/nuttx')
        self.available = {'__divsf3', '__divdf3', '__fixdfsi', '__lesf2'}
        self.aggregate = '/firmware/nuttx/staging/libapps.a(nxrs_app_1.o)'

    def link_map(self, providers):
        return ('Cross Reference Table\n\nSymbol  File\n' +
                '\n'.join(f'{name}  {provider}' for name, provider in providers.items()) + '\n')

    def check(self, symbols, providers, partial=None, matches=None, rom=None):
        return MATH.check_runtime_providers(
            symbols, self.available, self.link_map(providers), self.archive,
            self.directory, partial or {}, matches or (lambda _: False), rom or {})

    def test_selected_runtime_archive_supplies_retained_helper(self):
        provider = str(self.archive) + '(_divsf3.o)'
        for kind in ('T', 'W'):
            with self.subTest(kind=kind):
                result = self.check({'__divsf3': (kind, 0x100)}, {'__divsf3': provider})
                self.assertEqual(result['__divsf3']['kind'], 'archive')

    def test_native_backed_measured_rust_input_is_accepted(self):
        native = str(self.archive) + '(_divsf3.o)'
        result = self.check({'__divsf3': ('T', 0x100)}, {'__divsf3': self.aggregate},
                            partial={'__divsf3': native},
                            matches=lambda owner: owner == self.aggregate)
        self.assertEqual(result['__divsf3']['kind'], 'rust-input')

    def test_ceil_from_measured_input_requires_selected_libm_proof(self):
        self.archive = Path('/selected/toolchain/libm.a')
        self.available = {'ceil'}
        native = str(self.archive) + '(s_ceil.o)'
        result = self.check({'ceil': ('T', 0x100)}, {'ceil': self.aggregate},
                            partial={'ceil': native},
                            matches=lambda owner: owner == self.aggregate)
        self.assertEqual(result['ceil']['kind'], 'rust-input')
        self.assertEqual(result['ceil']['runtime_provider'], native)

    def test_generic_ceil_is_rejected_even_in_measured_input(self):
        self.archive = Path('/selected/toolchain/libm.a')
        self.available = {'ceil'}
        for provider in (self.aggregate, '/rust/libcompiler_builtins.rlib(ceil.o)'):
            with self.subTest(provider=provider):
                with self.assertRaisesRegex(AssertionError, 'ceil'):
                    self.check({'ceil': ('W', 0x100)}, {'ceil': provider},
                               matches=lambda owner: owner == self.aggregate)

    def test_generic_weak_compiler_builtin_cannot_replace_platform_runtime(self):
        provider = '/rust/libcompiler_builtins.rlib(divsf3.o)'
        with self.assertRaisesRegex(AssertionError, '__divsf3'):
            self.check({'__divsf3': ('W', 0x100)}, {'__divsf3': provider})

    def test_same_archive_name_from_another_toolchain_is_rejected(self):
        with self.assertRaisesRegex(AssertionError, '__divsf3'):
            self.check({'__divsf3': ('T', 0x100)},
                       {'__divsf3': '/other/toolchain/libgcc.a(_divsf3.o)'})

    def test_unmeasured_aggregate_is_rejected_even_with_native_partial_provider(self):
        with self.assertRaisesRegex(AssertionError, '__divsf3'):
            self.check({'__divsf3': ('T', 0x100)}, {'__divsf3': self.aggregate},
                       partial={'__divsf3': str(self.archive) + '(_divsf3.o)'},
                       matches=lambda _: False)

    def test_measured_aggregate_without_native_partial_provider_is_rejected(self):
        with self.assertRaisesRegex(AssertionError, '__divsf3'):
            self.check({'__divsf3': ('T', 0x100)}, {'__divsf3': self.aggregate},
                       matches=lambda owner: owner == self.aggregate)

    def test_exact_declared_rom_address_is_accepted(self):
        result = self.check({'__divdf3': ('A', 0x40002204)}, {},
                            rom={'__divdf3': 0x40002204})
        self.assertEqual(result['__divdf3']['kind'], 'rom')

    def test_wrong_or_unlisted_rom_address_is_rejected(self):
        for rom in ({}, {'__divdf3': 0x40002208}, {'__divsf3': 0x40002204}):
            with self.subTest(rom=rom):
                with self.assertRaisesRegex(AssertionError, '__divdf3'):
                    self.check({'__divdf3': ('A', 0x40002204)}, {}, rom=rom)

    def test_text_symbol_cannot_claim_absolute_rom_ownership(self):
        with self.assertRaisesRegex(AssertionError, '__divdf3'):
            self.check({'__divdf3': ('T', 0x40002204)}, {},
                       rom={'__divdf3': 0x40002204})

    def test_retained_conversion_and_comparison_require_provider_evidence(self):
        symbols = {'__fixdfsi': ('T', 0x100), '__lesf2': ('W', 0x200)}
        providers = {name: str(self.archive) + f'({name}.o)' for name in symbols}
        self.assertEqual(set(self.check(symbols, providers)), set(symbols))
        for symbol in symbols:
            with self.subTest(symbol=symbol):
                unproved = dict(providers)
                unproved[symbol] = '/rust/libcompiler_builtins.rlib(generic.o)'
                with self.assertRaisesRegex(AssertionError, symbol):
                    self.check(symbols, unproved)

    def test_retained_helper_missing_from_selected_runtime_is_rejected(self):
        with self.assertRaisesRegex(AssertionError, '__floatunsidf'):
            self.check({'__floatunsidf': ('T', 0x100)},
                       {'__floatunsidf': str(self.archive) + '(missing.o)'})


class StaleInputTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix='nxrs-math-inputs-')
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name)
        self.target = 'thumbv8m.main-nuttx-eabihf'
        config = self.work / 'resolved.config'
        config.write_text('CONFIG_LIBM_TOOLCHAIN=y\nCONFIG_ARCH_FPU=y\n')
        self.header = self.work / 'nuttx/include/nuttx/config.h'
        self.header.parent.mkdir(parents=True)
        self.header.write_text('#define CONFIG_ARCH_FPU 1\n')
        self.context = {'target': self.target, 'effective_config_sha256': MATH.digest(config),
                        'config_sha256': MATH.digest(self.header)}
        self.abi = {'target': self.target, 'config_sha256': MATH.digest(config),
                    'config_header_sha256': MATH.digest(self.header)}
        self.selection = {'math': {'requirements': {
            'library': 'toolchain', 'f32': 'hardware', 'f64': 'software'}}}
        self.report = self.work / 'math-report.json'
        self.report.write_text('{"prior_success": true}\n')

    def save(self):
        for name, value in [('native-context.json', self.context),
                            ('abi-report.json', self.abi),
                            ('provider-selection.json', self.selection)]:
            (self.work / name).write_text(json.dumps(value))

    def test_stale_abi_target_rejects_and_removes_previous_success(self):
        self.abi['target'] = 'thumbv8m.main-nuttx-eabi'
        self.save()
        with self.assertRaisesRegex(AssertionError, 'target mismatch'):
            MATH.run(self.work, self.target, None)
        self.assertFalse(self.report.exists())

    def test_changed_effective_config_rejects_and_removes_previous_success(self):
        self.save()
        (self.work / 'resolved.config').write_text('CONFIG_LIBM_TOOLCHAIN=y\n')
        with self.assertRaisesRegex(AssertionError, 'stale math configuration'):
            MATH.run(self.work, self.target, None)
        self.assertFalse(self.report.exists())

    def test_changed_native_header_is_rejected(self):
        self.save()
        self.header.write_text('/* stale configuration */\n')
        with self.assertRaisesRegex(AssertionError, 'stale native configuration header'):
            MATH.run(self.work, self.target, None)
        self.assertFalse(self.report.exists())

    def test_missing_finalized_target_specification_is_rejected(self):
        self.abi['target_spec_sha256'] = 'expected-target-specification'
        self.save()
        with self.assertRaisesRegex(AssertionError, 'missing finalized target specification'):
            MATH.run(self.work, self.target, None)

    def test_changed_target_specification_is_rejected(self):
        self.target = 'xtensa-esp32s3-nuttx'
        self.context['target'] = self.abi['target'] = self.target
        spec = self.work / (self.target + '.json')
        spec.write_text('{"features":"+fp"}\n')
        self.abi['target_spec_sha256'] = MATH.digest(spec)
        self.save()
        spec.write_text('{"features":"-fp"}\n')
        with self.assertRaisesRegex(AssertionError, 'target specification changed after ABI check'):
            MATH.run(self.work, self.target, spec)
        self.assertFalse(self.report.exists())

    def test_unmeasured_target_specification_path_is_rejected(self):
        spec = self.work / 'unmeasured.json'
        spec.write_text('{}\n')
        self.abi['target_spec_sha256'] = MATH.digest(spec)
        self.save()
        with self.assertRaisesRegex(AssertionError, 'wrong target-spec path'):
            MATH.run(self.work, self.target, spec)


@unittest.skipUnless(sys.platform.startswith('linux'), 'GNU ELF linker qualification')
class ProviderLinkTests(unittest.TestCase):
    def setUp(self):
        for name in ('cc', 'ar', 'nm'):
            self.assertIsNotNone(shutil.which(name), f'{name} is required for native link tests')
        temporary = tempfile.TemporaryDirectory(prefix='nxrs-math-')
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name)
        self.expected = self.archive('selected', 1)
        self.caller = self.work / 'caller.c'
        self.caller.write_text('extern double fixture_sin(double);\n'
                               'int main(void) { volatile double x = 1; '
                               'return fixture_sin(x) > 0; }\n')

    def command(self, *arguments):
        return subprocess.check_output(arguments, cwd=self.work, text=True,
                                       stderr=subprocess.STDOUT, timeout=30)

    def archive(self, directory, constant):
        path = self.work / directory
        path.mkdir()
        source = path / 'provider.c'
        source.write_text('double fixture_sin(double x) { return x + '
                          + str(constant) + '; }\n')
        obj = path / 'provider.o'
        self.command('cc', '-O0', '-c', str(source), '-o', str(obj))
        archive = path / 'libm.a'
        self.command('ar', 'rcs', str(archive), str(obj))
        return archive.resolve()

    def link(self, *inputs):
        executable = self.work / 'firmware'
        link_map = self.work / 'firmware.map'
        self.command('cc', '-O0', str(self.caller), *map(str, inputs),
                     '-Wl,--cref,-Map=' + str(link_map), '-o', str(executable))
        symbols = MATH.defined(self.command('nm', '-g', '--defined-only', str(executable)))
        archive_symbols = MATH.defined(self.command('nm', '-g', '--defined-only', str(self.expected)))
        return symbols, archive_symbols, link_map.read_text()

    def check(self, linked):
        return MATH.check_providers(*linked, self.expected, self.work)

    def test_real_archive_definition_is_accepted(self):
        linked = self.link(self.expected)
        self.assertIn('fixture_sin', linked[0] & linked[1])
        self.assertIn('fixture_sin', self.check(linked))

    def test_relative_archive_path_resolves_to_selected_file(self):
        self.assertIn('fixture_sin', self.check(self.link(self.expected.relative_to(self.work))))

    def test_same_basename_from_another_archive_is_rejected(self):
        wrong = self.archive('other', 2)
        with self.assertRaisesRegex(AssertionError, 'fixture_sin used'):
            self.check(self.link(wrong))

    def test_same_bytes_copied_to_an_unselected_path_are_rejected(self):
        copy = self.work / 'copy' / 'libm.a'
        copy.parent.mkdir()
        shutil.copyfile(self.expected, copy)
        with self.assertRaisesRegex(AssertionError, 'fixture_sin used'):
            self.check(self.link(copy))

    def test_strong_object_override_is_rejected(self):
        override = self.work / 'override.c'
        override.write_text('double fixture_sin(double x) { return x - 1; }\n')
        obj = self.work / 'override.o'
        self.command('cc', '-O0', '-c', str(override), '-o', str(obj))
        with self.assertRaisesRegex(AssertionError, 'fixture_sin used'):
            self.check(self.link(obj, self.expected))

    def test_missing_cross_reference_table_is_rejected(self):
        symbols, archive_symbols, link_map = self.link(self.expected)
        without_table = link_map.split('Cross Reference Table', 1)[0]
        with self.assertRaisesRegex(AssertionError, 'no cross-reference table'):
            self.check((symbols, archive_symbols, without_table))

    def test_missing_defining_provider_is_rejected(self):
        symbols, archive_symbols, link_map = self.link(self.expected)
        filtered = '\n'.join(line for line in link_map.splitlines()
                             if not line.startswith('fixture_sin '))
        with self.assertRaisesRegex(AssertionError, 'no defining library recorded'):
            self.check((symbols, archive_symbols, filtered))

    def test_unused_archive_does_not_claim_retained_math(self):
        self.caller.write_text('int main(void) { return 0; }\n')
        self.assertEqual(self.check(self.link(self.expected)), {})


if __name__ == '__main__':
    unittest.main()
