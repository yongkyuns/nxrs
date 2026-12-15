//! Compile a consuming HAL's private ABI helpers with the configured NuttX flags.
use crate::{hash, output, read_json, Result};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    env, ffi::OsStr, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn words(value: &Value, key: &str) -> Result<Vec<String>> {
    value[key]
        .as_array()
        .ok_or_else(|| format!("native context requires {key}"))?
        .iter()
        .map(|word| {
            word.as_str()
                .filter(|s| !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| format!("invalid native {key}"))
        })
        .collect()
}

fn command(words: &[String], path: Option<&OsStr>) -> Result<Command> {
    let (program, args) = words.split_first().ok_or("empty native command")?;
    if program.is_empty() {
        return Err("empty native compiler/archive command".into());
    }
    let mut command = Command::new(program);
    command.args(args);
    if let Some(path) = path {
        command.env("PATH", path).env("LC_ALL", "C");
    }
    Ok(command)
}

fn input(path: &Path, directives: &mut Vec<String>) -> Result<()> {
    directives.push(format!("cargo:rerun-if-changed={}", path.display()));
    let resolved = path
        .canonicalize()
        .map_err(|e| format!("native header {}: {e}", path.display()))?;
    if resolved != path {
        directives.push(format!("cargo:rerun-if-changed={}", resolved.display()));
    }
    Ok(())
}

fn headers(path: &Path, seen: &mut BTreeSet<PathBuf>, directives: &mut Vec<String>) -> Result<()> {
    if path.is_dir() {
        let resolved = path.canonicalize().map_err(|e| e.to_string())?;
        if !seen.insert(resolved) {
            return Ok(());
        }
        for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
            headers(&entry.map_err(|e| e.to_string())?.path(), seen, directives)?;
        }
    } else if path.extension().is_some_and(|e| e == "h" || e == "hpp") {
        input(path, directives)?;
    }
    Ok(())
}

// GCC depfiles use Make escaping, not shell quoting. A fixed -MT target
// leaves paths (including spaces, '#' and '$') on the dependency side.
fn dependencies(text: &str) -> Result<Vec<PathBuf>> {
    let text = text
        .strip_prefix("nxrs_native:")
        .ok_or("invalid native dependency file")?;
    let mut chars = text.chars().peekable();
    let mut word = String::new();
    let mut paths = Vec::new();
    while let Some(character) = chars.next() {
        match character {
            '\\' => match chars
                .next()
                .ok_or("unterminated native dependency escape")?
            {
                '\n' => {}
                escaped => word.push(escaped),
            },
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                word.push('$');
            }
            space if space.is_whitespace() => {
                if !word.is_empty() {
                    paths.push(PathBuf::from(std::mem::take(&mut word)));
                }
            }
            other => word.push(other),
        }
    }
    if !word.is_empty() {
        paths.push(word.into());
    }
    if paths.is_empty() {
        return Err("empty native dependency file".into());
    }
    Ok(paths)
}

pub(crate) fn has_variants(directory: &Path) -> bool {
    directory.join("boards").is_dir() || directory.join("chips").is_dir()
}

fn config_identity<'a>(config: &'a str, symbol: &str) -> Result<&'a str> {
    config
        .lines()
        .find_map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("#define"), Some(name), value) if name == symbol => value,
                _ => None,
            }
        })
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|value| {
            !value.is_empty()
                && *value != "unbound"
                && value.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')
                })
        })
        .ok_or_else(|| format!("native adapters require a valid configured NuttX {symbol}"))
}

/// Compile shared ABI helpers and one coherent variant from the effective NuttX configuration.
pub(crate) fn sources<'a>(
    directory: &Path,
    paths: &'a [PathBuf],
    include: &Path,
) -> Result<Vec<&'a PathBuf>> {
    let mut sources = crate::native::sources(directory, paths);
    if !has_variants(directory) {
        return Ok(sources);
    }

    let config = fs::read_to_string(include.join("nuttx/config.h")).map_err(|e| e.to_string())?;
    let boards = directory.join("boards");
    let chips = directory.join("chips");
    let board = if boards.is_dir() {
        let name = config_identity(&config, "CONFIG_ARCH_BOARD")?;
        Some(if name == "custom" {
            config_identity(&config, "CONFIG_ARCH_BOARD_CUSTOM_NAME")?
        } else {
            name
        })
    } else {
        None
    };
    let (variants, target) = match board {
        Some(name) if boards.join(name).is_dir() || !chips.is_dir() => (boards, name),
        _ => (chips, config_identity(&config, "CONFIG_ARCH_CHIP")?),
    };
    let mut selected = variants.join(target);
    if !selected.is_dir() {
        selected = variants.join("unbound");
    }
    let variant_sources = crate::native::sources(&selected, paths);
    if variant_sources.is_empty() {
        return Err(format!(
            "no native ABI sources for NuttX {target} in {}",
            selected.display()
        ));
    }
    sources.extend(variant_sources);
    Ok(sources)
}

pub fn build(
    capability: &Path,
    suffix: &str,
    target: &str,
    out: &Path,
    paths: &[PathBuf],
    mut directives: Vec<String>,
) -> Result<Vec<String>> {
    directives.push("cargo:rerun-if-env-changed=NXRS_NUTTX_NATIVE_CONFIG".into());
    let context = PathBuf::from(
        env::var_os("NXRS_NUTTX_NATIVE_CONFIG")
            .ok_or("NuttX HAL helpers need the configured native context; use cargo nxrs build")?,
    );
    let directory = capability.join("src/platform/nuttx/ffi");
    let data = read_context(&context, target)?;
    let include = Path::new(data["include"].as_str().unwrap());
    let sources = sources(&directory, paths, include)?;
    compile(
        &directory,
        suffix,
        target,
        out,
        &sources,
        (&context, None),
        directives,
    )
}

/// Compile explicitly selected fixture sources with the resolved NuttX ABI.
/// This is for target qualification witnesses, not production HAL providers.
pub fn build_sources(
    source_directory: &Path,
    suffix: &str,
    target: &str,
    out: &Path,
    sources: &[&PathBuf],
) -> Result<Vec<String>> {
    let context = PathBuf::from(
        env::var_os("NXRS_NUTTX_NATIVE_CONFIG")
            .ok_or("NuttX fixture helpers need the configured native context; use cargo nxrs build")?,
    );
    compile(
        source_directory,
        suffix,
        target,
        out,
        sources,
        (&context, None),
        vec!["cargo:rerun-if-env-changed=NXRS_NUTTX_NATIVE_CONFIG".into()],
    )
}

pub(crate) fn read_context(context: &Path, target: &str) -> Result<Value> {
    let data = read_json(context)?;
    if data["schema"] != 1 || data["target"] != target || !target.contains("nuttx") {
        return Err("native context does not match the selected NuttX target".into());
    }
    let directory = PathBuf::from(
        data["directory"]
            .as_str()
            .ok_or("native context directory missing")?,
    );
    let include = PathBuf::from(data["include"].as_str().ok_or("native headers missing")?);
    if !directory.is_absolute()
        || !include.is_absolute()
        || hash(&include.join("nuttx/config.h"))?
            != data["config_sha256"]
                .as_str()
                .ok_or("native config identity missing")?
    {
        return Err("configured NuttX headers changed; rerun the build frontend".into());
    }
    Ok(data)
}

pub(crate) struct Preparation<'a> {
    pub compiler_path: &'a OsStr,
    pub dependencies: &'a [BTreeSet<PathBuf>],
}

fn dependency_paths(text: &str, directory: &Path) -> Result<BTreeSet<PathBuf>> {
    Ok(dependencies(text)?
        .into_iter()
        .map(|path| if path.is_absolute() { path } else { directory.join(path) })
        .collect())
}

fn compiler(
    cc: &[String],
    flags: &[String],
    directory: &Path,
    source_directory: &Path,
    path: Option<&OsStr>,
) -> Result<Command> {
    let mut compiler = command(cc, path)?;
    compiler
        .current_dir(directory)
        .args(flags)
        .arg("-I")
        .arg(source_directory);
    Ok(compiler)
}

pub(crate) fn scan_dependencies(
    source_directory: &Path,
    sources: &[&PathBuf],
    data: &Value,
    path: &OsStr,
) -> Result<Vec<BTreeSet<PathBuf>>> {
    let directory = Path::new(data["directory"].as_str().unwrap());
    let cc = words(data, "cc")?;
    let flags = words(data, "cflags")?;
    sources
        .iter()
        .map(|source| {
            let depfile = output(
                compiler(&cc, &flags, directory, source_directory, Some(path))?
                    .arg(source)
                    .args(["-M", "-MT", "nxrs_native", "-MF", "-"]),
            )?;
            dependency_paths(&depfile, directory)
        })
        .collect()
}

pub(crate) fn compile(
    source_directory: &Path,
    suffix: &str,
    target: &str,
    out: &Path,
    sources: &[&PathBuf],
    (context, preparation): (&Path, Option<Preparation<'_>>),
    mut directives: Vec<String>,
) -> Result<Vec<String>> {
    let data = read_context(context, target)?;
    let directory = Path::new(data["directory"].as_str().unwrap());
    let include = Path::new(data["include"].as_str().unwrap());
    let cc = words(&data, "cc")?;
    let ar = words(&data, "ar")?;
    let flags = words(&data, "cflags")?;
    let compiler_path = preparation.as_ref().map(|prep| prep.compiler_path);
    directives.push(format!("cargo:rerun-if-changed={}", context.display()));
    // Make creates and removes config.h.tmp even when config.h is unchanged.
    // Watch files, not generated directories. The frontend's context includes
    // the configured header inventory, so additions still invalidate Cargo.
    if compiler_path.is_none() {
        headers(include, &mut BTreeSet::new(), &mut directives)?;
        headers(source_directory, &mut BTreeSet::new(), &mut directives)?;
    }
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let fresh = crate::TempDir::new(out)?;
    let mut objects = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let object = fresh.0.join(format!("helper_{index}.o"));
        let dependency_file = fresh.0.join(format!("helper_{index}.d"));
        output(
            compiler(&cc, &flags, directory, source_directory, compiler_path)?
                .arg("-c")
                .arg(source)
                .arg("-o")
                .arg(&object)
                .args(["-MD", "-MT", "nxrs_native", "-MF"])
                .arg(&dependency_file),
        )?;
        let actual = dependency_paths(&crate::read(&dependency_file)?, directory)?;
        if let Some(prepared) = &preparation {
            if actual != prepared.dependencies[index] {
                return Err("native resource dependencies changed during compilation".into());
            }
        } else {
            for path in actual {
                input(&path, &mut directives)?;
            }
        }
        objects.push(object);
    }
    let name = format!("lib{suffix}_native.a");
    let archive = fresh.0.join(&name);
    output(
        command(&ar, compiler_path)?
            .current_dir(directory)
            .arg(&archive)
            .args(&objects),
    )?;
    if !archive.is_file() {
        return Err("native archive was not produced".into());
    }
    fs::rename(&archive, out.join(&name)).map_err(|e| e.to_string())?;
    directives.extend([
        format!("cargo:rustc-link-search=native={}", out.display()),
        format!("cargo:rustc-link-lib=static={suffix}_native"),
    ]);
    directives.sort();
    directives.dedup();
    Ok(directives)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selects_one_board_chip_or_fallback_variant() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let source = temp.0.join("ffi");
        let include = temp.0.join("include");
        fs::create_dir_all(include.join("nuttx")).unwrap();
        let config = include.join("nuttx/config.h");
        let common = source.join("common.c");
        let esp = source.join("chips/esp32s3/hook.c");
        let rp = source.join("chips/rp23xx/hook.c");
        let unbound = source.join("chips/unbound/hook.c");
        for path in [&common, &esp, &rp, &unbound] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let mut paths = vec![common.clone(), esp.clone(), rp.clone(), unbound.clone()];
        for (chip, leaf) in [("esp32s3", &esp), ("rp23xx", &rp), ("other", &unbound)] {
            fs::write(&config, format!("#define CONFIG_ARCH_CHIP \"{chip}\"\n")).unwrap();
            assert_eq!(sources(&source, &paths, &include).unwrap(), [&common, leaf]);
        }
        fs::remove_file(unbound).unwrap();
        assert!(sources(&source, &paths, &include).is_err());
        fs::write(&config, "#define CONFIG_ARCH_CHIP \"../esp32s3\"\n").unwrap();
        assert!(sources(&source, &paths, &include).is_err());

        let board = source.join("boards/esp32s3-m5-cores3/hook.c");
        fs::create_dir_all(board.parent().unwrap()).unwrap();
        fs::write(&board, "").unwrap();
        paths.push(board.clone());
        let chip = "#define CONFIG_ARCH_CHIP \"esp32s3\"\n";
        for (identity, leaf) in [
            ("#define CONFIG_ARCH_BOARD \"esp32s3-devkit\"\n", &esp),
            (
                concat!(
                    "#define CONFIG_ARCH_BOARD \"custom\"\n",
                    "#define CONFIG_ARCH_BOARD_CUSTOM_NAME \"esp32s3-m5-cores3\"\n",
                ),
                &board,
            ),
        ] {
            fs::write(&config, format!("{chip}{identity}")).unwrap();
            assert_eq!(sources(&source, &paths, &include).unwrap(), [&common, leaf]);
        }
        fs::write(&config, format!("{chip}#define CONFIG_ARCH_BOARD \"../escape\"\n")).unwrap();
        assert!(sources(&source, &paths, &include).is_err());
    }

    #[test]
    fn actual_helpers_use_configured_headers_and_replace_their_own_archive() {
        // Host compiler checks build ownership/invalidations; this is not target ABI qualification.
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let capability = temp.0.join("sensor");
        let source = capability.join("src/platform/nuttx/ffi");
        let include = temp.0.join("headers");
        let out = temp.0.join("out");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(include.join("nuttx")).unwrap();
        let config = include.join("nuttx/config.h");
        fs::write(&config, "#define DEVICE_ABI 17\n").unwrap();
        let helper = source.join("value.c");
        fs::write(
            &helper,
            "#include <nuttx/config.h>\nint device_value(void) { return DEVICE_ABI; }\n",
        )
        .unwrap();
        let context = temp.0.join("native.json");
        let data = json!({"schema":1,"target":"fixture-nuttx","directory":temp.0,"include":include,
            "config_sha256":hash(&config).unwrap(),"cc":["cc"],"ar":["ar","rcs"],"cflags":["-I",include.to_str().unwrap()]});
        crate::write_json(&context, &data).unwrap();
        let directives = compile(
            &capability,
            "sensor",
            "fixture-nuttx",
            &out,
            &[&helper],
            (&context, None),
            vec![],
        )
        .unwrap();
        assert!(directives.contains(&format!("cargo:rerun-if-changed={}", config.display())));
        assert!(!directives.contains(&format!("cargo:rerun-if-changed={}", include.display())));
        assert!(!directives.contains(&format!(
            "cargo:rerun-if-changed={}",
            include.join("nuttx").display()
        )));
        let archive = out.join("libsensor_native.a");
        let main = temp.0.join("main.c");
        fs::write(
            &main,
            "int device_value(void); int main(void) { return device_value() == 17 ? 0 : 1; }\n",
        )
        .unwrap();
        let binary = temp.0.join("witness");
        output(
            Command::new("cc")
                .arg(&main)
                .arg(&archive)
                .arg("-o")
                .arg(&binary),
        )
        .unwrap();
        assert!(Command::new(&binary).status().unwrap().success());
        fs::write(&config, "#define DEVICE_ABI 18\n").unwrap();
        assert!(compile(
            &capability,
            "sensor",
            "fixture-nuttx",
            &out,
            &[&helper],
            (&context, None),
            vec![]
        )
        .is_err());
        let mut changed = data;
        changed["config_sha256"] = json!(hash(&config).unwrap());
        crate::write_json(&context, &changed).unwrap();
        compile(
            &capability,
            "sensor",
            "fixture-nuttx",
            &out,
            &[&helper],
            (&context, None),
            vec![],
        )
        .unwrap();
        output(
            Command::new("cc")
                .arg(&main)
                .arg(&archive)
                .arg("-o")
                .arg(&binary),
        )
        .unwrap();
        assert!(!Command::new(&binary).status().unwrap().success());
    }
}
