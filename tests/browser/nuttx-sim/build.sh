#!/usr/bin/env bash
# Isolated feasibility build. Run with emsdk 7.0.1, GNU make and NuttX Kconfig tools on PATH.
set -euo pipefail
port_source=$(cd "$(dirname "$0")" && pwd)
root=$(git -C "$port_source" rev-parse --show-toplevel)
if [[ $# -lt 3 ]]; then
    echo "usage: $0 FIXTURE_DIRECTORY OUTPUT_DIRECTORY PROFILE [PREPARATION_ARGS...]" >&2
    exit 2
fi
fixture=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
profile=$3
shift 3
if [[ -e "$out/nuttx" || -e "$out/rust-sdk" ]]; then
    echo "choose a new output directory" >&2
    exit 2
fi
# Use the repository's pins without changing the user's submodule checkouts.
for item in nuttx nuttx-apps; do
    destination=$item
    [[ $item != nuttx-apps ]] || destination=apps
    mkdir "$out/$destination"
    revision=$(git -C "$root" rev-parse "HEAD:external/$item")
    # A linked worktree may have an empty submodule checkout. Its common Git
    # directory still contains the pinned source objects.
    source="$root/external/$item"
    if [[ -e "$source/.git" ]]; then
        git -C "$source" archive "$revision" | tar -xf - -C "$out/$destination"
    else
        common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
        git --git-dir="$common/modules/external/$item" archive "$revision" | tar -xf - -C "$out/$destination"
    fi
done
# The private archive may be inside the NXRS checkout. Stop Git from finding
# the parent repository while applying patches or identifying the source tree.
export GIT_CEILING_DIRECTORIES="$out"
(
    cd "$out/nuttx"
    # Apply the product patch series in its declared order. The browser port
    # supplies its own host entropy backend instead of the Linux SIM one.
    python3 -c 'import json,sys; print("\n".join(json.load(open(sys.argv[1]))["nuttx"]["patches"]))' "$root/upstream/build-patches.json" |
    while IFS= read -r name; do
        case "$name" in 0092-*) continue ;; esac
        git apply --whitespace=error "$root/upstream/nuttx/patches/$name"
    done
    patch -p1 < "$port_source/nuttx.patch"
)
port="$out/nuttx/arch/sim/src/sim"
config="$out/nuttx/boards/sim/sim/sim/configs/wasm-app"
mkdir -p "$config"
cp "$fixture/defconfig" "$config/defconfig"
# The fixture supplies its own native devices and application entry.
source "$fixture/native.sh"
cp "$port_source/rename.py" "$out/rename.py"

# Configure with the native tools, then select the new simulated CPU.
cd "$out/nuttx"
host=-l
[[ $(uname -s) != Darwin ]] || host=-m
bash tools/configure.sh "$host" sim:wasm-app KCONFIG_OLDDEFCONFIG=olddefconfig
kconfig-tweak --file .config --disable CONFIG_HOST_LINUX --disable CONFIG_HOST_MACOS \
    --disable CONFIG_HOST_ARM64 --disable CONFIG_HOST_X86_64 \
    --enable CONFIG_HOST_OTHER --enable CONFIG_HOST_WASM
make olddefconfig KCONFIG_OLDDEFCONFIG=olddefconfig
cc=$(command -v emcc)
ar=$(command -v emar)
# Emscripten's LLVM tools are one directory above the emcc driver directory.
llvm_bin=$(cd "$(dirname "$cc")/../bin" && pwd)
export PATH="$llvm_bin:$PATH"
make_args=("CC=$cc" "CXX=$(command -v em++)" "CPP=$cc -E -P -x c" LD=wasm-ld "AR=$ar rcs" NM=llvm-nm OBJCOPY=llvm-objcopy KCONFIG_OLDDEFCONFIG=olddefconfig)
make context "${make_args[@]}"
mkdir "$out/context"
make -C "$out/nuttx/arch/sim/src" -f Makefile -f "$root/tools/build/nuttx/native-context.mk" nxrs-native-context \
    "${make_args[@]}" "TOPDIR=$out/nuttx" "APPDIR=$out/apps" "EXTRAFLAGS=-D__KERNEL__" "NXRS_NATIVE_CONTEXT_DIR=$out/context"

# Build a private Rust SDK. Only this copy receives the existing NXRS patches
# plus the two WASM architecture cfg changes and wchar_t selection.
rustc=$(rustup which --toolchain 1.100.0 rustc)
sysroot=$("$rustc" --print sysroot)
sdk="$out/rust-sdk"
mkdir -p "$sdk/lib/rustlib/src/rust"
cp -R "$sysroot/lib/rustlib/src/rust/library" "$sdk/lib/rustlib/src/rust/"
host_target=$("$rustc" -vV | sed -n 's/^host: //p')
ln -s "$sysroot/lib/rustlib/$host_target" "$sdk/lib/rustlib/$host_target"
python3 "$port_source/prepare.py" "$root" "$out" "$fixture" "$port_source" "$rustc"
for patch in 0002-nuttx-parker 0014-current-nuttx-parker-selection 0007-nuttx-bounded-channel 0010-unbounded-operation-boundaries 0011-rendezvous-operation-boundaries 0015-current-nuttx-fd-sanitization 0016-current-nuttx-sigign; do
    (cd "$sdk" && patch -p1 < "$root/upstream/rust-std/patches/$patch.patch")
done
library="$sdk/lib/rustlib/src/rust/library"
(cd "$library" && patch -p1 < "$root/upstream/rust-std/patches/0001-native-pollfd-initialization.patch")
for patch in 0003-nuttx-sockaddr-alignment 0005-current-nuttx-pollfd-abi 0006-current-nuttx-directory-inode-abi 0005-nuttx-pi-holder-capacity; do
    (cd "$library/libc-nuttx" && patch -p1 < "$root/upstream/libc/patches/$patch.patch")
done
# libc 0.2.189 added fcntl declarations immediately above the old flags;
# reuse the existing open-flags patch with its three context lines relaxed.
(cd "$library/libc-nuttx" && patch -F 3 -p1 < "$root/upstream/libc/patches/0004-nuttx-open-flags.patch")
cp "$library/std/src/sys/sync/mpmc/nuttx/ffi/lock.c" "$port/sim_wasm_std_lock.c"

# This fixture reuses the SDK's real profile/catalogue and native resource preparation.
CARGO_TARGET_DIR="$out/prepare/target" cargo +1.100.0 run --manifest-path "$out/prepare/Cargo.toml" --release -- "$root" "$out" "$profile" "$@"
export NXRS_SDK_ROOT="$root" NXRS_PLATFORM="$profile"
export NXRS_RESOLVED_PROFILE="$out/resolved-profile.json" NXRS_PREPARED_CONFIGURATION="$(cat "$out/configuration.path")"
export NXRS_NUTTX_NATIVE_CONFIG="$out/native-context.json" NXRS_NUTTX_PREPARED_RESOURCES="$out/native-resources" NXRS_NUTTX_INCLUDE="$out/nuttx/include"
export RUSTC="$out/rustc-probe" RUSTC_BOOTSTRAP=1 RUSTFLAGS='-C panic=immediate-abort -Z unstable-options'
CARGO_TARGET_DIR="$out/app/target" cargo +1.100.0 build --manifest-path "$out/app/Cargo.toml" --release -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size \
    -Zjson-target-spec --target "$out/wasm32-nuttx-sim.json"
make -j8 "${make_args[@]}" "WASM_SIM_FIXTURE_SRCS=$fixture_sources sim_wasm_std_lock.c" \
    "WASM_SIM_HOST_SRCS=$fixture_host_sources" "EXTRAFLAGS=$fixture_flags" "WASM_SIM_RENAME=$out/rename.py" \
    "WASM_APP_LIBS=$out/app/target/wasm32-nuttx-sim/release/libnxrs_sim_firmware.a"
