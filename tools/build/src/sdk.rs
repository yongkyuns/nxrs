//! Prepare a private SDK using pinned inputs and reviewed source patches.
use crate::{archive, hash, output, read, source, write_json, Result};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
const LIBRARY: &str = "lib/rustlib/src/rust/library";
const LIBC_POSIX_PATCH: &str = "libc-nuttx-posix.patch";
const LIBC_POSIX_DIFF: &[u8] = include_bytes!("../../../upstream/libc/patches/0008-nuttx-posix-clock-scheduler-syslog.patch");
const CHANNEL_BRIDGE: &str = "lib/rustlib/src/rust/library/std/src/sys/sync/mpmc/nuttx/ffi/lock.c";
const BACKTRACE: &str = "std/src/sys/backtrace.rs";
const BACKTRACE_ORIGINAL: &str = "858a95882b39f5ded076135e54f7731a34b428e8";
const BACKTRACE_PATCHED: &str = "444af64ad4e1d390093ca653cda58b0fc012c33b";
const BACKTRACE_PATCH: &str = "std-trace-only-backtrace.patch";
const BACKTRACE_DIFF: &[u8] =
    include_bytes!("../../../upstream/rust-std/patches/0018-trace-only-backtrace-no-cwd.patch");
const FLOAT_FORMAT: &str = "core/src/fmt/float.rs";
const FLOAT_FORMAT_ORIGINAL: &str = "bb70e59f960ede226def487fd4b4c8c7da8cacf0";
const FLOAT_FORMAT_PATCHED: &str = "5ceae6e2cd0cc7cad41f6a22bc80ab5014b56f35";
const FLOAT_FORMAT_PATCH: &str = "std-bounded-fixed-precision.patch";
const FLOAT_FORMAT_DIFF: &[u8] =
    include_bytes!("../../../upstream/rust-std/patches/0020-nuttx-bounded-fixed-precision.patch");
const ALLOC_FAILURE: &str = "alloc/src/alloc.rs";
const ALLOC_FAILURE_PATCH: &str = "std-immediate-allocation-failure.patch";
const ALLOC_FAILURE_DIFF: &[u8] = include_bytes!(
    "../../../upstream/rust-std/patches/0019-nuttx-immediate-allocation-failure.patch"
);

/// Use the prepared NuttX libc for ordinary Cargo dependencies as well as std.
pub fn libc_override_config(sysroot: &Path) -> Result<String> {
    let libc = sysroot.join(LIBRARY).join("libc-nuttx");
    let path = libc.to_str().ok_or("prepared libc path must be UTF-8")?;
    Ok(format!(
        "paths=[{}]",
        serde_json::to_string(path).map_err(|e| e.to_string())?
    ))
}

fn allocation_blobs(sdk: &str) -> (&'static str, &'static str) {
    if sdk == "esp-1.100.0.0" {
        (
            "2174c7df32fcd22f56a3efdddd3dc3b4a403b3cf",
            "e6cc1886e5c728149b97e7a2c9aa6ece79ae3fcd",
        )
    } else {
        (
            "1bb17abbe661e561121cb9abd5256f97405e1588",
            "3bc96a38a2bc425b106d641a85d4fa1cec7749d7",
        )
    }
}

fn blob(path: &Path) -> Result<String> {
    // Hash exact bytes without Git path conversion or checkout filters. Rust
    // can open canonical Windows paths that Git for Windows cannot accept.
    let source = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(output(
        Command::new("git")
            .args(["hash-object", "--stdin"])
            .stdin(source),
    )?
    .trim()
    .into())
}
fn expect(path: &Path, expected: &str) -> Result<()> {
    if blob(path)? != expected {
        return Err(format!(
            "unexpected SDK source; refuse drift/reapplication: {}",
            path.display()
        ));
    }
    Ok(())
}
pub fn apply_dependency_patch(source: &Path, patch: &Path, out: &Path, name: &str) -> Result<()> {
    source::patch(source, patch)?;
    fs::copy(patch, out.join(name)).map_err(|e| e.to_string())?;
    Ok(())
}
struct SdkInputs {
    files: Vec<(&'static str, &'static str)>,
    version: &'static str,
    locked_version: &'static str,
    checksum: &'static str,
    libc_blob: &'static str,
    selector_patch: &'static str,
    current: bool,
    upstream_poll: bool,
}

fn inputs(sdk: &str) -> Result<SdkInputs> {
    let current = matches!(sdk, "esp-1.100.0.0" | "nightly-2026-11-26");
    let (unix, socket, selector, version, locked_version, checksum, selector_patch) = match sdk {
        "esp-1.90.0.0" => (
            "ba9e14b8009cd918cd9681dabe518ebf3c3a0a3a",
            "cc111f3521bc1516db00b69c510436060da844f8",
            "f4d8fa0a58c11b3a97c2492462119f94726a2e9a",
            "0.2.174",
            "0.2.174",
            "1171693293099992e19cddea4e8b849964e9846f4acee11b3948bcc337be8776",
            "0008-esp-nuttx-parker-selection.patch",
        ),
        "nightly-2025-09-15" => (
            "dd1059fe04a2daf0b4ce610f380813417642f48f",
            "8216f8d2fd58294cf777fffbf41951869695fc22",
            "b9fb27b4eef2d48a7c8a556a2008f07986b949b3",
            "0.2.175",
            "0.2.175",
            "6a82ae493e598baaea5209805c49bbf2ea7de956d50d7da0da1164f9c6d28543",
            "0009-nightly-nuttx-parker-selection.patch",
        ),
        "esp-1.100.0.0" => (
            "e4a18794f78235762fa13e9145316ee783f457c7",
            "15e9dc2c7cc9df9b791bef6bab8ddaa9785df7fb",
            "f1385ef7bdde6be466cac2d0539da35c452ddb42",
            "0.2.191",
            "0.2.189",
            "65cd87c9a6d60536580b316ad985726104730a5151c99845f2490428ef91240a",
            "0014-current-nuttx-parker-selection.patch",
        ),
        "nightly-2026-11-26" => (
            "9b6eec8e322b82000b8d04dda30f703220a2f5d1",
            "9c8b9e6f3a2e6dbd0e9eb0e1cf202089277c28ad",
            "dffa0ade947ee12b5f694c4ec20ee9f05d52b8f9",
            "0.2.191",
            "0.2.191",
            "65cd87c9a6d60536580b316ad985726104730a5151c99845f2490428ef91240a",
            "0014-current-nuttx-parker-selection.patch",
        ),
        _ => return Err("unsupported NuttX Rust SDK".into()),
    };
    let mut spec = SdkInputs {
        files: vec![
            (
                "std/src/rt.rs",
                if current {
                    "35d17d56ddd493c06676ca69f22e410a195a05f4"
                } else {
                    "b3f3b301e3db6ff8596b8e637ebad49e22b44515"
                },
            ),
            ("std/src/sys/sync/thread_parking/mod.rs", selector),
            (
                "std/src/sync/mpmc/mod.rs",
                if current {
                    "a34eabbccb1fc39b82393c62720b6d923c3a1fd0"
                } else {
                    "673033034eff5cb4b657dcfd7ddc2ae93b26da0a"
                },
            ),
            (
                "std/src/sync/mpmc/list.rs",
                "050f26b097a0ef14ecbe26ca1b72f461f55dfe91",
            ),
            (
                "std/src/sync/mpmc/zero.rs",
                if current {
                    "4f645e16fbb6fd790d4a3218fa0cf8307becaeb6"
                } else {
                    "f1ecf80fcb9f6f65e29bcb21529b8847f43a8139"
                },
            ),
            ("std/src/sys/pal/unix/mod.rs", unix),
            ("std/src/sys/net/connection/socket/unix.rs", socket),
        ],
        version,
        locked_version,
        checksum,
        selector_patch,
        current,
        libc_blob: if current {
            "4970511599f7da3ab4b9ab7c24fd09b586197454"
        } else {
            "69732d845b400e9b8781724d5a9dc3d5f3856913"
        },
        // The current nightly already zero-initializes the complete pollfd.
        upstream_poll: sdk == "nightly-2026-11-26",
    };
    // The two current SDKs share this exact source. Legacy comparison SDKs
    // retain their frozen patch set and are not relabeled as hardened.
    if current {
        spec.files.push((BACKTRACE, BACKTRACE_ORIGINAL));
        spec.files.push((ALLOC_FAILURE, allocation_blobs(sdk).0));
        spec.files.push((FLOAT_FORMAT, FLOAT_FORMAT_ORIGINAL));
    }
    Ok(spec)
}

pub fn prepare(root: &Path, source: &Path, out: &Path, sdk: &str) -> Result<PathBuf> {
    let spec = inputs(sdk)?;
    let (files, version, checksum) = (spec.files, spec.version, spec.checksum);
    for &(path, expected) in &files {
        expect(&source.join(LIBRARY).join(path), expected)?;
    }
    let created = [
        (
            "std/src/sys/sync/thread_parking/nuttx.rs",
            "std-parker.patch",
        ),
        (
            "std/src/sys/sync/mpmc/nuttx/mod.rs",
            "std-bounded-channel.patch",
        ),
        (
            "std/src/sys/sync/mpmc/nuttx/ffi/lock.c",
            "std-bounded-channel.patch",
        ),
    ];
    for (path, _) in created {
        if source.join(LIBRARY).join(path).symlink_metadata().is_ok() {
            return Err(format!("unexpected existing SDK native source: {path}"));
        }
    }
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let destination = out.join("toolchain");
    source::copy_tree(source, &destination)?;
    let library = destination.join(LIBRARY);
    if library
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_symlink()
    {
        fs::remove_file(&library).map_err(|e| e.to_string())?;
        source::copy_tree(
            &source
                .join(LIBRARY)
                .canonicalize()
                .map_err(|e| e.to_string())?,
            &library,
        )?;
    }
    let destination = destination.canonicalize().map_err(|e| e.to_string())?;
    if !library
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(&destination)
    {
        return Err("SDK library escaped private copy".into());
    }
    let mut records = vec![];
    for &(path, expected) in &files {
        let selected = library.join(path);
        if !selected
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(&destination)
        {
            return Err("SDK source symlink escaped private copy".into());
        }
        let patches = match path {
            BACKTRACE => vec![("0018-trace-only-backtrace-no-cwd.patch", BACKTRACE_PATCH)],
            FLOAT_FORMAT => vec![("0020-nuttx-bounded-fixed-precision.patch", FLOAT_FORMAT_PATCH)],
            ALLOC_FAILURE => vec![(
                "0019-nuttx-immediate-allocation-failure.patch",
                ALLOC_FAILURE_PATCH,
            )],
            "std/src/rt.rs" => vec![(
                if spec.current {
                    "0013-current-nuttx-main-thread-once.patch"
                } else {
                    "0012-nuttx-main-thread-once.patch"
                },
                "std-main-thread-once.patch",
            )],
            "std/src/sys/sync/thread_parking/mod.rs" => vec![
                ("0002-nuttx-parker.patch", "std-parker.patch"),
                (spec.selector_patch, "std-parker-selection.patch"),
            ],
            "std/src/sync/mpmc/mod.rs" => vec![(
                "0007-nuttx-bounded-channel.patch",
                "std-bounded-channel.patch",
            )],
            "std/src/sync/mpmc/list.rs" => vec![(
                "0010-unbounded-operation-boundaries.patch",
                "std-unbounded-boundaries.patch",
            )],
            "std/src/sync/mpmc/zero.rs" => vec![(
                "0011-rendezvous-operation-boundaries.patch",
                "std-rendezvous-boundaries.patch",
            )],
            "std/src/sys/pal/unix/mod.rs" => vec![
                (
                    if spec.current {
                        "0015-current-nuttx-fd-sanitization.patch"
                    } else {
                        "0003-nuttx-fd-sanitization.patch"
                    },
                    "std-fd-sanitization.patch",
                ),
                (
                    if spec.current {
                        "0016-current-nuttx-sigign.patch"
                    } else {
                        "0004-nuttx-sigign.patch"
                    },
                    "std-sigign.patch",
                ),
            ],
            _ if spec.upstream_poll => vec![],
            _ => vec![(
                "0001-native-pollfd-initialization.patch",
                "std-pollfd-init.patch",
            )],
        };
        for (patch, name) in &patches {
            let base = if *name == "std-pollfd-init.patch" {
                &library
            } else {
                &destination
            };
            apply_dependency_patch(
                base,
                &root.join("upstream/rust-std/patches").join(patch),
                out,
                name,
            )?;
        }
        expect(&source.join(LIBRARY).join(path), expected)?;
        records.push(json!({"source_path":format!("{LIBRARY}/{path}"),"original_blob":expected,"patched_blob":blob(&selected)?,"patches":patches.iter().map(|(_,name)|name).collect::<Vec<_>>()}));
    }
    for (path, patch) in created {
        records.push(json!({"source_path":format!("{LIBRARY}/{path}"),"original_blob":null,"patched_blob":blob(&library.join(path))?,"patches":[patch]}));
    }
    let native_sources =
        [json!({"path":CHANNEL_BRIDGE,"sha256":hash(&destination.join(CHANNEL_BRIDGE))?})];
    let cache = root
        .join("target/build-sources")
        .join(format!("libc-{version}.crate"));
    crate::fetch_bounded(
        &format!("https://static.crates.io/crates/libc/libc-{version}.crate"),
        checksum,
        2_000_000,
        None,
        &cache,
    )?;
    let unpack = library.join(format!("libc-{version}"));
    archive::compressed("gzip", &cache, &unpack, 10000, 128 * 1024 * 1024)?;
    let vendored = library.join("libc-nuttx");
    fs::rename(unpack, &vendored).map_err(|e| e.to_string())?;
    let nuttx = vendored.join("src/unix/nuttx/mod.rs");
    let original_blob = spec.libc_blob;
    expect(&nuttx, original_blob)?;
    let unix = vendored.join("src/unix/mod.rs");
    let original_unix = blob(&unix)?;
    let (mut flags_blob, mut poll_blob, mut directory_blob) =
        (String::new(), String::new(), String::new());
    let mut wchar_sources = vec![];
    let mut synchronization_sources = vec![];
    let mut patches = vec![];
    let mut libc_patches = vec![(
        "0003-nuttx-sockaddr-alignment.patch",
        "libc-sockaddr-storage.patch",
    )];
    if spec.current {
        // libc 0.2.191 already has all NuttX 13.1 open flags. Its source
        // hash and the compiled ABI gate verify that upstream replacement.
        libc_patches.extend([
            (
                "0005-current-nuttx-pollfd-abi.patch",
                "libc-nuttx-poll.patch",
            ),
            (
                "0006-current-nuttx-directory-inode-abi.patch",
                "libc-nuttx-directory.patch",
            ),
            ("0007-nuttx-xtensa-wchar.patch", "libc-nuttx-wchar.patch"),
            ("0008-nuttx-posix-clock-scheduler-syslog.patch", LIBC_POSIX_PATCH),
        ]);
    } else {
        libc_patches.extend([
            (
                "0004-nuttx-open-flags.patch",
                "libc-nuttx-13-open-flags.patch",
            ),
            ("0001-nuttx-pollfd-abi.patch", "libc-nuttx-poll.patch"),
            (
                "0002-nuttx-directory-inode-abi.patch",
                "libc-nuttx-directory.patch",
            ),
        ]);
    }
    libc_patches.push((
        "0005-nuttx-pi-holder-capacity.patch",
        "libc-nuttx-pi-holder-capacity.patch",
    ));
    for (patch, name) in libc_patches {
        if name == "libc-nuttx-poll.patch" {
            flags_blob = blob(&nuttx)?;
        }
        let before = blob(&nuttx)?;
        apply_dependency_patch(
            &vendored,
            &root.join("upstream/libc/patches").join(patch),
            out,
            name,
        )?;
        if name == "libc-nuttx-13-open-flags.patch" {
            flags_blob = blob(&nuttx)?;
        }
        if name == "libc-nuttx-poll.patch" {
            poll_blob = blob(&nuttx)?;
        }
        if name == "libc-nuttx-directory.patch" {
            directory_blob = blob(&nuttx)?;
        }
        if name == "libc-nuttx-wchar.patch" {
            wchar_sources.push(json!({"path":"src/unix/nuttx/mod.rs", "original_blob":before, "patched_blob":blob(&nuttx)?, "xtensa_type":"u16"}));
        }
        if name == "libc-nuttx-pi-holder-capacity.patch" {
            synchronization_sources.push(json!({"path":"src/unix/nuttx/mod.rs", "original_blob":before, "patched_blob":blob(&nuttx)?}));
        }
        patches.push(name);
    }
    apply_dependency_patch(
        &destination,
        &root
            .join("upstream/rust-std/patches")
            .join(if spec.current {
                "0017-current-nuttx-libc-override.patch"
            } else if sdk == "esp-1.90.0.0" {
                "0005-nuttx-libc-override.patch"
            } else {
                "0006-nightly-nuttx-libc-override.patch"
            }),
        out,
        "std-libc-override.patch",
    )?;
    patches.push("std-libc-override.patch");
    let lock = library.join("Cargo.lock");
    let before = rewrite_lock(&destination, &lock, spec.locked_version, version)?;
    // Record a conventional, reviewable diff as well as the final source hashes.
    let original = out.join(".library-lock-original");
    fs::write(&original, &before).map_err(|e| e.to_string())?;
    let diff = Command::new("diff")
        .args([
            "-u",
            "--label",
            "a/lib/rustlib/src/rust/library/Cargo.lock",
            "--label",
            "b/lib/rustlib/src/rust/library/Cargo.lock",
        ])
        .arg(&original)
        .arg(&lock)
        .output()
        .map_err(|e| e.to_string())?;
    fs::remove_file(original).map_err(|e| e.to_string())?;
    if diff.status.code() != Some(1) {
        return Err("expected an explicit libc lockfile change".into());
    }
    fs::write(out.join("std-libc-lock.patch"), diff.stdout).map_err(|e| e.to_string())?;
    patches.push("std-libc-lock.patch");
    let mut patchset = serde_json::Map::new();
    for name in patches.iter().copied().chain(records.iter().flat_map(|r| {
        r["patches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
    })) {
        patchset.insert(name.into(), json!(hash(&out.join(name))?));
    }
    write_json(
        &out.join("std-patch.json"),
        &json!({"mode":"nuttx-parker-fcntl-sigign-and-libc-socket-align","sdk":sdk,"files":records,"main_thread_initialization":"nuttx-image-once","bounded_channel_backend":"native-transaction-v1","native_sources":native_sources,"libc":{"libc_version":version,"crate_sha256":checksum,"upstream_locked_version":spec.locked_version,"source_blob":original_blob,"patched_blob":blob(&nuttx)?,"alignment":8,"open_flags_abi":"nuttx-13.1","path":format!("{LIBRARY}/libc-nuttx"),"pollfd_abi":"nuttx-13.1","directory_abi":"nuttx-13.1","synchronization_abi":"nuttx-13.1-embedded-pi-holder","patches":patches,"poll_sources":[{"path":"src/unix/mod.rs","original_blob":original_unix,"patched_blob":blob(&unix)?},{"path":"src/unix/nuttx/mod.rs","original_blob":flags_blob,"patched_blob":poll_blob}],"directory_sources":[{"path":"src/unix/nuttx/mod.rs","original_blob":poll_blob,"patched_blob":directory_blob}],"wchar_sources":wchar_sources,"synchronization_sources":synchronization_sources},"patchset_sha256":patchset,"startup_sig_ign":0,"libc_sockaddr_storage_alignment":8,"installed_toolchain_unchanged":true}),
    )?;
    Ok(destination)
}
/// Require the exact reviewed source and patch, including when a shared SDK
/// bypasses preparation.
fn validate_reviewed_patch(
    sysroot: &Path,
    receipt: &Path,
    sdk: &str,
    path: &str,
    blobs: (&str, &str),
    patch: (&str, &[u8]),
) -> Result<()> {
    let ledger = crate::read_json(receipt)?;
    let path = format!("{LIBRARY}/{path}");
    let expected = json!({"source_path":path,"original_blob":blobs.0,
        "patched_blob":blobs.1,"patches":[patch.0]});
    let records = ledger["files"]
        .as_array()
        .ok_or("missing SDK source ledger")?;
    let selected = records
        .iter()
        .filter(|r| r["source_path"] == path)
        .collect::<Vec<_>>();
    let patch_hash = crate::hash_bytes(patch.1);
    if ledger["sdk"] != sdk
        || selected != [&expected]
        || ledger["patchset_sha256"][patch.0] != patch_hash
        || hash(&receipt.parent().ok_or("SDK receipt parent")?.join(patch.0))? != patch_hash
    {
        return Err(format!(
            "stale or unverified SDK patch {}; prepare a fresh private SDK",
            patch.0
        ));
    }
    let root = sysroot.canonicalize().map_err(|e| e.to_string())?;
    let source = root.join(path).canonicalize().map_err(|e| e.to_string())?;
    if !source.starts_with(&root) {
        return Err("SDK source escaped its private copy".into());
    }
    expect(&source, blobs.1)
}

pub fn validate_application(
    sysroot: &Path,
    receipt: &Path,
    manifest: &Path,
    sdk: &str,
) -> Result<()> {
    let ledger = crate::read_json(receipt)?;
    if inputs(sdk)?.current {
        validate_reviewed_patch(
            sysroot,
            receipt,
            sdk,
            BACKTRACE,
            (BACKTRACE_ORIGINAL, BACKTRACE_PATCHED),
            (BACKTRACE_PATCH, BACKTRACE_DIFF),
        )?;
        validate_reviewed_patch(
            sysroot,
            receipt,
            sdk,
            ALLOC_FAILURE,
            allocation_blobs(sdk),
            (ALLOC_FAILURE_PATCH, ALLOC_FAILURE_DIFF),
        )?;
        validate_reviewed_patch(
            sysroot,
            receipt,
            sdk,
            FLOAT_FORMAT,
            (FLOAT_FORMAT_ORIGINAL, FLOAT_FORMAT_PATCHED),
            (FLOAT_FORMAT_PATCH, FLOAT_FORMAT_DIFF),
        )?;
        let expected = crate::hash_bytes(LIBC_POSIX_DIFF);
        let patch = receipt.parent().ok_or("SDK receipt parent")?.join(LIBC_POSIX_PATCH);
        if ledger["patchset_sha256"][LIBC_POSIX_PATCH] != expected || hash(&patch)? != expected {
            return Err("stale or unverified NuttX libc POSIX patch; prepare a fresh private SDK".into());
        }
        let libc = sysroot.join(LIBRARY).join("libc-nuttx");
        expect(&libc.join("src/unix/nuttx/mod.rs"), ledger["libc"]["patched_blob"].as_str().ok_or("missing NuttX libc source hash")?)?;
        let unix = ledger["libc"]["poll_sources"].as_array().and_then(|sources| sources.iter().find(|source| source["path"] == "src/unix/mod.rs")).and_then(|source| source["patched_blob"].as_str()).ok_or("missing Unix libc source hash")?;
        expect(&libc.join("src/unix/mod.rs"), unix)?;
    }
    let marker = sysroot.join("nxrs-std-comparison.json");
    let Some(comparison) = ledger.get("comparison") else {
        if marker.symlink_metadata().is_ok() || ledger["mode"] == "fixture-comparison" {
            return Err("comparison SDK is missing its qualification receipt".into());
        }
        return Ok(());
    };
    let fields = [
        "schema",
        "candidate",
        "id",
        "fixture_manifest",
        "fixture_manifest_sha256",
        "production_qualified",
        "baseline_receipt_sha256",
        "sources",
    ];
    let object = comparison
        .as_object()
        .ok_or("malformed SDK comparison metadata")?;
    if object.len() != fields.len()
        || fields.iter().any(|key| !object.contains_key(*key))
        || comparison["schema"] != 1
        || comparison["production_qualified"] != false
        || ledger["mode"] != "nuttx-parker-fcntl-sigign-and-libc-socket-align"
        || !matches!(
            comparison["candidate"].as_str(),
            Some("baseline" | "upstream-queue" | "pthread-parker-init" | "no-outlining")
        )
    {
        return Err("unknown or malformed SDK comparison metadata".into());
    }
    let digest = |value: &serde_json::Value| {
        value.as_str().is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    };
    for field in ["id", "fixture_manifest_sha256", "baseline_receipt_sha256"] {
        if !digest(&comparison[field]) {
            return Err(format!("invalid SDK comparison {field}"));
        }
    }
    let mut identity = comparison.clone();
    identity.as_object_mut().unwrap().remove("id");
    if comparison["id"]
        != crate::hash_bytes(&serde_json::to_vec(&identity).map_err(|e| e.to_string())?)
        || crate::read_json(&marker)? != *comparison
    {
        return Err("SDK comparison identity/marker mismatch".into());
    }
    let manifest = manifest.canonicalize().map_err(|e| e.to_string())?;
    if comparison["fixture_manifest"].as_str() != manifest.to_str()
        || comparison["fixture_manifest_sha256"] != hash(&manifest)?
        || crate::profile::manifest(&manifest)?.pointer("/package/metadata/nxrs/qualification-only")
            != Some(&json!(true))
    {
        return Err("comparison SDK requires its exact qualification-only manifest".into());
    }
    let entries = comparison["sources"]
        .as_array()
        .ok_or("comparison SDK sources must be an array")?;
    if entries.is_empty() {
        return Err("comparison SDK requires source evidence".into());
    }
    let root = sysroot.canonicalize().map_err(|e| e.to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    for entry in entries {
        let object = entry.as_object().ok_or("malformed SDK comparison source")?;
        let path = Path::new(
            entry["path"]
                .as_str()
                .ok_or("missing SDK comparison source path")?,
        );
        if object.len() != 3
            || !object.contains_key("before_sha256")
            || !object.contains_key("after_sha256")
            || path.as_os_str().is_empty()
            || path
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || !seen.insert(path.to_owned())
            || (!entry["before_sha256"].is_null() && !digest(&entry["before_sha256"]))
            || (!entry["after_sha256"].is_null() && !digest(&entry["after_sha256"]))
            || (entry["before_sha256"].is_null() && entry["after_sha256"].is_null())
        {
            return Err("malformed or duplicate SDK comparison source".into());
        }
        let source = root.join(path);
        if entry["after_sha256"].is_null() {
            if source.symlink_metadata().is_ok() {
                return Err("removed comparison SDK source is still present".into());
            }
        } else {
            let source = source.canonicalize().map_err(|e| e.to_string())?;
            if !source.starts_with(&root) || entry["after_sha256"] != hash(&source)? {
                return Err("comparison SDK source escaped or changed".into());
            }
        }
    }
    Ok(())
}

/// SDK-owned header bindings join the existing native helper build automatically.
/// Cached older SDKs have no native additions; a new backend requires its ledger.
pub fn native_sources(sysroot: &Path, receipt: &Path) -> Result<Vec<PathBuf>> {
    let ledger = crate::read_json(receipt)?;
    let Some(entries) = ledger.get("native_sources") else {
        if sysroot.join(CHANNEL_BRIDGE).exists() {
            return Err("native SDK binding is missing its source ledger".into());
        }
        return Ok(vec![]);
    };
    let entries = entries
        .as_array()
        .ok_or("SDK native_sources must be an array")?;
    let root = sysroot.canonicalize().map_err(|e| e.to_string())?;
    let mut sources = vec![];
    for entry in entries {
        let path = Path::new(
            entry["path"]
                .as_str()
                .ok_or("SDK native source path missing")?,
        );
        if path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err("SDK native source path must stay relative to its sysroot".into());
        }
        let source = root.join(path).canonicalize().map_err(|e| e.to_string())?;
        if !source.starts_with(&root) || source.extension().is_none_or(|s| s != "c") {
            return Err("SDK native source escaped its sysroot or is not C".into());
        }
        if entry["sha256"].as_str() != Some(hash(&source)?.as_str()) {
            return Err("SDK native source digest mismatch".into());
        }
        sources.push(source);
    }
    if sysroot.join(CHANNEL_BRIDGE).exists()
        && !sources.contains(
            &sysroot
                .join(CHANNEL_BRIDGE)
                .canonicalize()
                .map_err(|e| e.to_string())?,
        )
    {
        return Err("SDK channel binding is missing from its source ledger".into());
    }
    Ok(sources)
}

fn rewrite_lock(
    private: &Path,
    lock: &Path,
    locked_version: &str,
    version: &str,
) -> Result<String> {
    if !lock
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(private)
    {
        return Err("SDK lockfile symlink escaped private copy".into());
    }
    let before = read(lock)?;
    fs::write(lock, local_libc_lock(&before, locked_version, version)?)
        .map_err(|e| e.to_string())?;
    Ok(before)
}
fn local_libc_lock(text: &str, locked_version: &str, version: &str) -> Result<String> {
    let mut result = String::new();
    let mut found = 0;
    for (index, block) in text.split("[[package]]").enumerate() {
        if index != 0 {
            result.push_str("[[package]]");
        }
        if block.contains(&format!(
            "name = \"libc\"\nversion = \"{locked_version}\"\n"
        )) {
            found += 1;
            for line in block.split_inclusive('\n') {
                if line.starts_with("version = ") {
                    result.push_str(&format!("version = \"{version}\"\n"));
                } else if !line.starts_with("source = ") && !line.starts_with("checksum = ") {
                    result.push_str(line);
                }
            }
        } else {
            result.push_str(block);
        }
    }
    if found != 1 {
        return Err("expected exactly one locked libc package".into());
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;

    const BACKTRACE_SOURCE: &str =
        include_str!("../../../tests/nuttx-std/backtrace/upstream-backtrace.rs");

    #[test]
    fn trace_only_backtrace_skips_cwd_and_preserves_symbolized_and_miri_selection() {
        // Apply the real source patch and execute its initializer, including an
        // original-source negative control. The seam observes filesystem access;
        // it does not stand in for the target unwinder or whole panic path.
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let source = temp.0.join(LIBRARY).join(BACKTRACE);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, BACKTRACE_SOURCE).unwrap();
        expect(&source, BACKTRACE_ORIGINAL).unwrap();
        let patch = temp.0.join("input.patch");
        fs::write(&patch, BACKTRACE_DIFF).unwrap();
        apply_dependency_patch(&temp.0, &patch, &temp.0, BACKTRACE_PATCH).unwrap();
        expect(&source, BACKTRACE_PATCHED).unwrap();
        assert!(source::patch(&temp.0, &patch).is_err());
        let patched = read(&source).unwrap();
        let initializer = regex::Regex::new(r"(?s)let cwd = .*?;\n").unwrap();
        let dependencies = r#"
use std::path::PathBuf;
mod env {
    use std::{io, path::PathBuf, sync::atomic::{AtomicUsize, Ordering}};
    pub static CALLS: AtomicUsize = AtomicUsize::new(0);
    pub fn current_dir() -> io::Result<PathBuf> {
        CALLS.fetch_add(1, Ordering::Relaxed);
        Ok(PathBuf::from("cwd-sentinel"))
    }
}
fn main() {
    for call in 1..=2 {
        let cwd = selected_cwd();
        let expected_calls = if cfg!(expected_cwd) { call } else { 0 };
        assert_eq!(env::CALLS.load(std::sync::atomic::Ordering::Relaxed), expected_calls,
                   "unexpected working-directory query");
        assert_eq!(cwd, if cfg!(expected_cwd) { Some(PathBuf::from("cwd-sentinel")) } else { None });
    }
}
"#;
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        for (name, text, raw, miri, expected_cwd, pass) in [
            ("raw", patched.as_str(), true, false, false, true),
            ("symbolized", patched.as_str(), false, false, true, true),
            ("miri", patched.as_str(), false, true, false, true),
            ("raw-miri", patched.as_str(), true, true, false, true),
            ("regression", BACKTRACE_SOURCE, true, false, false, false),
        ] {
            let input = temp.0.join(format!("{name}.rs"));
            let binary = temp
                .0
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            fs::write(
                &input,
                format!(
                    "{dependencies}\nfn selected_cwd() -> Option<PathBuf> {{ {} cwd }}\n",
                    initializer.find(text).unwrap().as_str()
                ),
            )
            .unwrap();
            let mut compiler = Command::new(&rustc);
            compiler.arg(&input).args(["--edition=2021", "-Adead_code"]);
            for (enabled, cfg) in [
                (raw, "feature=\"backtrace-trace-only\""),
                (miri, "miri"),
                (expected_cwd, "expected_cwd"),
            ] {
                if enabled {
                    compiler.args(["--cfg", cfg]);
                }
            }
            crate::run(compiler.arg("-o").arg(&binary)).unwrap();
            let result = Command::new(&binary).output().unwrap();
            assert_eq!(
                result.status.success(),
                pass,
                "{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            if !pass {
                assert!(
                    String::from_utf8_lossy(&result.stderr)
                        .contains("unexpected working-directory query")
                );
            }
        }
    }

    #[test]
    fn shared_current_sdk_requires_the_reviewed_backtrace_source_and_receipt() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("sdk");
        let source = root.join(LIBRARY).join(BACKTRACE);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, BACKTRACE_SOURCE).unwrap();
        let patch = temp.0.join("input.patch");
        fs::write(&patch, BACKTRACE_DIFF).unwrap();
        apply_dependency_patch(&root, &patch, &temp.0, BACKTRACE_PATCH).unwrap();
        let patched = read(&source).unwrap();
        let receipt = temp.0.join("std-patch.json");
        let record = json!({"source_path":format!("{LIBRARY}/{BACKTRACE}"),
            "original_blob":BACKTRACE_ORIGINAL,"patched_blob":BACKTRACE_PATCHED,"patches":[BACKTRACE_PATCH]});
        for sdk in ["esp-1.100.0.0", "nightly-2026-11-26"] {
            let validate = || {
                validate_reviewed_patch(
                    &root,
                    &receipt,
                    sdk,
                    BACKTRACE,
                    (BACKTRACE_ORIGINAL, BACKTRACE_PATCHED),
                    (BACKTRACE_PATCH, BACKTRACE_DIFF),
                )
            };
            assert!(
                inputs(sdk)
                    .unwrap()
                    .files
                    .contains(&(ALLOC_FAILURE, allocation_blobs(sdk).0))
            );
            assert!(
                inputs(sdk)
                    .unwrap()
                    .files
                    .contains(&(BACKTRACE, BACKTRACE_ORIGINAL))
            );
            assert!(
                inputs(sdk)
                    .unwrap()
                    .files
                    .contains(&(FLOAT_FORMAT, FLOAT_FORMAT_ORIGINAL))
            );
            let ledger = json!({"sdk":sdk,"files":[record],"patchset_sha256":{BACKTRACE_PATCH:crate::hash_bytes(BACKTRACE_DIFF)}});
            write_json(&receipt, &ledger).unwrap();
            validate().unwrap();
            // The prior backtrace-only shared SDK is now insufficient for a product.
            assert!(
                validate_application(&root, &receipt, &temp.0.join("Cargo.toml"), sdk)
                    .unwrap_err()
                    .contains(ALLOC_FAILURE_PATCH)
            );
            for (field, value) in [
                ("sdk", json!(null)),
                ("sdk", json!("esp-1.90.0.0")),
                ("files", json!([])),
                ("files", json!([record, record])),
                (
                    "files",
                    json!([{ "source_path":format!("{LIBRARY}/{BACKTRACE}"), "original_blob":BACKTRACE_ORIGINAL,
                    "patched_blob":BACKTRACE_ORIGINAL,"patches":[] }]),
                ),
                ("patchset_sha256", json!({})),
                ("patchset_sha256", json!({BACKTRACE_PATCH:"0".repeat(64)})),
            ] {
                let mut changed = ledger.clone();
                changed[field] = value;
                write_json(&receipt, &changed).unwrap();
                assert!(validate().is_err(), "{field}");
            }
            write_json(&receipt, &ledger).unwrap();
            for text in [
                BACKTRACE_SOURCE.to_owned(),
                format!("{patched}\n// drift\n"),
                patched.replace('\n', "\r\n"),
            ] {
                fs::write(&source, text).unwrap();
                assert!(validate().is_err());
            }
            fs::write(&source, &patched).unwrap();
            let copied_patch = temp.0.join(BACKTRACE_PATCH);
            fs::write(&copied_patch, "changed patch").unwrap();
            assert!(validate().is_err());
            fs::remove_file(&copied_patch).unwrap();
            assert!(validate().is_err());
            fs::write(&copied_patch, BACKTRACE_DIFF).unwrap();
            validate().unwrap();
            fs::remove_file(&source).unwrap();
            assert!(validate().is_err());
            #[cfg(unix)]
            {
                let outside = temp.0.join("outside-backtrace.rs");
                fs::write(&outside, &patched).unwrap();
                std::os::unix::fs::symlink(&outside, &source).unwrap();
                assert!(validate().unwrap_err().contains("escaped"));
                fs::remove_file(&source).unwrap();
            }
            fs::write(&source, &patched).unwrap();
        }
        for sdk in ["esp-1.90.0.0", "nightly-2025-09-15"] {
            assert!(
                !inputs(sdk)
                    .unwrap()
                    .files
                    .iter()
                    .any(|(path, _)| *path == BACKTRACE || *path == FLOAT_FORMAT)
            );
        }
    }

    #[test]
    fn comparison_sdks_require_the_exact_qualified_manifest_and_source() {
        // These synthetic fixtures isolate comparison admission. The real,
        // pinned current-SDK source guard has its own controls above.
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("sdk");
        fs::create_dir(&root).unwrap();
        let manifest = temp.0.join("Cargo.toml");
        let qualified = "[package]\nname='comparison'\nversion='0.1.0'\n[package.metadata.nxrs]\nqualification-only=true\n";
        fs::write(&manifest, qualified).unwrap();
        let manifest = manifest.canonicalize().unwrap();
        let source = root.join("source.rs");
        fs::write(&source, "// selected source\n").unwrap();
        let receipt = temp.0.join("std-patch.json");
        write_json(&receipt, &json!({})).unwrap();
        validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").unwrap();
        let comparison = json!({"schema":1,"candidate":"upstream-queue",
            "fixture_manifest":manifest,"fixture_manifest_sha256":hash(&manifest).unwrap(),
            "production_qualified":false,"baseline_receipt_sha256":"a".repeat(64),
            "sources":[{"path":"source.rs","before_sha256":hash(&source).unwrap(),"after_sha256":hash(&source).unwrap()}]});
        let save = |mut value: serde_json::Value| {
            value.as_object_mut().unwrap().remove("id");
            value["id"] = json!(crate::hash_bytes(&serde_json::to_vec(&value).unwrap()));
            write_json(&root.join("nxrs-std-comparison.json"), &value).unwrap();
            write_json(
                &receipt,
                &json!({"mode":"nuttx-parker-fcntl-sigign-and-libc-socket-align","comparison":value}),
            )
            .unwrap();
        };
        save(comparison.clone());
        validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").unwrap();
        for (field, value) in [
            ("candidate", json!("unknown")),
            ("schema", json!(2)),
            ("production_qualified", json!(true)),
            ("unexpected", json!(false)),
            ("fixture_manifest_sha256", json!("b".repeat(64))),
            ("fixture_manifest", json!(temp.0.join("foreign.toml"))),
            ("baseline_receipt_sha256", json!("invalid")),
            ("sources", json!([])),
            ("sources", json!(false)),
        ] {
            let mut changed = comparison.clone();
            changed[field] = value;
            save(changed);
            assert!(
                validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err(),
                "{field}"
            );
        }
        for path in ["../source.rs", "/source.rs", ""] {
            let mut changed = comparison.clone();
            changed["sources"][0]["path"] = json!(path);
            save(changed);
            assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        }
        let mut changed = comparison.clone();
        changed["sources"]
            .as_array_mut()
            .unwrap()
            .push(comparison["sources"][0].clone());
        save(changed);
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        save(comparison.clone());
        fs::write(&source, "// drift\n").unwrap();
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        fs::write(&source, "// selected source\n").unwrap();
        fs::write(&manifest, qualified.replace("true", "false")).unwrap();
        let mut changed = comparison.clone();
        changed["fixture_manifest_sha256"] = json!(hash(&manifest).unwrap());
        save(changed);
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        fs::write(&manifest, qualified).unwrap();
        save(comparison.clone());
        write_json(&receipt, &json!({})).unwrap();
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        save(comparison.clone());
        write_json(&root.join("nxrs-std-comparison.json"), &json!({})).unwrap();
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        let mut changed = comparison.clone();
        changed["sources"][0]["after_sha256"] = serde_json::Value::Null;
        save(changed);
        assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        fs::remove_file(&source).unwrap();
        validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").unwrap();
        #[cfg(unix)]
        {
            let outside = temp.0.join("outside.rs");
            fs::write(&outside, "// selected source\n").unwrap();
            std::os::unix::fs::symlink(&outside, &source).unwrap();
            save(comparison);
            assert!(validate_application(&root, &receipt, &manifest, "esp-1.90.0.0").is_err());
        }
    }

    #[test]
    fn nuttx_main_identity_is_once_but_group_initialization_is_per_entry() {
        // Apply the real patch, then compile its actual init function with
        // observable OS/main-ID dependencies. The old source is a negative
        // control; this is not a claim of target ABI qualification.
        let function = regex::Regex::new(r"(?ms)^unsafe fn init\(.*?^\}").unwrap();
        for current in [false, true] {
            let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
            let runtime = temp.0.join(LIBRARY).join("std/src/rt.rs");
            fs::create_dir_all(runtime.parent().unwrap()).unwrap();
            let original = r#"#[cfg_attr(test, allow(dead_code))]
unsafe fn init(argc: isize, argv: *const *const u8, sigpipe: u8) {
    #[cfg_attr(target_os = "teeos", allow(unused_unsafe))]
    unsafe {
        sys::init(argc, argv, sigpipe)
    };

    // Remember the main thread ID to give it the correct name.
    // SAFETY: this is the only time and place where we call this function.
    unsafe { main_thread::set(thread::current_id()) };
}

/// Clean up the thread-local runtime state. This *should* be run after all other
"#;
            let original = if current {
                // Rust 1.100 initializes the main ID before the per-entry OS state.
                let os = "    #[cfg_attr(target_os = \"teeos\", allow(unused_unsafe))]\n    unsafe {\n        sys::init(argc, argv, sigpipe)\n    };\n";
                let id = "    unsafe { main_thread::set(thread::current_id()) };\n";
                original
                    .replace(&format!("{os}\n"), "")
                    .replace(id, &format!("{id}\n{os}"))
            } else {
                original.to_owned()
            };
            fs::write(&runtime, &original).unwrap();
            let patch = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../upstream/rust-std/patches")
                .join(if current {
                    "0013-current-nuttx-main-thread-once.patch"
                } else {
                    "0012-nuttx-main-thread-once.patch"
                });
            apply_dependency_patch(&temp.0, &patch, &temp.0, "std-main-thread-once.patch").unwrap();
            assert_eq!(
                hash(&patch).unwrap(),
                hash(&temp.0.join("std-main-thread-once.patch")).unwrap()
            );
            assert!(source::patch(&temp.0, &patch).is_err());
            let patched = read(&runtime).unwrap();
            let dependencies = r#"
use std::sync::Once;
mod thread {
    pub fn current_id() -> std::thread::ThreadId { std::thread::current().id() }
}
mod main_thread {
    use std::sync::{Mutex, atomic::{AtomicUsize, Ordering}};
    pub static CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static ID: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
    pub unsafe fn set(id: std::thread::ThreadId) {
        CALLS.fetch_add(1, Ordering::Relaxed);
        *ID.lock().unwrap() = Some(id);
    }
}
mod sys {
    use std::sync::atomic::{AtomicUsize, Ordering};
    pub static CALLS: AtomicUsize = AtomicUsize::new(0);
    pub unsafe fn init(argc: isize, argv: *const *const u8, sigpipe: u8) {
        assert_eq!(argc, 0);
        assert!(argv.is_null());
        assert_eq!(sigpipe, 3);
        CALLS.fetch_add(1, Ordering::Relaxed);
    }
}
fn main() {
    use std::sync::atomic::Ordering;
    unsafe { init(0, std::ptr::null(), 3) };
    let first = *main_thread::ID.lock().unwrap();
    let mut entries = 1;
    if cfg!(target_os = "nuttx") {
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..16 {
                        unsafe { init(0, std::ptr::null(), 3) };
                    }
                });
            }
        });
        entries += 128;
    }
    assert_eq!(sys::CALLS.load(Ordering::Relaxed), entries,
               "OS initialization must run for every builtin entry");
    assert_eq!(main_thread::CALLS.load(Ordering::Relaxed), 1,
               "image-wide main ID must be published exactly once");
    assert_eq!(*main_thread::ID.lock().unwrap(), first);
}
"#;
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            for (name, runtime, nuttx, expected) in [
                ("nuttx", patched.as_str(), true, true),
                ("host", patched.as_str(), false, true),
                ("regression", original.as_str(), true, false),
            ] {
                let input = temp.0.join(format!("{name}.rs"));
                let binary = temp
                    .0
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                fs::write(
                    &input,
                    format!(
                        "{dependencies}\n{}\n",
                        function.find(runtime).unwrap().as_str()
                    ),
                )
                .unwrap();
                let mut compiler = Command::new(&rustc);
                compiler.arg(&input).args([
                    "--edition=2021",
                    "-Aunused_imports",
                    "-Aexplicit_builtin_cfgs_in_flags",
                ]);
                if nuttx {
                    compiler.args(["--cfg", "target_os=\"nuttx\""]);
                }
                crate::run(compiler.arg("-o").arg(&binary)).unwrap();
                let result = Command::new(&binary).output().unwrap();
                assert_eq!(
                    result.status.success(),
                    expected,
                    "{name}: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
                if !expected {
                    assert!(String::from_utf8_lossy(&result.stderr)
                        .contains("image-wide main ID must be published exactly once"));
                }
            }
        }
    }

    #[test]
    fn channel_outlining_is_selected_only_for_nuttx() {
        // Compile the actual patch annotations, not a rebuilt std. no_core lets
        // real target configurations select cfgs without foreign sysroots or
        // linkers; the original unconditional annotation is a regression control.
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../upstream/rust-std/patches");
        let annotation =
            regex::Regex::new(r"(?m)^\+\s+(#\[[^\n]+\])\n +pub\(crate\) fn (\w+)\(").unwrap();
        let mut source = String::from(
            r#"#![feature(no_core, lang_items)]
#![allow(internal_features)]
#![no_core]
#[lang = "pointee_sized"] pub trait PointeeSized {}
#[lang = "meta_sized"] pub trait MetaSized: PointeeSized {}
#[lang = "sized"] pub trait Sized: MetaSized {}
#[no_mangle]
#[inline(never)]
pub extern "C" fn unconditional_control() {}
#[no_mangle]
pub extern "C" fn upstream_control() {}
"#,
        );
        let mut symbols = vec![];
        for (flavor, patch) in [
            ("list", "0010-unbounded-operation-boundaries.patch"),
            ("zero", "0011-rendezvous-operation-boundaries.patch"),
        ] {
            let text = read(&patches.join(patch)).unwrap();
            let operations = annotation.captures_iter(&text).collect::<Vec<_>>();
            assert_eq!(operations.len(), 4, "{patch}: expected four operations");
            for operation in operations {
                assert!(["try_send", "send", "try_recv", "recv"].contains(&&operation[2]));
                let symbol = format!("{flavor}_{}", &operation[2]);
                source.push_str(&format!(
                    "{}\n#[no_mangle]\npub extern \"C\" fn {symbol}() {{}}\n",
                    &operation[1]
                ));
                symbols.push(symbol);
            }
        }
        let input = temp.0.join("channel_scope.rs");
        fs::write(&input, source).unwrap();
        let definitions =
            regex::Regex::new(r"(?m)^define [^\n]*@(\w+)\([^\n]* #(\d+)(?: ![\w.-]+ !\d+)* \{")
                .unwrap();
        let attributes = regex::Regex::new(r"(?m)^attributes #(\d+) = \{([^\n]*)\}").unwrap();
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        for (target, nuttx) in [
            ("x86_64-unknown-linux-gnu", false),
            ("x86_64-apple-darwin", false),
            ("x86_64-pc-windows-msvc", false),
            ("riscv32imac-unknown-nuttx-elf", true),
        ] {
            let ir = temp.0.join(format!("{target}.ll"));
            let result = Command::new(&rustc)
                .arg(&input)
                .args([
                    "--crate-type=lib",
                    "--edition=2021",
                    "--emit=llvm-ir",
                    "-Copt-level=0",
                    "--target",
                    target,
                    "-o",
                ])
                .arg(&ir)
                .env("RUSTC_BOOTSTRAP", "1")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{target}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            let ir = read(&ir).unwrap();
            let groups = attributes
                .captures_iter(&ir)
                .map(|capture| {
                    (
                        capture[1].to_owned(),
                        capture[2].split_ascii_whitespace().any(|s| s == "noinline"),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            let outlined = definitions
                .captures_iter(&ir)
                .map(|capture| (capture[1].to_owned(), groups[&capture[2]]))
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(outlined.len(), 10, "{target}: missing compiler definitions");
            assert!(outlined["unconditional_control"], "{target}: old behavior");
            assert!(!outlined["upstream_control"], "{target}: upstream behavior");
            for symbol in &symbols {
                assert_eq!(outlined[symbol], nuttx, "{target}: {symbol}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_private_sdk_cannot_rewrite_an_external_lockfile() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let private = temp.0.join("private");
        fs::create_dir(&private).unwrap();
        let outside = temp.0.join("installed-Cargo.lock");
        let original =
            "[[package]]\nname = \"libc\"\nversion = \"0.2.175\"\nsource = \"registry\"\n";
        fs::write(&outside, original).unwrap();
        let lock = private.join("Cargo.lock");
        std::os::unix::fs::symlink(&outside, &lock).unwrap();
        assert!(rewrite_lock(&private, &lock, "0.2.175", "0.2.175").is_err());
        assert_eq!(read(&outside).unwrap(), original);
    }
    #[test]
    fn libc_override_accepts_both_supported_manifest_endings() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        crate::run(source::git(&temp.0).args(["init", "--quiet"])).unwrap();
        crate::run(source::git(&temp.0).args(["config", "core.autocrlf", "true"])).unwrap();
        let manifest = temp.0.join(LIBRARY).join("Cargo.toml");
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../upstream/rust-std/patches");
        let anchor = "[patch.crates-io]\nrustc-std-workspace-core = { path = 'rustc-std-workspace-core' }\nrustc-std-workspace-alloc = { path = 'rustc-std-workspace-alloc' }\nrustc-std-workspace-std = { path = 'rustc-std-workspace-std' }\n";
        for (name, tail) in [
            ("0006-nightly-nuttx-libc-override.patch", ""),
            (
                "0005-nuttx-libc-override.patch",
                "compiler_builtins = { path = \"compiler-builtins/compiler-builtins\" }\n",
            ),
        ] {
            let patch = patches.join(name);
            fs::write(&manifest, format!("{anchor}{tail}")).unwrap();
            source::patch(&temp.0, &patch).unwrap();
            let text = read(&manifest).unwrap();
            assert!(text.contains("libc = { path = 'libc-nuttx' }"));
            assert!(text.ends_with(tail));
            assert!(source::patch(&temp.0, &patch).is_err());
        }
    }
    #[test]
    fn native_bindings_require_the_recorded_bytes_and_ledger() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("sdk");
        fs::create_dir(&root).unwrap();
        let receipt = temp.0.join("std-patch.json");
        write_json(&receipt, &json!({})).unwrap();
        assert!(native_sources(&root, &receipt).unwrap().is_empty());
        let bridge = root.join(CHANNEL_BRIDGE);
        fs::create_dir_all(bridge.parent().unwrap()).unwrap();
        fs::write(&bridge, "/* native binding */").unwrap();
        assert!(native_sources(&root, &receipt).is_err());
        write_json(
            &receipt,
            &json!({"native_sources":[{"path":CHANNEL_BRIDGE,"sha256":hash(&bridge).unwrap()}]}),
        )
        .unwrap();
        assert_eq!(
            native_sources(&root, &receipt).unwrap(),
            [bridge.canonicalize().unwrap()]
        );
        fs::write(&bridge, "/* changed */").unwrap();
        assert!(native_sources(&root, &receipt)
            .unwrap_err()
            .contains("digest"));
    }
    #[test]
    fn native_binding_paths_cannot_escape_the_sdk() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("sdk");
        fs::create_dir(&root).unwrap();
        let outside = temp.0.join("outside.c");
        fs::write(&outside, "/* outside */").unwrap();
        let receipt = temp.0.join("std-patch.json");
        for path in ["../outside.c".to_string(), outside.display().to_string()] {
            write_json(
                &receipt,
                &json!({"native_sources":[{"path":path,"sha256":hash(&outside).unwrap()}]}),
            )
            .unwrap();
            assert!(native_sources(&root, &receipt).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("link.c")).unwrap();
            write_json(
                &receipt,
                &json!({"native_sources":[{"path":"link.c","sha256":hash(&outside).unwrap()}]}),
            )
            .unwrap();
            assert!(native_sources(&root, &receipt)
                .unwrap_err()
                .contains("escaped"));
        }
    }
    #[test]
    fn locks_only_selected_libc() {
        let s="[[package]]\nname = \"libc\"\nversion = \"0.2.175\"\nsource = \"registry\"\nchecksum = \"x\"\n[[package]]\nname = \"other\"\nsource = \"keep\"\n";
        let fixed = local_libc_lock(s, "0.2.175", "0.2.175").unwrap();
        assert!(!fixed.contains("checksum"));
        assert!(fixed.contains("source = \"keep\""));
        let bumped = local_libc_lock(s, "0.2.175", "0.2.191").unwrap();
        assert!(bumped.contains("name = \"libc\"\nversion = \"0.2.191\"\n"));
        assert!(!bumped.contains("0.2.175"));
        assert!(!bumped.contains("checksum"));
        assert!(bumped.contains("source = \"keep\""));
        assert!(local_libc_lock(s, "0.2.174", "0.2.174").is_err());
        assert!(local_libc_lock(&format!("{s}{s}"), "0.2.175", "0.2.175").is_err());
    }
}
