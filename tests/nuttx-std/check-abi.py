#!/usr/bin/env python3
"""Compare target-compiled C/Rust ABI witnesses for the selected NuttX probe.

Uses the paired libc rmeta/rlib reported by the std build, with both identities
recorded; it does not independently resolve the crate.
This is a limited gate, not an assertion that every libc API is safe. Opaque
pthread objects need sufficient storage/alignment; public layouts and constants
need exact agreement except the explicitly contained, still-unsupported bindings.
"""
import argparse
import copy
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

TARGET = 'riscv32imac-unknown-nuttx-elf'
SIM_TARGET = 'aarch64-nuttx-sim-darwin'
TARGETS = {
    TARGET: ('riscv64-unknown-elf-', ['-march=rv32imac', '-mabi=ilp32']),
    'thumbv7em-nuttx-eabihf': ('arm-none-eabi-', ['-mcpu=cortex-m4', '-mthumb', '-mfpu=fpv4-sp-d16', '-mfloat-abi=hard']),
    'thumbv8m.main-nuttx-eabi': ('arm-none-eabi-', ['-mcpu=cortex-m33', '-mthumb', '-mfloat-abi=soft']),
    'thumbv8m.main-nuttx-eabihf': ('arm-none-eabi-', ['-mcpu=cortex-m33', '-mthumb', '-mfpu=fpv5-sp-d16', '-mfloat-abi=hard']),
    'xtensa-esp32s3-nuttx': ('xtensa-esp32s3-elf-', ['-mlongcalls', '-mtext-section-literals']),
    SIM_TARGET: ('', []),
}
SCALARS = ['int', 'long', 'size_t', 'time_t', 'off_t', 'nfds_t', 'pthread_t', 'pthread_key_t', 'ino_t', 'blksize_t', 'wchar_t']
OPAQUE = ['pthread_attr_t', 'pthread_mutex_t', 'pthread_mutexattr_t',
          'pthread_cond_t', 'pthread_condattr_t', 'pthread_rwlock_t',
          'pthread_rwlockattr_t', 'sem_t']
# This libc target does not export PTHREAD_MUTEX_RECURSIVE; do not fabricate it.
CONSTANTS = ['CLOCK_MONOTONIC', 'CLOCK_REALTIME', 'ETIMEDOUT', 'EINTR', 'EBADF',
             'F_GETFD', 'PTHREAD_MUTEX_NORMAL', 'SIGPIPE']
# Check every open flag exported by the pinned NuttX libc, including unchanged
# flags. NuttX 13.1 changed the access modes and most of the flag bit positions.
OPEN_FLAGS = ['O_RDONLY', 'O_WRONLY', 'O_RDWR', 'O_CREAT', 'O_EXCL', 'O_NOCTTY',
              'O_TRUNC', 'O_APPEND', 'O_NONBLOCK', 'O_DSYNC', 'O_DIRECT',
              'O_LARGEFILE', 'O_DIRECTORY', 'O_NOFOLLOW', 'O_NOATIME',
              'O_CLOEXEC', 'O_ACCMODE']
CONSTANTS += OPEN_FLAGS + ['SOL_SOCKET', 'SO_BROADCAST']
SIGNAL_HANDLERS = ['SIG_IGN', 'SIG_DFL', 'SIG_ERR']
# libc reserves trailing storage in stat/statvfs and a larger NAME_MAX in dirent.
# Capacity is sufficient only with every public field offset/width checked.
FILESYSTEM_FIELDS = {
    'dirent': ['d_ino', 'd_type', 'd_name'],
    'stat': ['st_dev', 'st_ino', 'st_mode', 'st_nlink', 'st_uid', 'st_gid',
             'st_rdev', 'st_size', 'st_atim', 'st_mtim', 'st_ctim', 'st_blksize', 'st_blocks'],
    'statvfs': ['f_bsize', 'f_frsize', 'f_blocks', 'f_bfree', 'f_bavail', 'f_files',
                'f_ffree', 'f_favail', 'f_fsid', 'f_flag', 'f_namemax'],
}


def check_imports(text, poll_qualified=False):
    # Native NuttX code legitimately uses poll with its own matching C layout.
    undefined = {parts[-1] for line in text.splitlines()
                 if len(parts := line.split()) >= 2 and parts[-2] in ('U', 'w', 'v')}
    forbidden = sorted(undefined & ({'ppoll'} if poll_qualified else {'poll', 'ppoll'}))
    assert not forbidden, f'Rust imports known-incompatible pollfd ABI: {forbidden}'
    return sorted(undefined)


def fields(poll_fixed=False, target=TARGET):
    rows = []
    for name in SCALARS + OPAQUE + ['timespec', 'timeval', 'pollfd'] + list(FILESYSTEM_FIELDS) + (['pollevent_t', 'pollcb_t'] if poll_fixed else []):
        c_type = 'struct ' + name if name in ('timespec', 'timeval', 'pollfd', *FILESYSTEM_FIELDS) else name
        rust_type = {'int': 'c_int', 'long': 'c_long'}.get(name, name)
        for kind, c, rust in [
                ('size', f'sizeof({c_type})', f'size_of::<libc::{rust_type}>()'),
                ('align', f'_Alignof({c_type})', f'align_of::<libc::{rust_type}>()')]:
            rule = 'capacity' if name in OPAQUE or name in FILESYSTEM_FIELDS else 'exact'
            rows.append((f'{name}.{kind}', c, rust, rule))
    for name, members in FILESYSTEM_FIELDS.items():
        for member in members:
            rows.append((f'{name}.{member}', f'offsetof(struct {name}, {member})',
                         f'offset_of!(libc::{name}, {member})', 'exact'))
            rows.append((f'{name}.{member}.size', f'sizeof(((struct {name} *)0)->{member})',
                         f'size_of_val(&unsafe {{ core::mem::zeroed::<libc::{name}>() }}.{member})',
                         'capacity' if member == 'd_name' else 'exact'))
    for name, members in [('timespec', ['tv_sec', 'tv_nsec']),
                          ('timeval', ['tv_sec', 'tv_usec']),
                          ('pollfd', ['fd', 'events', 'revents'] + (['arg', 'cb', 'priv'] if poll_fixed else []))]:
        for member in members:
            rust_member = 'priv_' if member == 'priv' else member
            rows.append((f'{name}.{member}', f'offsetof(struct {name}, {member})',
                         f'offset_of!(libc::{name}, {rust_member})', 'exact'))
    for name, members in [('timespec', ['tv_sec', 'tv_nsec']), ('timeval', ['tv_sec', 'tv_usec'])]:
        for member in members:
            rows.append((f'{name}.{member}.size', f'sizeof(((struct {name} *)0)->{member})',
                         f'size_of_val(&unsafe {{ core::mem::zeroed::<libc::{name}>() }}.{member})', 'exact'))
    if poll_fixed:
        for member in ('events', 'revents'):
            rows.append((f'pollfd.{member}.size', f'sizeof(((struct pollfd *)0)->{member})',
                         f'size_of_val(&unsafe {{ core::mem::zeroed::<libc::pollfd>() }}.{member})', 'exact'))
    constants = CONSTANTS + (['POLLIN', 'POLLRDNORM', 'POLLRDBAND', 'POLLPRI', 'POLLOUT',
                              'POLLWRNORM', 'POLLWRBAND', 'POLLERR', 'POLLHUP',
                              'POLLRDHUP', 'POLLNVAL'] if poll_fixed else [])
    rows.extend((name, name, f'libc::{name}', 'exact') for name in constants)
    # The native std parker passes this header-owned value through sem_setprotocol.
    rows.append(('SEM_PRIO_NONE', 'SEM_PRIO_NONE', '0', 'exact'))
    rows.extend((name, f'(uintptr_t){name}', f'libc::{name}', 'exact') for name in SIGNAL_HANDLERS)
    if target == 'xtensa-esp32s3-nuttx':
        rows.append(('wchar_t.signed', '((wchar_t)-1 < (wchar_t)0)',
                     'libc::wchar_t::MIN != 0', 'exact'))
    return rows


# These raw bindings stay visibly unqualified. Only the declared SDK startup
# workarounds contain their use in this probe; they do not repair libc generally.
KNOWN_POLLFDS = {'pollfd.size': (24, 8), 'pollfd.align': (4, 4),
                'pollfd.fd': (0, 0), 'pollfd.events': (4, 4), 'pollfd.revents': (8, 6)}


def compare(c_values, rust_values, fixes, poll_fixed=False, target=TARGET):
    names = [row[0] for row in fields(poll_fixed, target)]
    assert set(c_values) == set(rust_values) == set(names), 'incomplete ABI evidence'
    checks, errors = [], []
    for name, _, _, rule in fields(poll_fixed, target):
        c, rust = c_values[name], rust_values[name]
        if name in KNOWN_POLLFDS and not poll_fixed:
            valid = fixes and (c, rust) == KNOWN_POLLFDS[name]
            status = 'known-unsupported-pollfd' if valid else 'unexpected-or-uncontained-pollfd'
        elif name == 'SIG_IGN':
            valid = fixes and (c, rust) == (0, 1)
            status = 'known-unsupported-SIG_IGN' if valid else 'unexpected-or-uncontained-SIG_IGN'
        else:
            valid = rust >= c if rule == 'capacity' else rust == c
            if rule == 'capacity' and name.endswith('.align'):
                valid = rust >= c and rust % c == 0
            status = 'compatible' if valid else 'incompatible'
        checks.append(dict(name=name, native=c, rust=rust, rule=rule, status=status))
        if not valid:
            errors.append(name)
    return dict(checks=checks, errors=errors, probe_abi_compatible=not errors,
                poll_abi_compatible=poll_fixed and not errors,
                general_signal_api_qualified=False,
                unavailable_bindings=['PTHREAD_MUTEX_RECURSIVE'],
                scope='listed layouts/constants; trailing filesystem storage may be larger only with exact public offsets/widths; opaque capacity is not initializer equivalence; raw SIG_IGN remains wrong')


def require_compatible(out, result):
    # Retain measured native/Rust values and provenance before rejecting a
    # layout. Failed CI builds must not leave a missing or stale success report.
    (out / 'abi-report.json').write_text(json.dumps(result, indent=2) + '\n')
    assert result['probe_abi_compatible'], f'ABI gate rejected: {result["errors"]}'


def self_test():
    c = {row[0]: 4 for row in fields()}
    c.update(SIGPIPE=13, SIG_DFL=0, SIG_ERR=0xffffffff, SEM_PRIO_NONE=0)
    rust = dict(c)
    for key, (cv, rv) in {**KNOWN_POLLFDS, 'SIG_IGN': (0, 1)}.items():
        c[key], rust[key] = cv, rv
    assert compare(c, rust, True)['probe_abi_compatible']
    larger = dict(rust, **{'pthread_mutex_t.size': 64, 'sem_t.size': 32,
                          'pthread_rwlock_t.size': 96})
    assert compare(c, larger, True)['probe_abi_compatible']
    # Header-compiled 32-bit embedded-holder layouts reject the previous libc
    # capacities together, including the rwlock's mutex and condition variable.
    # These sizes have no semaphore max-value, priority-protect or mutex
    # backtrace fields. The target gate still checks each effective configuration.
    embedded = dict(c, **{'sem_t.size': 32, 'pthread_mutex_t.size': 40,
                         'pthread_cond_t.size': 40, 'pthread_rwlock_t.size': 92})
    old_storage = dict(rust, **{'sem_t.size': 24, 'pthread_mutex_t.size': 36,
                              'pthread_cond_t.size': 28, 'pthread_rwlock_t.size': 68})
    assert set(compare(embedded, old_storage, True)['errors']) == {
        'sem_t.size', 'pthread_mutex_t.size', 'pthread_cond_t.size', 'pthread_rwlock_t.size'}
    first_pi_storage = dict(rust, **{'sem_t.size': 36, 'pthread_mutex_t.size': 48,
                                   'pthread_cond_t.size': 40, 'pthread_rwlock_t.size': 92})
    assert compare(embedded, first_pi_storage, True)['probe_abi_compatible']
    # CONFIG_PTHREAD_MUTEX_TYPES adds a recursive count to the embedded mutex.
    # BOTH retains the robust prefix even with DEFAULT_UNSAFE. The retained
    # Pico controller configuration compiles to mutex44 + cond40 + fields12;
    # the TLS configuration without TYPES compiles to mutex40 + cond40 + fields12.
    recursive = dict(embedded, **{'pthread_mutex_t.size': 44,
                                 'pthread_rwlock_t.size': 96})
    assert compare(recursive, first_pi_storage, True)['errors'] == ['pthread_rwlock_t.size']
    enlarged = dict(first_pi_storage, **{'pthread_rwlock_t.size': 96})
    for native in (embedded, recursive):
        assert compare(native, enlarged, True)['probe_abi_compatible']
    with tempfile.TemporaryDirectory(prefix='nxrs-abi-report-') as directory:
        out = Path(directory)
        require_compatible(out, compare(recursive, enlarged, True))
        rejected = compare(recursive, first_pi_storage, True)
        rejected.update(target='thumbv8m.main-nuttx-eabi', config_sha256='fixture-config')
        try:
            require_compatible(out, rejected)
        except AssertionError as error:
            assert "ABI gate rejected: ['pthread_rwlock_t.size']" == str(error)
        else:
            raise AssertionError('accepted undersized recursive rwlock storage')
        retained = json.loads((out / 'abi-report.json').read_text())
        assert retained == rejected, 'failed comparison did not replace the previous success report'
        rwlock = next(row for row in retained['checks'] if row['name'] == 'pthread_rwlock_t.size')
        assert (rwlock['native'], rwlock['rust'], rwlock['status']) == (96, 92, 'incompatible')
    bad_cases = [(c, rust, False), (c, dict(rust, **{'timespec.size': 8}), True),
                 (c, dict(rust, **{'pthread_attr_t.size': 1}), True),
                 (c, dict(rust, **{'pthread_cond_t.align': 1}), True),
                 (c, dict(rust, **{'pthread_rwlock_t.size': 1}), True),
                 (c, dict(rust, **{'pthread_rwlock_t.align': 1}), True),
                 (c, dict(rust, **{'pthread_rwlockattr_t.size': 1}), True),
                 (c, dict(rust, **{'sem_t.size': 1}), True),
                 (c, dict(rust, **{'sem_t.align': 1}), True),
                 (c, dict(rust, **{'SEM_PRIO_NONE': 1}), True),
                 (c, dict(rust, **{'CLOCK_MONOTONIC': 99}), True),
                 (c, dict(rust, **{'pollfd.size': 24}), True),
                 (dict(c, SIG_IGN=2), rust, True),
                 (c, dict(rust, SIG_IGN=0), True),
                 (dict(c, SIG_DFL=1), rust, True),
                 (c, dict(rust, SIG_ERR=0), True),
                 (c, dict(rust, SIGPIPE=99), True)]
    for args in bad_cases:
        assert not compare(*args)['probe_abi_compatible'], 'accepted unsafe ABI evidence'
    for name in OPEN_FLAGS:
        assert name in compare(c, dict(rust, **{name: rust[name] ^ 1}), True)['errors']
    for name, _, _, _ in fields():
        if name.startswith(('ino_t.', 'dirent.', 'stat.')):
            assert name in compare(c, dict(rust, **{name: 1}), True)['errors']
    try:
        compare({}, rust, True)
    except AssertionError:
        pass
    else:
        raise AssertionError('accepted missing evidence')
    print(f'PASS: {len(bad_cases) + 1} ABI rejection controls; opaque overprovisioning accepted')
    print('PASS: embedded PI holder storage rejects all four old opaque capacities')
    print('PASS: recursive embedded PI mutex layout rejects 92-byte rwlock storage; 96 bytes covers both layouts')
    print('PASS: failed ABI reports replace stale success and retain native/Rust sizes and provenance')
    print(f'PASS: {len(OPEN_FLAGS)} open-flag ABI rejection controls')
    assert check_imports('00000000 T main\n         U pthread_create\n') == ['pthread_create']
    assert check_imports('00000000 T poll\n         U poll_notify\n') == ['poll_notify']
    for text in ('         U poll\n', '         U ppoll\n', '         w poll\n', '         v ppoll\n'):
        try:
            check_imports(text)
        except AssertionError:
            pass
        else:
            raise AssertionError('accepted an unqualified Rust poll import')
    print('PASS: 4 unsafe-import rejection controls and 2 valid symbol controls')
    native = {row[0]: 4 for row in fields(True)}
    native.update(SIG_IGN=0, SIG_DFL=0, SIG_ERR=0xffffffff, SEM_PRIO_NONE=0)
    rust = dict(native, SIG_IGN=1)
    assert compare(native, rust, True, True)['poll_abi_compatible']
    for name, _, _, _ in fields(True):
        if name.startswith(('pollfd.', 'pollevent_t.', 'pollcb_t.')) or name.startswith('POLL'):
            assert not compare(native, dict(rust, **{name: rust[name] ^ 1}), True, True)['poll_abi_compatible']
    assert check_imports('         U poll\n', True) == ['poll']
    try:
        check_imports('         U ppoll\n', True)
    except AssertionError:
        pass
    else:
        raise AssertionError('poll layout qualification must not qualify ppoll signal arguments')
    print('PASS: complete native poll layout/constant rejection controls; ppoll remains blocked')
    xtensa = 'xtensa-esp32s3-nuttx'
    native.update({'wchar_t.size': 2, 'wchar_t.align': 2, 'wchar_t.signed': 0})
    rust.update({'wchar_t.size': 2, 'wchar_t.align': 2, 'wchar_t.signed': 0})
    assert compare(native, rust, True, True, xtensa)['probe_abi_compatible']
    for name, value in (('wchar_t.size', 4), ('wchar_t.align', 4), ('wchar_t.signed', 1)):
        assert name in compare(native, dict(rust, **{name: value}), True, True, xtensa)['errors']
    print('PASS: complete Xtensa evidence accepted; wrong wchar size/alignment/signedness rejected')
    artifact_self_test()


def compiled_artifacts(records, target_artifacts):
    """Select exact target metadata and retain its matching link archive identity.

    Current Cargo stores metadata separately from stub rlibs, and each crate may
    have its own output directory. Compile-only witnesses need the recorded
    rmeta files and all their transitive metadata search directories.
    """
    target_artifacts = target_artifacts.resolve()
    artifacts = [m for m in records if m.get('reason') == 'compiler-artifact'
                 and any(Path(p).suffix in ('.rlib', '.rmeta')
                         and Path(p).resolve().is_relative_to(target_artifacts)
                         for p in m['filenames'])]
    required = {}
    def pair(record, name):
        paths = {}
        for extension in ('.rlib', '.rmeta'):
            matches = [Path(p).resolve() for p in record['filenames'] if p.endswith(extension)]
            assert len(matches) == 1 and matches[0].is_file(), f'missing exact {name} {extension}'
            assert matches[0].is_relative_to(target_artifacts), f'not the selected target {name}'
            paths[extension[1:]] = matches[0]
        assert paths['rlib'].with_suffix('.rmeta') == paths['rmeta'], f'unpaired {name} metadata'
        return dict(record=record, **paths)
    direct_libc = any(m['target']['name'] in ('time', 'execution', 'storage', 'syslog')
                      for m in artifacts)
    for name in ('core', 'compiler_builtins', 'libc'):
        matches = [m for m in artifacts if m['target']['name'] == name]
        if name == 'libc' and (direct_libc or len(matches) > 1):
            # The application and std must use the same prepared source. Cargo
            # can compile it separately with or without rustc-dep-of-std.
            assert all('libc-nuttx' in m['package_id'] for m in matches), 'OS libc must use the prepared SDK copy'
            if len(matches) == 2:
                std = [m for m in matches if 'rustc-dep-of-std' in m.get('features', [])]
                direct = [m for m in matches if 'rustc-dep-of-std' not in m.get('features', [])]
                assert len(std) == len(direct) == 1 and std[0]['package_id'] == direct[0]['package_id'], 'ambiguous target libc artifacts'
                required['os_libc'] = pair(direct[0], 'OS libc')
                matches = std
            else:
                assert len(matches) == 1, 'ambiguous or missing target libc artifact'
                required['os_libc'] = pair(matches[0], 'OS libc')
        assert len(matches) == 1, f'ambiguous or missing target {name} artifact'
        required[name] = pair(matches[0], name)
    metadata = []
    for record in artifacts:
        for filename in record['filenames']:
            path = Path(filename).resolve()
            if path.suffix == '.rmeta':
                assert path.is_file() and path.is_relative_to(target_artifacts), 'invalid target metadata'
                metadata.append(dict(crate=record['target']['name'], package_id=record['package_id'],
                                     path=str(path), sha256=hashlib.sha256(path.read_bytes()).hexdigest()))
    assert len({m['path'] for m in metadata}) == len(metadata), 'duplicate target metadata'
    return required, metadata


def artifact_self_test():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        target = root / 'artifacts/target'
        records = []
        for name in ('core', 'compiler_builtins', 'libc', 'rustc_std_workspace_core', 'host_libc'):
            parent = (root if name == 'host_libc' else target) / name / 'out'
            parent.mkdir(parents=True)
            paths = [parent / ('lib' + name + suffix) for suffix in ('.rlib', '.rmeta')]
            for path in paths:
                path.write_bytes(path.suffix.encode())
            records.append(dict(reason='compiler-artifact', package_id=name,
                                target=dict(name='libc' if name == 'host_libc' else name),
                                filenames=list(map(str, paths))))
        artifacts, metadata = compiled_artifacts(records, target)
        assert artifacts['libc']['record']['package_id'] == 'libc', 'selected host libc'
        assert artifacts['libc']['rmeta'].with_suffix('.rlib') == artifacts['libc']['rlib']
        assert len(metadata) == 4 and len({Path(m['path']).parent for m in metadata}) == 4
        if os.name != 'nt':
            # Reproduce aliases such as macOS /var -> /private/var on any Unix
            # host, without changing Cargo's recorded artifact paths.
            alias = root / 'artifact-parent-alias'
            alias.symlink_to(target.parent, target_is_directory=True)
            assert compiled_artifacts(records, alias / target.name) == (artifacts, metadata)
        prepared = copy.deepcopy(records)
        std = next(r for r in prepared if r['package_id'] == 'libc')
        std.update(package_id='path+file:///sdk/libc-nuttx#libc@0.2.191',
                   features=['rustc-dep-of-std'])
        direct_paths = [target / ('direct-libc' + suffix) for suffix in ('.rlib', '.rmeta')]
        for path in direct_paths:
            path.write_bytes(path.suffix.encode())
        direct = dict(std, features=[], filenames=list(map(str, direct_paths)))
        prepared.append(direct)
        qualified, _ = compiled_artifacts(prepared, target)
        assert qualified['libc']['record'] == std and qualified['os_libc']['record'] == direct
        for field, invalid in (('package_id', 'registry+foreign#libc@0.2.191'),
                               ('features', std['features'])):
            mutated = copy.deepcopy(prepared)
            mutated[-1][field] = invalid
            try:
                compiled_artifacts(mutated, target)
            except AssertionError:
                pass
            else:
                raise AssertionError(f'accepted mismatched direct libc {field}')
        foreign = root / 'foreign.rmeta'
        foreign.write_bytes(b'foreign metadata')
        for failure in ('missing', 'unpaired', 'foreign', 'duplicate'):
            mutated = copy.deepcopy(records)
            libc = next(r for r in mutated if r['package_id'] == 'libc')
            if failure == 'missing':
                libc['filenames'] = [str(artifacts['libc']['rlib'])]
            elif failure == 'unpaired':
                libc['filenames'][1] = str(artifacts['core']['rmeta'])
            elif failure == 'foreign':
                libc['filenames'][1] = str(foreign)
            else:
                mutated.append(copy.deepcopy(libc))
            try:
                compiled_artifacts(mutated, target)
            except AssertionError:
                pass
            else:
                raise AssertionError(f'accepted {failure} target metadata')
    print('PASS: target metadata pairs and transitive directories; host exclusion and 6 refusal controls')


def run(out, target=TARGET, target_spec=None, require_finalized_context=False):
    prefix, c_flags = TARGETS[target]
    sim = target == SIM_TARGET
    out = out.resolve()
    config_hash = hashlib.sha256((out / 'resolved.config').read_bytes()).hexdigest()
    if require_finalized_context:
        context = json.loads((out / 'native-context.json').read_text())
        assert context['target'] == target, 'native context target mismatch'
        assert context['effective_config_sha256'] == config_hash, 'native configuration identity mismatch'
        config_header_hash = hashlib.sha256((out / 'nuttx/include/nuttx/config.h').read_bytes()).hexdigest()
        assert context['config_sha256'] == config_header_hash, 'native configuration header identity mismatch'
    target_arg = target
    if target == 'xtensa-esp32s3-nuttx' or sim:
        assert target_spec is not None, 'missing exact build target spec'
        assert target_spec.resolve() == out / (target + '.json'), 'wrong target-spec path'
        spec = json.loads(target_spec.read_text())
        assert spec['os'] == 'nuttx' and spec['target-family'] == ['unix']
        if sim:
            assert spec['arch'] == 'aarch64' and spec['binary-format'] == 'mach-o'
            assert str(spec['target-pointer-width']) == '64'
            assert require_finalized_context, 'sim needs its configured native compiler and flags'
        else:
            assert spec['arch'] == 'xtensa' and spec['cpu'] == 'esp32s3'
            assert str(spec['target-pointer-width']) == '32' and spec['executables']
        target_arg = str(target_spec.resolve())
    else:
        assert target_spec is None, 'built-in targets must not use a custom spec'
    patch = json.loads((out / 'std-patch.json').read_text())
    poll_fixed = patch.get('libc', {}).get('pollfd_abi') == 'nuttx-13.1'
    rows = fields(poll_fixed, target)
    records = [json.loads(line) for line in (out / 'cargo-messages.jsonl').read_text().splitlines()]
    target_artifacts = (Path(os.environ.get('CARGO_TARGET_DIR', out / 'cargo')) / target).resolve()
    artifacts, metadata = compiled_artifacts(records, target_artifacts)
    libc_artifact = artifacts['libc']
    library = libc_artifact['rlib']
    dependency_dirs = sorted({str(Path(m['path']).parent) for m in metadata})
    rustc = Path(os.environ['RUSTC']).resolve()
    src = Path(libc_artifact['record']['target']['src_path']).resolve()
    version = '0.2.191'
    assert libc_artifact['record']['package_id'].endswith('libc@' + version), 'review ABI checks for a new libc'
    section = '__DATA,__nxrs_abi' if sim else '.nxrs_abi'
    def witness(rows, libc_artifact, tag):
        c_source = ('#include <nuttx/config.h>\n#include <stdint.h>\n#include <stddef.h>\n'
                    '#include <time.h>\n#include <sys/types.h>\n#include <poll.h>\n'
                    '#include <pthread.h>\n#include <semaphore.h>\n#include <errno.h>\n#include <fcntl.h>\n#include <signal.h>\n'
                    '#include <dirent.h>\n#include <sys/stat.h>\n#include <sys/statvfs.h>\n#include <sys/socket.h>\n#include <sys/time.h>\n'
                    f'__attribute__((section("{section}"), used))\n'
                    'const uint32_t nxrs_abi[] = {\n'
                    + ''.join(f'  (uint32_t)({c}), /* {name} */\n' for name, c, _, _ in rows) + '};\n')
        rust_source = ('#![no_std]\n#![feature(rustc_private)]\nextern crate libc;\n'
                       'use core::mem::{size_of, size_of_val, align_of, offset_of};\n'
                       f'#[used]\n#[no_mangle]\n#[link_section = "{section}"]\n'
                       f'pub static NXRS_ABI: [u32; {len(rows)}] = [\n'
                       + ''.join(f'    ({r}) as u32, // {name}\n' for name, _, r, _ in rows) + '];\n')
        (out / f'{tag}-native.c').write_text(c_source)
        (out / f'{tag}-rust.rs').write_text(rust_source)
        compiler = [*context['cc'], *context['cflags']] if sim else [prefix + 'gcc', '-std=c11', *c_flags]
        invocations = [
            [*compiler, '-c', '-I' + str(out / 'nuttx/include'),
             str(out / f'{tag}-native.c'), '-o', str(out / f'{tag}-native.o')],
            [str(rustc), '--edition=2021', '-Zunstable-options', '--target', target_arg, '--crate-type=lib', '--emit=obj',
             '-Cpanic=abort', '--extern', 'core=' + str(artifacts['core']['rmeta']),
             '--extern', 'compiler_builtins=' + str(artifacts['compiler_builtins']['rmeta']),
             '--extern', 'libc=' + str(libc_artifact['rmeta']),
             *['-Ldependency=' + directory for directory in dependency_dirs],
             str(out / f'{tag}-rust.rs'), '-o', str(out / f'{tag}-rust.o')]]
        for command in invocations:
            subprocess.run(command, check=True)
        values = {}
        for role in ('native', 'rust'):
            obj = str(out / f'{tag}-{role}.o')
            bin_path = out / f'{tag}-{role}.bin'
            if sim:
                command = ['xcrun', 'llvm-objdump', '-s', '-j', '__nxrs_abi', obj]
                contents = subprocess.check_output(command, text=True).splitlines()
                assert 'Contents of section __DATA,__nxrs_abi:' in contents, 'Mach-O witness section missing'
                raw = b''.join(bytes.fromhex(line.strip().split('  ', 1)[0].split(' ', 1)[1])
                               for line in contents if line.startswith(' '))
                bin_path.write_bytes(raw)
            else:
                command = [prefix + 'objcopy', '--dump-section', f'{section}={bin_path}', obj]
                subprocess.run(command, check=True)
                raw = bin_path.read_bytes()
            invocations.append(command)
            assert len(raw) == 4 * len(rows), f'wrong witness length: {role}'
            values[role] = dict(zip([r[0] for r in rows], struct.unpack('<' + 'I' * len(rows), raw)))
        return values, invocations

    values, commands = witness(rows, libc_artifact, 'abi')
    os_checks = []
    if 'os_libc' in artifacts:
        # Qualify the native types and constants used by direct OS calls.
        clock_rows = [row for row in rows if row[0].startswith(('timespec.', 'timeval.', 'time_t.', 'long.', 'pthread_t.', 'int.', 'statvfs.'))
                      or row[0] == 'CLOCK_REALTIME']
        for name in ('clockid_t',):
            for label, operation in [('size', 'sizeof'), ('align', '_Alignof')]:
                rust_operation = 'size_of' if label == 'size' else 'align_of'
                clock_rows.append((f'{name}.{label}', f'{operation}({name})', f'{rust_operation}::<libc::{name}>()', 'exact'))
        for name in ('EINVAL', 'ERANGE', 'ENOSYS', 'ENOTSUP', 'EOVERFLOW'):
            clock_rows.append((name, name, f'libc::{name}', 'exact'))
        clock_values, clock_commands = witness(clock_rows, artifacts['os_libc'], 'abi-os-libc')
        commands.extend(clock_commands)
        for name, _, _, rule in clock_rows:
            c, rust = clock_values['native'][name], clock_values['rust'][name]
            valid = rust >= c if rule == 'capacity' else c == rust
            if rule == 'capacity' and name.endswith('.align'):
                valid = rust >= c and rust % c == 0
            os_checks.append(dict(name=name, native=c, rust=rust, rule=rule, status='compatible' if valid else 'incompatible'))
    fixes = (
        patch.get('mode') == 'nuttx-parker-fcntl-sigign-and-libc-socket-align'
        and patch.get('startup_sig_ign') == 0
        and patch.get('libc_sockaddr_storage_alignment') == 8
    )
    result = compare(values['native'], values['rust'], fixes, poll_fixed, target)
    if os_checks:
        result['os_libc'] = {'package': artifacts['os_libc']['record']['package_id'], 'checks': os_checks}
        result['errors'].extend('os_libc.' + check['name'] for check in os_checks if check['status'] != 'compatible')
        result['probe_abi_compatible'] = not result['errors']
    result.update(target=target,
                  libc_package=libc_artifact['record']['package_id'], libc_source=str(src),
                  libc_rlib=str(library),
                  libc_rlib_sha256=hashlib.sha256(library.read_bytes()).hexdigest(),
                  target_artifacts=str(target_artifacts), rust_metadata=metadata,
                  config_sha256=config_hash,
                  commands=commands)
    if require_finalized_context:
        result.update(config_header_sha256=config_header_hash, headers_sha256=context['headers_sha256'])
    if target_spec is not None:
        result['target_spec_sha256'] = hashlib.sha256(target_spec.read_bytes()).hexdigest()
    require_compatible(out, result)
    result['rust_imports'] = check_imports((out / 'rust-symbols.txt').read_text(), result['poll_abi_compatible'])
    (out / 'abi-report.json').write_text(json.dumps(result, indent=2) + '\n')
    poll_status = 'poll layout compatible' if result['poll_abi_compatible'] else 'raw poll remains unsupported'
    print(f'PASS: {len(rows)} ABI witnesses checked for {target}; {poll_status}; raw SIG_IGN remains unsupported')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--check-imports', type=Path)
    parser.add_argument('--out', type=Path)
    parser.add_argument('--target', choices=TARGETS, default=TARGET)
    parser.add_argument('--target-spec', type=Path)
    parser.add_argument('--require-finalized-context', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif args.check_imports:
        check_imports(args.check_imports.read_text())
        print('PASS: no unqualified Rust poll/ppoll imports')
    else:
        if args.out is None:
            parser.error('--out is required')
        run(args.out, args.target, args.target_spec, args.require_finalized_context)
