//! Relocatable Rust input for the final NuttX link and selected platform math.
use crate::{hash, output, run, write_json, Result};
use serde_json::json;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn arguments(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    let mut kept = vec![];
    let mut deferred = vec![];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = if arg == "-l" {
            format!("-l{}", args.next().ok_or("missing -l argument")?)
        } else {
            arg.clone()
        };
        if ["-lc", "-lm", "-lpthread"].contains(&arg.as_str()) {
            deferred.push(arg)
        } else {
            kept.push(arg)
        }
    }
    kept.extend(["-r", "--gc-sections", "-u", "main"].map(str::to_owned));
    Ok((kept, deferred))
}

fn link_sim(original: &[String], log: &Path) -> Result<()> {
    let linker = "/usr/bin/ld";
    let mut effective = ["-r", "-arch", "arm64", "-platform_version", "macos", "11.0", "11.0"]
        .map(str::to_owned)
        .to_vec();
    let mut deferred = Vec::new();
    let mut args = original.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "-L" => {
                effective.push(arg.clone());
                effective.push(args.next().ok_or("missing linker argument")?.clone());
            }
            "-lc" | "-lm" | "-lpthread" => deferred.push(arg.clone()),
            "-z" if args.next().is_some_and(|value| value == "noexecstack") => {}
            "--as-needed" | "-Bstatic" | "-Bdynamic" | "--gc-sections" | "-O1" | "--strip-debug" => {}
            _ if arg.starts_with("-L") || arg.starts_with("-l") => effective.push(arg.clone()),
            _ if !arg.starts_with('-')
                && matches!(Path::new(arg).extension().and_then(|ext| ext.to_str()), Some("o" | "rlib" | "a")) =>
            {
                effective.push(arg.clone());
            }
            _ => return Err(format!("unhandled simulator linker argument {arg:?}")),
        }
    }
    write_json(log, &json!({"linker":linker,"original":original,"effective":effective,
        "deferred_nuttx_libraries":deferred}))?;
    run(Command::new(linker).args(&effective))
}

fn qualification_software_math(context: &serde_json::Value, compiler_libm: &Path) -> Result<Option<PathBuf>> {
    let Some(policy) = context.get("qualification_math") else { return Ok(None) };
    if context["target"] != "riscv32imac-unknown-nuttx-elf"
        || policy["library"] != "nuttx-software"
        || policy["f32"] != "software" || policy["f64"] != "software"
        || policy["reason"].as_str().is_none_or(|reason| reason.trim().is_empty())
    {
        return Err("software math is only admitted for the explicit RV32IMAC qualification baseline with a reason".into());
    }
    if compiler_libm.is_file() {
        return Err("RV32 software qualification is only admitted when the selected SDK lacks toolchain libm".into());
    }
    let include = Path::new(context["include"].as_str().ok_or("missing native include directory")?);
    let nuttx = include.parent().ok_or("missing NuttX directory")?;
    let config = nuttx.join(".config");
    if context["effective_config_sha256"] != hash(&config)?
        || context["config_sha256"] != hash(&include.join("nuttx/config.h"))?
    {
        return Err("stale software qualification configuration".into());
    }
    let config = fs::read_to_string(config).map_err(|error| error.to_string())?;
    if !["CONFIG_ARCH_RISCV=y", "CONFIG_BUILD_FLAT=y", "CONFIG_LIBM=y"].iter()
        .all(|required| config.lines().any(|line| line == *required))
        || ["CONFIG_ARCH_FPU=y", "CONFIG_LIBM_TOOLCHAIN=y"].iter()
            .any(|forbidden| config.lines().any(|line| line == *forbidden))
    {
        return Err("software qualification requires the flat no-FPU RISC-V NuttX math configuration".into());
    }
    nuttx.join("libs/libm/libm.a").canonicalize().map(Some)
        .map_err(|error| format!("build the selected NuttX software math archive before Rust: {error}"))
}

/// Resolve only math exports retained by the first Rust link. Selecting whole
/// archives would merge unused routines into live sections on Xtensa.
fn select_platform_math(linker: &Path, args: &mut Vec<String>, binary: &Path, context_path: &Path) -> Result<serde_json::Value> {
    let context = crate::read_json(context_path)?;
    let directory = PathBuf::from(context["directory"].as_str().ok_or("native context directory")?);
    let words = |name: &str| -> Result<Vec<&str>> {
        context[name].as_array().ok_or_else(|| format!("native context {name}"))?
            .iter().map(|item| item.as_str().ok_or_else(|| format!("native context {name} argument"))).collect()
    };
    let cc = words("cc")?;
    let flags = words("cflags")?;
    let query = |argument: &str| -> Result<String> {
        output(Command::new(cc.first().ok_or("empty native compiler")?)
            .args(&cc[1..]).args(&flags).arg(argument).current_dir(&directory))
    };
    let archive = directory.join(query("-print-libgcc-file-name")?.trim())
        .canonicalize().map_err(|error| format!("selected floating runtime: {error}"))?;
    let compiler_libm = directory.join(query("-print-file-name=libm.a")?.trim());
    let libm = match qualification_software_math(&context, &compiler_libm)? {
        Some(path) => path,
        None => compiler_libm.canonicalize().map_err(|error| format!("selected math library: {error}"))?,
    };
    let nm_name = query("-print-prog-name=nm")?;
    let nm_name = Path::new(nm_name.trim());
    let nm = if nm_name.components().count() > 1 {
        directory.join(nm_name).canonicalize().map_err(|error| error.to_string())?
    } else {
        crate::find_program(nm_name.to_str().ok_or("native nm path UTF-8")?)?
    };
    let symbols = |path: &Path| output(Command::new(&nm).args(["-g", "--defined-only"]).arg(path));
    let input = symbols(binary)?;
    let math_exports = crate::math::defined_symbols(&symbols(&libm)?);
    // libm is first in the native group; internal helpers can be exported by
    // either archive, so their names alone do not determine ownership.
    let available = crate::math::runtime_symbols(&symbols(&archive)?).difference(&math_exports)
        .cloned().collect::<std::collections::BTreeSet<_>>();
    let retained = crate::math::runtime_symbols(&input).difference(&math_exports)
        .cloned().collect::<std::collections::BTreeSet<_>>();
    let math_roots = crate::math::defined_symbols(&input).intersection(&math_exports).cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if let Some(symbol) = retained.difference(&available).next() {
        return Err(format!("retained floating helper {symbol} has no selected platform runtime; generic fallback is not admitted"));
    }
    if !retained.is_empty() || !math_roots.is_empty() {
        let mut native = Vec::new();
        for symbol in retained.union(&math_roots) {
            native.extend(["-u".to_owned(), symbol.clone()]);
        }
        native.extend(["--start-group".into(),
            libm.to_str().ok_or("math archive path UTF-8")?.to_owned(),
            archive.to_str().ok_or("runtime archive path UTF-8")?.to_owned(), "--end-group".into()]);
        let start = if args.first().is_some_and(|arg| arg == "-flavor") { 2 } else { 0 };
        args.splice(start..start, native);
        run(Command::new(linker).args(&*args))?;
    }
    Ok(json!({"runtime":{"path":archive,"sha256":hash(&archive)?,"roots":retained},
        "libm":{"path":libm,"sha256":hash(&libm)?,"roots":math_roots},
        "qualification":context.get("qualification_math"),
        "native_context_sha256":hash(context_path)?}))
}

pub fn link(original: &[String]) -> Result<()> {
    let root = PathBuf::from(env::var_os("NUTTX_STD_SYSROOT").ok_or("missing private sysroot")?);
    let rustc = root.join("bin/rustc");
    if output(Command::new(&rustc).args(["--print", "sysroot"]))?.trim()
        != root.to_str().ok_or("sysroot must be UTF-8")?
    {
        return Err("selected Rust sysroot differs".into());
    }
    let log = PathBuf::from(env::var_os("NUTTX_STD_LINK_LOG").ok_or("missing link evidence path")?);
    if env::var("NUTTX_STD_MACHO_LINK").as_deref() == Ok("1") {
        return link_sim(original, &log);
    }
    let version = output(Command::new(&rustc).arg("-vV"))?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc host missing")?;
    let (mut args, deferred) = arguments(original)?;
    let evidence = log.parent().ok_or("link evidence parent")?;
    let gnu = env::var_os("NUTTX_STD_GNU_LINKER");
    let linker = if let Some(path) = &gnu {
        let path = PathBuf::from(path);
        if !path.is_absolute()
            || !path.is_file()
            || path.file_name().unwrap() != "xtensa-esp32s3-elf-ld"
            || args.iter().any(|s| s == "-flavor")
        {
            return Err("only the selected Xtensa GNU linker is allowed".into());
        }
        path
    } else {
        if !args.iter().any(|s| s == "-flavor") {
            args.splice(0..0, ["-flavor".into(), "gnu".into()]);
        }
        root.join("lib/rustlib").join(host).join("bin/rust-lld")
    };
    args.extend([
        format!("-Map={}", evidence.join("rust-partial.map").display()),
        "--cref".into(),
    ]);
    let binary = PathBuf::from(args.windows(2).find(|pair| pair[0] == "-o")
        .ok_or("link output missing")?[1].clone());
    write_json(
        &log,
        &json!({"linker":linker,"original":original,"effective":args,"deferred_nuttx_libraries":deferred}),
    )?;
    run(Command::new(&linker).args(&args))?;
    let context = PathBuf::from(env::var_os("NXRS_NUTTX_NATIVE_CONFIG")
        .ok_or("missing native compiler context for platform math")?);
    let math = select_platform_math(&linker, &mut args, &binary, &context)?;
    if gnu.is_some() {
        fs::copy(&binary, evidence.join("rust-input-before.elf")).map_err(|e| e.to_string())?;
        let prefix = linker
            .to_str()
            .ok_or("linker path must be UTF-8")?
            .strip_suffix("ld")
            .unwrap();
        prune(&binary, prefix, evidence)?;
        let table = output(
            Command::new(format!("{prefix}readelf"))
                .args(["-W", "-S", "-r"])
                .arg(&binary),
        )?;
        fs::write(evidence.join("rust-relocations.txt"), table).map_err(|e| e.to_string())?;
    }
    fs::copy(&binary, evidence.join("rust-input.elf")).map_err(|e| e.to_string())?;
    write_json(&log, &json!({"linker":linker,"original":original,"effective":args,
        "deferred_nuttx_libraries":deferred,"platform_math":math,
        "output_sha256":hash(&binary)?,
        "partial_map_sha256":hash(&evidence.join("rust-partial.map"))?}))?;
    Ok(())
}
pub fn prune(binary: &Path, prefix: &str, evidence: &Path) -> Result<()> {
    let table = output(
        Command::new(format!("{prefix}readelf"))
            .env("LC_ALL", "C")
            .args(["-W", "-s"])
            .arg(binary),
    )?;
    fs::write(evidence.join("rust-symbols-before.txt"), &table).map_err(|e| e.to_string())?;
    let mut names = std::collections::BTreeSet::new();
    for line in table.lines() {
        let p: Vec<_> = line.split_whitespace().collect();
        if p.len() == 8
            && p[0]
                .strip_suffix(':')
                .is_some_and(|s| s.parse::<u64>().is_ok())
            && p[4] == "LOCAL"
            && p[6] == "UND"
        {
            if p[7].contains('#') {
                return Err("unsupported local symbol spelling".into());
            }
            names.insert(p[7]);
        }
    }
    let candidates = evidence.join("discarded-undefined.txt");
    fs::write(
        &candidates,
        names.iter().map(|s| format!("{s}\n")).collect::<String>(),
    )
    .map_err(|e| e.to_string())?;
    let before = hash(binary)?;
    if !names.is_empty() {
        let fresh = binary.with_extension("pruned");
        let result = output(
            Command::new(format!("{prefix}objcopy"))
                .arg(format!("--strip-symbols={}", candidates.display()))
                .arg(binary)
                .arg(&fresh),
        )
        .and_then(|_| fs::rename(&fresh, binary).map_err(|e| e.to_string()));
        let _ = fs::remove_file(fresh);
        result?;
    }
    write_json(
        &evidence.join("rust-symbol-pruning.json"),
        &json!({"removed_local_undefined":names,"before_sha256":before,"after_sha256":hash(binary)?,"policy":"local undefined only; objcopy rejects remaining relocation references"}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_math_permission_cannot_escape_the_legacy_rv32_baseline() {
        let temporary = crate::TempDir::new(&env::temp_dir()).unwrap();
        let nuttx = temporary.0.join("nuttx");
        let include = nuttx.join("include");
        fs::create_dir_all(include.join("nuttx")).unwrap();
        fs::create_dir_all(nuttx.join("libs/libm")).unwrap();
        let config = nuttx.join(".config");
        let header = include.join("nuttx/config.h");
        fs::write(&config, "CONFIG_ARCH_RISCV=y\nCONFIG_BUILD_FLAT=y\nCONFIG_LIBM=y\n").unwrap();
        fs::write(&header, "#define CONFIG_LIBM 1\n").unwrap();
        fs::write(nuttx.join("libs/libm/libm.a"), "qualification archive").unwrap();
        let context = json!({"target":"riscv32imac-unknown-nuttx-elf","include":include,
            "effective_config_sha256":hash(&config).unwrap(),"config_sha256":hash(&header).unwrap(),
            "qualification_math":{"library":"nuttx-software","f32":"software","f64":"software",
                "reason":"RV32IMAC has no FPU and this SDK lacks toolchain libm; compatibility baseline."}});
        let compiler_libm = temporary.0.join("toolchain-libm.a");
        assert!(qualification_software_math(&context, &compiler_libm).unwrap().is_some());
        for target in ["xtensa-esp32s3-nuttx", "thumbv8m.main-nuttx-eabihf"] {
            let mut invalid = context.clone();
            invalid["target"] = json!(target);
            assert!(qualification_software_math(&invalid, &compiler_libm).is_err());
        }
        let mut invalid = context.clone();
        invalid["qualification_math"]["reason"] = json!("");
        assert!(qualification_software_math(&invalid, &compiler_libm).is_err());
        fs::write(&config, "CONFIG_ARCH_RISCV=y\nCONFIG_BUILD_FLAT=y\nCONFIG_LIBM=y\nCONFIG_ARCH_FPU=y\n").unwrap();
        assert!(qualification_software_math(&context, &compiler_libm).unwrap_err().contains("stale"));
        let mut invalid = context.clone();
        invalid["effective_config_sha256"] = json!(hash(&config).unwrap());
        assert!(qualification_software_math(&invalid, &compiler_libm).unwrap_err().contains("no-FPU"));
        fs::write(&compiler_libm, "available toolchain library").unwrap();
        assert!(qualification_software_math(&context, &compiler_libm).unwrap_err().contains("SDK lacks"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retained_math_uses_native_archives_without_rooting_unused_math() {
        use std::os::unix::fs::PermissionsExt;
        let temporary = crate::TempDir::new(&env::temp_dir()).unwrap();
        let work = &temporary.0;
        let cc = crate::find_program("cc").unwrap();
        let ld = crate::find_program("ld").unwrap();
        let nm = crate::find_program("nm").unwrap();
        for (name, source) in [
            ("rust", "__attribute__((weak,noinline)) int __divsf3(int a,int b){return a+b;} __attribute__((weak,noinline)) double ceil(double a){return a;} __attribute__((weak,noinline)) int __ieee754_sqrtf(int a){return a;} int main(void){return __divsf3(6,2)+(int)ceil(2.0)+__ieee754_sqrtf(4);}"),
            ("native", "int __divsf3(int a,int b){return a/b;}"),
            ("unused", "int __divdf3(int a,int b){return a/b;}"),
            ("math", "double ceil(double a){return a+1.0;}"),
            ("unused_math", "double floor(double a){return a-1.0;}"),
            ("math_internal", "int __ieee754_sqrtf(int a){return a+2;}"),
            ("runtime_internal", "int __ieee754_sqrtf(int a){return a+3;}"),
        ] {
            let source_path = work.join(format!("{name}.c"));
            fs::write(&source_path, source).unwrap();
            run(Command::new(&cc).args(["-ffunction-sections", "-fno-pie", "-fno-builtin", "-c"])
                .arg(&source_path).arg("-o").arg(work.join(format!("{name}.o")))).unwrap();
        }
        let archive = work.join("libgcc.a");
        run(Command::new("ar").arg("rcs").arg(&archive)
            .arg(work.join("native.o")).arg(work.join("unused.o"))
            .arg(work.join("runtime_internal.o"))).unwrap();
        let libm = work.join("libm.a");
        run(Command::new("ar").arg("rcs").arg(&libm)
            .arg(work.join("math.o")).arg(work.join("unused_math.o"))
            .arg(work.join("math_internal.o"))).unwrap();
        let compiler = work.join("selected-compiler");
        fs::write(&compiler, format!("#!/bin/sh\ncase \"$1\" in\n-print-libgcc-file-name) printf '%s\\n' {};;\n-print-prog-name=nm) printf '%s\\n' {};;\n-print-file-name=libm.a) printf '%s\\n' {};;\n*) exit 1;;\nesac\n",
            crate::shell_quote(archive.to_str().unwrap()), crate::shell_quote(nm.to_str().unwrap()),
            crate::shell_quote(libm.to_str().unwrap()))).unwrap();
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
        let context = work.join("native.json");
        write_json(&context, &json!({"directory":work,"cc":[compiler],"cflags":[]})).unwrap();
        let binary = work.join("rust-input.o");
        let map = work.join("partial.map");
        let mut args = vec!["-r".into(), "--gc-sections".into(), "-u".into(), "main".into(),
            "--cref".into(), format!("-Map={}", map.display()),
            work.join("rust.o").to_str().unwrap().into(), "-o".into(), binary.to_str().unwrap().into()];
        run(Command::new(&ld).args(&args)).unwrap();
        let names = |path: &Path| output(Command::new(&nm).args(["-g", "--defined-only"]).arg(path)).unwrap();
        assert!(names(&binary).contains(" W __divsf3"));
        assert!(names(&binary).contains(" W ceil"));
        let selected = select_platform_math(&ld, &mut args, &binary, &context).unwrap();
        assert_eq!(selected["runtime"]["roots"], json!(["__divsf3"]));
        assert_eq!(selected["libm"]["roots"], json!(["__ieee754_sqrtf", "ceil"]));
        assert!(names(&binary).contains(" T __divsf3"));
        assert!(names(&binary).contains(" T ceil"));
        assert!(!names(&binary).contains("__divdf3"));
        assert!(!names(&binary).contains("floor"));
        let map = fs::read_to_string(map).unwrap();
        assert!(map.contains(&format!("{}(native.o)", archive.display())));
        assert!(map.contains(&format!("{}(math_internal.o)", libm.display())));
        assert!(!map.contains("runtime_internal.o"));
        let final_elf = work.join("final.elf");
        run(Command::new(&ld).args(["--gc-sections", "-e", "main"])
            .arg(&binary).arg("-o").arg(&final_elf)).unwrap();
        assert!(names(&final_elf).contains(" T __divsf3"));
        assert!(names(&final_elf).contains(" T ceil"));
        assert!(!names(&final_elf).contains("__divdf3"));
        assert!(!names(&final_elf).contains("floor"));
        fs::remove_file(&archive).unwrap();
        run(Command::new("ar").arg("rcs").arg(&archive).arg(work.join("unused.o"))).unwrap();
        assert!(select_platform_math(&ld, &mut args, &binary, &context).unwrap_err()
            .contains("generic fallback is not admitted"));
    }

    #[test]
    fn only_native_libc_is_deferred() {
        let args = [
            "a.o",
            "-l",
            "c",
            "-lm",
            "-lpthread",
            "-lgcc",
            "--start-group",
        ]
        .map(str::to_owned);
        let (k, d) = arguments(&args).unwrap();
        assert_eq!(d, ["-lc", "-lm", "-lpthread"]);
        assert_eq!(
            k,
            [
                "a.o",
                "-lgcc",
                "--start-group",
                "-r",
                "--gc-sections",
                "-u",
                "main"
            ]
        );
        assert!(arguments(&["-l".into()]).is_err());
    }
}
