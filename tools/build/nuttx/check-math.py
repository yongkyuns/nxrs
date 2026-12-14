#!/usr/bin/env python3
"""Verify emitted target math, float ABI, and the actual linked C provider."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

if not __debug__:
    raise SystemExit('Python optimization disables required math checks')


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def output(command, cwd=None):
    return subprocess.check_output(command, cwd=cwd, text=True)


def bodies(text):
    blocks = dict(re.findall(r'^[0-9a-f]+ <([^>\n]+)>:\n(.*?)(?=^[0-9a-f]+ <|^Disassembly of section |\Z)', text, re.M | re.S))
    functions = {}
    for symbol, body in blocks.items():
        probe = re.fullmatch(r'_?math_probe_(\w+)', symbol)
        if probe is None:
            continue
        # Xtensa LLVM loads long-call addresses from a literal pool. Follow
        # only this function's section+offset relocation, never unrelated pools.
        for section, offset in re.findall(r'\bR_XTENSA_SLOT0_OP\s+(\.literal(?:\.[\w.$]+)?)(?:\+0x([0-9a-f]+))?(?=\s|$)', body):
            literals = {int(address, 16): name for address, name in
                        re.findall(r'^\s*([0-9a-f]+):\s+R_XTENSA_32\s+([A-Za-z_][A-Za-z0-9_]*)(?=\s|$)', blocks.get(section, ''), re.M)}
            if name := literals.get(int(offset or '0', 16)):
                body += f'\nresolved literal {section}+0x{offset or "0"}: {name}\n'
        functions[probe[1]] = body
    return functions


def sqrt_instruction(target, width):
    return rf'\bvsqrt\.f{width}\b' if target.startswith('thumb') else rf'\bfsqrt\s+{"s" if width == 32 else "d"}\d'


def check_instructions(text, target, modes, strict_sqrt=True):
    functions = bodies(text)
    arm, xtensa = target.startswith('thumb'), target.startswith('xtensa')
    for width in (32, 64):
        hardware = modes[f'f{width}'] == 'hardware'
        for operation in ('add', 'mul', 'div'):
            name = f'{operation}{width}'
            body = functions.get(name, '')
            assert body, f'missing compiled {name} probe'
            instruction = (rf'\bv{operation}\.f{width}\b' if arm else
                           rf'\b{operation}\.s\b' if xtensa and width == 32 else
                           rf'\bf{operation}\s+{"s" if width == 32 else "d"}\d')
            if hardware and xtensa and operation == 'div':
                assert re.search(r'\b__divsf3\b', body), f'{name}: platform division helper missing\n{body}'
            elif hardware:
                assert re.search(instruction, body), f'{name}: required hardware instruction missing\n{body}'
            else:
                helper = rf'__(?:aeabi_{"f" if width == 32 else "d"}{operation}|{operation}{"sf" if width == 32 else "df"}3)\b'
                assert re.search(helper, body), f'{name}: explicit software helper missing\n{body}'
        body = functions.get(f'sqrt{width}', '')
        if hardware and not xtensa:
            direct = re.search(sqrt_instruction(target, width), body)
            platform = re.search(rf'\b_?{"sqrtf" if width == 32 else "sqrt"}\b', body)
            assert direct or (not strict_sqrt and platform), f'sqrt{width}: required hardware square root missing\n{body}'
        elif hardware and xtensa:
            assert re.search(r'\bsqrt0\.s\b|\bsqrtf\b', body), f'sqrt{width}: platform square-root path missing\n{body}'
        else:
            assert re.search(rf'\b_?{"sqrtf" if width == 32 else "sqrt"}\b', body), f'sqrt{width}: platform square-root routine missing\n{body}'
    for width, symbol in [(32, 'sinf'), (64, 'sin')]:
        body = functions.get(f'sin{width}', '')
        assert re.search(rf'\b_?{symbol}\b', body), f'sin{width} did not use the platform C math symbol\n{body}'


def cross_references(text):
    assert 'Cross Reference Table' in text, 'native link map has no cross-reference table'
    result = {}
    for line in text.split('Cross Reference Table', 1)[1].splitlines():
        if line and not line[0].isspace():
            fields = line.split(None, 1)
            if len(fields) == 2 and fields[0] != 'Symbol':
                result[fields[0]] = fields[1].strip()
    return result


def defined(text):
    return {fields[-1] for line in text.splitlines()
            if len(fields := line.split()) >= 3 and fields[-2] in ('T', 'W')}


def runtime_symbols(text):
    pattern = re.compile(Path(__file__).with_name('float-runtime-symbols.txt').read_text().strip())
    return {fields[-1]: (fields[-2], int(fields[-3], 16)) for line in text.splitlines()
            if len(fields := line.split()) >= 3 and fields[-2] in ('T', 'W', 'A')
            and pattern.fullmatch(fields[-1])}


def check_runtime_providers(symbols, archive_symbols, map_text, archive, directory,
                            partial_providers, aggregate_matches, rom_symbols):
    references = cross_references(map_text)
    providers = {}
    for symbol, (kind, address) in sorted(symbols.items()):
        if kind == 'A':
            assert rom_symbols.get(symbol) == address, f'{symbol}: unqualified ROM runtime address {address:#x}'
            providers[symbol] = {'kind': 'rom', 'address': hex(address)}
            continue
        assert symbol in archive_symbols, f'{symbol}: no selected platform runtime; generic fallback is not admitted'
        provider = references.get(symbol)
        assert provider, f'no defining library recorded for {symbol}'
        owner = provider.split('(', 1)[0]
        if '(' in provider and (directory / owner).resolve() == archive:
            providers[symbol] = {'kind': 'archive', 'provider': provider}
        else:
            assert symbol in partial_providers and aggregate_matches(provider), f'{symbol}: unqualified floating runtime provider {provider}'
            providers[symbol] = {'kind': 'rust-input', 'provider': provider,
                                 'runtime_provider': partial_providers[symbol]}
    return providers


def sim_math_imports(text):
    names = ('acos acosh asin asinh atan atan2 atanh cbrt ceil copysign cos cosh '
             'erf erfc exp exp2 expm1 fabs fdim floor fma fmax fmin fmod hypot '
             'ilogb ldexp lgamma llrint llround log log10 log1p log2 logb lrint '
             'lround modf nan nearbyint nextafter nexttoward pow remainder remquo '
             'rint round scalbln scalbn sin sincos sinh sqrt tan tanh tgamma trunc').split()
    pattern = re.compile(r'\s(_+(?:' + '|'.join(names) + r')[fl]?(?:_stret)?)(?:\s|$)')
    imports = {}
    for line in text.splitlines():
        if match := pattern.search(line):
            assert '(undefined)' in line and '(from libSystem)' in line, f'{match[1]} does not import platform libSystem math'
            imports[match[1]] = 'libSystem'
    return imports


def check_providers(symbols, archive_symbols, map_text, archive, directory):
    references = cross_references(map_text)
    providers = {}
    for symbol in sorted(symbols & archive_symbols):
        provider = references.get(symbol)
        assert provider, f'no defining library recorded for {symbol}'
        owner = provider.split('(', 1)[0]
        assert '(' in provider and (directory / owner).resolve() == archive, f'{symbol} used {provider}, expected {archive}'
        providers[symbol] = provider
    return providers


def check_sqrt_path(disassemble, target, width):
    """Follow only named square-root helpers; unrelated instructions cannot pass."""
    pending = ['sqrtf' if width == 32 else 'sqrt']
    visited = {}
    instruction = r'\bsqrt0\.s\b' if target.startswith('xtensa') else sqrt_instruction(target, width)
    while pending:
        symbol = pending.pop()
        if symbol in visited:
            continue
        archive, code = disassemble(symbol)
        assert archive is not None, f'{symbol}: no selected toolchain square-root provider'
        visited[symbol] = str(archive)
        if re.search(instruction, code):
            return visited
        pending.extend(reference for reference in
                       re.findall(r'\bR_[A-Z0-9_]+\s+([A-Za-z_][A-Za-z0-9_]*)', code)
                       if 'sqrt' in reference and reference not in visited)
    raise AssertionError(f'sqrt{width}: selected platform routine lacks hardware square root')


def run(out, target, target_spec):
    out = out.resolve()
    report_path = out / 'math-report.json'
    report_path.unlink(missing_ok=True)
    context = json.loads((out / 'native-context.json').read_text())
    abi = json.loads((out / 'abi-report.json').read_text())
    selection = json.loads((out / 'provider-selection.json').read_text())
    modes = selection['math']['requirements']
    assert context['target'] == target == abi['target'], 'math/ABI target mismatch'
    assert context['effective_config_sha256'] == digest(out / 'resolved.config') == abi['config_sha256'], 'stale math configuration'
    assert context['config_sha256'] == digest(out / 'nuttx/include/nuttx/config.h') == abi['config_header_sha256'], 'stale native configuration header'
    if target_spec is None:
        assert 'target_spec_sha256' not in abi, 'missing finalized target specification'
    else:
        assert target_spec.resolve() == out / (target + '.json'), 'wrong target-spec path'
        assert digest(target_spec) == abi['target_spec_sha256'], 'target specification changed after ABI check'
    assert modes['library'] == 'toolchain', 'platform math library was not selected'
    config = (out / 'resolved.config').read_text()
    assert 'CONFIG_LIBM_TOOLCHAIN=y' in config.splitlines(), 'effective math provider is not toolchain libm'
    metadata = abi['rust_metadata']
    for item in metadata:
        assert digest(item['path']) == item['sha256'], 'target metadata changed after ABI check'
    externs = []
    for name in ('std', 'core', 'compiler_builtins'):
        matches = [item for item in metadata if item['crate'] == name]
        assert len(matches) == 1, f'no unique target {name} metadata'
        externs.extend(['--extern', name + '=' + matches[0]['path']])
    directories = sorted({str(Path(item['path']).parent) for item in metadata})
    rust, native = ['#![feature(rustc_private)]', '#![allow(unused_variables)]'], ['#include <math.h>']
    for width, c_type in [(32, 'float'), (64, 'double')]:
        for operation, expression in [('add', 'a + b'), ('mul', 'a * b'), ('div', 'a / b'), ('sqrt', 'a.sqrt()'), ('sin', 'a.sin()')]:
            name = f'math_probe_{operation}{width}'
            rust.append(f'#[no_mangle] pub extern "C" fn {name}(a: f{width}, b: f{width}) -> f{width} {{ {expression} }}')
            c_expression = expression.replace('a.sqrt()', 'sqrtf(a)' if width == 32 else 'sqrt(a)').replace('a.sin()', 'sinf(a)' if width == 32 else 'sin(a)')
            native.append(f'{c_type} {name}({c_type} a, {c_type} b);\n{c_type} {name}({c_type} a, {c_type} b) {{ (void)b; return {c_expression}; }}')
    (out / 'math-rust.rs').write_text('\n'.join(rust))
    (out / 'math-native.c').write_text('\n'.join(native))
    rustc = str(Path(os.environ['RUSTC']).resolve())
    rust_command = [rustc, '--edition=2021', '-Zunstable-options', '--target', str(target_spec or target),
                    '--crate-type=lib', '--emit=obj', '-Copt-level=2', '-Cpanic=abort', *externs,
                    *['-Ldependency=' + path for path in directories], str(out / 'math-rust.rs'), '-o', str(out / 'math-rust.o')]
    native_command = [*context['cc'], *context['cflags'], '-c', str(out / 'math-native.c'), '-o', str(out / 'math-native.o')]
    subprocess.run(rust_command, check=True)
    subprocess.run(native_command, cwd=context['directory'], check=True)
    sim = target == 'aarch64-nuttx-sim-darwin'
    prefix = 'arm-none-eabi-' if target.startswith('thumb') else 'xtensa-esp32s3-elf-'
    disassemble = ['xcrun', 'llvm-objdump', '-dr'] if sim else [prefix + 'objdump', '-dr']
    probe_names = [f'_math_probe_{operation}{width}' for width in (32, 64)
                   for operation in ('add', 'mul', 'div', 'sqrt', 'sin')]
    inputs = {name: digest(out / name) for name in ('resolved.config', 'native-context.json', 'abi-report.json', 'provider-selection.json', 'nuttx/include/nuttx/config.h')}
    if target_spec is not None:
        inputs[target_spec.name] = digest(target_spec)
    for role in ('rust', 'native'):
        obj = out / f'math-{role}.o'
        # Mach-O's first function can share its address with a local ltmp label.
        # Ask LLVM for exact exported names, never infer aliases by position.
        names = ['--disassemble-symbols=' + ','.join(probe_names)] if sim else []
        code = output([*disassemble, *names, str(obj)])
        (out / f'math-{role}.txt').write_text(code)
        check_instructions(code, target, modes, strict_sqrt=role == 'rust')
        inputs[obj.name] = digest(obj)
        if target.endswith('eabihf'):
            attributes = output([prefix + 'readelf', '-A', str(obj)])
            assert 'Tag_ABI_VFP_args: VFP registers' in attributes, f'{role} uses the wrong floating-point calling convention'
    protected = 'CONFIG_BUILD_PROTECTED=y' in config.splitlines()
    images = [('nuttx', 'nuttx.map')]
    if protected:
        images.append(('nuttx_user.elf', 'User.map'))
    for name, _ in images:
        inputs['nuttx/' + name] = digest(out / 'nuttx' / name)
    elf = out / 'nuttx/nuttx'
    report = {'schema': 1, 'target': target, 'requirements': modes, 'inputs': inputs,
              'compiler': {'path': rustc, 'sha256': digest(rustc)},
              'commands': [rust_command, native_command],
              'scope': 'add/mul/div arithmetic, sqrt/sin paths, float ABI, FPU context and retained math providers in all linked images; no cycle-time or numerical accuracy claim'}
    if sim:
        libraries = output(['otool', '-L', str(elf)])
        assert '/usr/lib/libSystem.B.dylib' in libraries, 'simulator does not link platform libSystem'
        symbols = output(['nm', '-m', '-g', str(elf)])
        report['provider'] = {'libraries': libraries, 'symbols': sim_math_imports(symbols)}
    else:
        compiler = [*context['cc'], *context['cflags']]
        archive = (Path(context['directory']) / output([*compiler, '-print-file-name=libm.a'], cwd=context['directory']).strip()).resolve()
        assert archive.is_file(), 'selected compiler has no target libm.a'
        archive_symbols = defined(output([prefix + 'nm', '-g', '--defined-only', str(archive)]))
        assert {'sinf', 'sin', 'sqrtf', 'sqrt'} <= archive_symbols, 'toolchain math archive lacks required routines'
        runtime = (Path(context['directory']) / output([*compiler, '-print-libgcc-file-name'], cwd=context['directory']).strip()).resolve()
        assert runtime.is_file(), 'selected compiler has no runtime archive'
        runtime_nm = output([prefix + 'nm', '-g', '--defined-only', str(runtime)])
        runtime_exports = defined(runtime_nm)
        # Match libm-first native group ownership, including internal helpers
        # that different targets put in different archives.
        float_exports = set(runtime_symbols(runtime_nm)) - archive_symbols

        # Weak compiler_builtins definitions can otherwise survive the partial
        # link. Verify their selected replacement before the native final link.
        partial = out / 'rust-input.elf'
        partial_map = out / 'rust-partial.map'
        link = json.loads((out / 'rust-link.json').read_text())
        measured = link.get('platform_math', {})
        for name, library in [('runtime', runtime), ('libm', archive)]:
            assert measured.get(name, {}).get('path') == str(library) and measured[name]['sha256'] == digest(library), f'partial link used a different {name} library'
        assert measured.get('native_context_sha256') == digest(out / 'native-context.json'), 'stale partial-link native context'
        assert link.get('output_sha256') == digest(partial), 'stale Rust math input'
        assert link.get('partial_map_sha256') == digest(partial_map), 'stale Rust partial map'
        partial_nm = output([prefix + 'nm', '-g', '--defined-only', str(partial)])
        partial_symbols = {name: value for name, value in runtime_symbols(partial_nm).items()
                           if name not in archive_symbols}
        partial_math = defined(partial_nm) & archive_symbols
        assert set(partial_symbols) <= float_exports, 'Rust input retains an unqualified floating helper'
        assert set(measured['runtime']['roots']) <= set(partial_symbols), 'selected floating helper is missing from Rust input'
        assert set(measured['libm']['roots']) <= partial_math, 'selected math routine is missing from Rust input'
        partial_providers = check_providers(set(partial_symbols), float_exports,
                                           partial_map.read_text(), runtime, out / 'nuttx')
        partial_math_providers = check_providers(partial_math, archive_symbols,
                                                partial_map.read_text(), archive, out / 'nuttx')
        for name in ('rust-link.json', 'rust-input.elf', 'rust-partial.map'):
            inputs[name] = digest(out / name)
        entry = selection['resource-budgets']['registered-command']['command'] + '_main'
        renamed = out / 'math-rust-input.o'
        subprocess.run([prefix + 'objcopy', '--redefine-sym', 'main=' + entry,
                        str(partial), str(renamed)], check=True)
        expected_input = digest(renamed)
        inputs[renamed.name] = expected_input
        aggregate_inputs = {}

        def aggregate_matches(provider):
            if provider not in aggregate_inputs:
                match = re.fullmatch(r'(.+)\(([^()]+)\)', provider)
                path = (out / 'nuttx' / (match[1] if match else provider)).resolve()
                data = (subprocess.check_output([prefix + 'ar', 'p', str(path), match[2]])
                        if match else path.read_bytes())
                aggregate_inputs[provider] = {'path': str(path), 'sha256': digest(path),
                                              'object_sha256': hashlib.sha256(data).hexdigest()}
            return aggregate_inputs[provider]['object_sha256'] == expected_input

        rom, rom_report = {}, None
        if target.startswith('xtensa'):
            script = out / 'nuttx/arch/xtensa/src/chip/esp-hal-3rdparty/components/esp_rom/esp32s3/ld/esp32s3.rom.libgcc.ld'
            # Qualified ESP32-S3 ROM ABI from pinned esp-hal. A changed table
            # needs review; an arbitrary absolute symbol is not proof.
            assert digest(script) == '12f69326e7449fe102b7df3d1d6582c4d7220daed6e852b129dc2c3ed77d7685', 'unqualified ESP32-S3 ROM runtime table'
            rom = {name: int(address, 16) for name, address in
                   re.findall(r'^(__\w+)\s*=\s*(0x[0-9a-f]+);', script.read_text(), re.M)}
            rom_report = {'path': str(script), 'sha256': digest(script)}
            code = output([*disassemble, '--disassemble=__divsf3', str(runtime)])
            (out / 'math-__divsf3.txt').write_text(code)
            for instruction in ('div0.s', 'divn.s'):
                assert re.search(r'\b' + re.escape(instruction) + r'\b', code), 'selected Xtensa division runtime lacks hardware assistance'

        def disassemble_sqrt(symbol):
            for library, exports in [(archive, archive_symbols), (runtime, runtime_exports)]:
                if symbol in exports:
                    code = output([*disassemble, '--disassemble=' + symbol, str(library)])
                    (out / ('math-' + symbol + '.txt')).write_text(code)
                    return library, code
            return None, ''

        sqrt_paths = {f'f{width}': check_sqrt_path(disassemble_sqrt, target, width)
                      for width in (32, 64) if modes[f'f{width}'] == 'hardware'}
        providers, runtime_providers = {}, {}
        for name, map_name in images:
            linked = out / 'nuttx' / name
            symbol_text = output([prefix + 'nm', '-g', '--defined-only', str(linked)])
            symbols = defined(symbol_text)
            link_map = out / 'nuttx' / map_name
            map_text = link_map.read_text()
            providers[name] = check_runtime_providers(
                {symbol: ('T', 0) for symbol in symbols & archive_symbols}, archive_symbols,
                map_text, archive, out / 'nuttx', partial_math_providers, aggregate_matches, {})
            runtime_providers[name] = check_runtime_providers(
                {symbol: value for symbol, value in runtime_symbols(symbol_text).items()
                 if symbol not in archive_symbols or value[0] == 'A'},
                float_exports, map_text, runtime, out / 'nuttx',
                partial_providers, aggregate_matches, rom)
            inputs[str(link_map.relative_to(out))] = digest(link_map)
            if target.endswith('eabihf'):
                attributes = output([prefix + 'readelf', '-A', str(linked)])
                assert 'Tag_ABI_VFP_args: VFP registers' in attributes, f'{name} uses the wrong floating-point calling convention'
        if target.endswith('eabihf'):
            assert 'CONFIG_ARCH_FPU=y' in config.splitlines(), 'FPU context support is disabled'
            assert 'CONFIG_ARM_FPU_ABI_SOFT=y' not in config.splitlines(), 'native ABI is soft-float'
            kernel_code = output([*disassemble, str(out / 'nuttx/nuttx')])
            for pattern in (r'\bvstmdb\w*[^\n]*s16[^\n]*s31', r'\bvldmia\w*[^\n]*s16[^\n]*s31'):
                assert re.search(pattern, kernel_code), 'linked exception context lacks FPU register save/restore'
        elif target.startswith('xtensa'):
            kernel = str(out / 'nuttx/nuttx')
            for function, instruction in [('_xtensa_context_save', 'ssi'), ('_xtensa_context_restore', 'lsi')]:
                context_code = output([prefix + 'objdump', '-d', '--disassemble=' + function, kernel])
                for register in range(16):
                    assert re.search(rf'\b{instruction}\s+f{register},', context_code), 'linked Xtensa context lacks FPU register save/restore'
        report['provider'] = {'path': str(archive), 'sha256': digest(archive), 'images': providers,
                              'partial_providers': partial_math_providers,
                              'sqrt_paths': sqrt_paths,
                              'runtime': {'path': str(runtime), 'sha256': digest(runtime),
                                          'partial_providers': partial_providers,
                                          'images': runtime_providers,
                                          'aggregate_inputs': aggregate_inputs, 'rom': rom_report}}
    report_path.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: explicit target math instructions, ABI and platform provider')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--target', required=True)
    parser.add_argument('--target-spec', type=Path)
    args = parser.parse_args()
    run(args.out, args.target, args.target_spec)
