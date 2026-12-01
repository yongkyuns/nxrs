# Rust standard-library qualification on NuttX

Each case links two firmware images with the same resolved NuttX configuration.
The C app uses NuttX libc and POSIX directly. The Rust app uses ordinary
`std` and the NXRS firmware build. Follow the
[website qualification article](../../../docs/rust-std-overhead.md) for the
setup, results and design implications.

| Topic | Runnable cases | C counterpart |
| --- | --- | --- |
| Startup | `empty` | Empty command |
| Formatting | `fmt-fixed`, `fmt-two-sites`, `fmt-debug`, `fmt-float` | `snprintf` into caller storage with matching output |
| Text ownership and sink | `fmt-owned`, `fmt-stdout` | `asprintf` plus `free`, and `printf` |
| Filesystem | `fs-file`, `fs-read`, `fs-replace` | Read into caller storage, read a stable regular file into owned storage, then staged replacement and rollback |
| Collections | `vec-reserved` | `malloc` and `free` for one and four 128-byte buffers |
| Concurrency | `thread`, `mutex`, `channel` | pthread creation and join, pthread mutex, and a four-slot POSIX message queue |
| Clocks | `clock` | POSIX monotonic and realtime reads |
| Networking | `udp`, `tcp` | IPv4 loopback sockets, including empty receive or shutdown and EOF |
| Errors and panic | `error-kind`, `error-owned`, `panic` | `EINVAL`, integer with an owned diagnostic, and `abort()` |

## Reproduce

Use the ARM GNU toolchain, QEMU and Python prerequisites in the
[RTOS benchmark workflow](../../../.github/workflows/rtos-bench.yml) and
initialize the pinned NuttX submodules. The runner uses the
`mps2-an521-std-overhead` profile and the SDK selected by `cargo nxrs build`.
The macOS native ARM build also requires `NXRS_NUTTX_NATIVE_TOOLS=1` and
the cross tools on `PATH`.

Run from the repository root. Each invocation needs a new output directory.

```sh
set -e
probe=tests/rtos-bench/std-overhead/run.py
root=target/std-overhead

for case in empty fmt-fixed fmt-two-sites fmt-owned fmt-stdout fmt-debug fmt-float \
            fs-file fs-read fs-replace vec-reserved clock thread mutex channel \
            error-kind error-owned udp tcp; do
  python3 "$probe" "$case" --out "$root/$case"
done

python3 "$probe" empty --network-baseline --out "$root/empty-net"
python3 "$probe" empty --float-baseline --out "$root/empty-float"

for case in fmt-fixed fmt-owned fmt-stdout fs-file fs-read fs-replace \
            vec-reserved thread channel error-kind error-owned udp tcp; do
  python3 "$probe" "$case" --observe --out "$root/$case-heap"
done

for policy in immediate-abort trace-only diagnostics; do
  python3 "$probe" panic --fault --panic-policy "$policy" --out "$root/panic-$policy"
done

python3 tests/rtos-bench/std-overhead/summarize.py "$root"/*/comparison.json \
  --date "$(date +%F)" --out "$root/mps2-an521.json"
```

The socket case gate uses the native headers and the same Rust libc metadata
that built that image. It checks selected IPv4 structures and socket constants
before the QEMU runtime test. The independent [UDP qualification](../../nuttx-std/udp/README.md)
covers further socket ownership and timeout cases.

The output directories retain final ELFs, maps, resolved Kconfig, artifact
identities and each boot transcript. Use the plain pairs for linked footprint
and the observed pairs for heap. For example, these commands surface the
retained error formatting in the file replacement case:

```sh
arm-none-eabi-nm -C -S --size-sort "$root/fs-replace/rust/nuttx/nuttx" |
  rg 'OpenOptions.*_open|StringError.*Debug|cn_planes_0_3::OFFSETS|grapheme_extend::OFFSETS'
```

The report uses [the checked-in dataset](results/mps2-an521.json). The
[chart renderer](../../../docs/assets/std-overhead/render.py) reads those
numbers directly. For a new case, register both implementations under one name,
check their observable behavior and reuse the empty image for the same
configuration. Add a second call site or more simultaneously live objects
when the question concerns growth.
