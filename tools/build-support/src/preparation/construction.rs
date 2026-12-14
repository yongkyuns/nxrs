//! Source check for consumers in Cargo's selected production path-package graph.
//!
//! This is the external-product counterpart of check-architecture.py, not a
//! Rust visibility or native-resource reservation mechanism. Catalogue factories
//! and HAL implementations remain responsible for their construction contract.
//! Like the repository audit, it reserves construction paths/imports in consumer
//! source without resolving whether the name refers to a HAL or a local module.
use crate::{read, Result};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, sync::LazyLock};

pub(super) fn check(directory: &Path, manifest: &Value, generated: &Path) -> Result<()> {
    let mut sources = BTreeSet::new();
    collect(&directory.join("src"), directory, generated, &mut sources)?;
    for target in
        std::iter::once(&manifest["lib"]).chain(manifest["bin"].as_array().into_iter().flatten())
    {
        if let Some(path) = target["path"].as_str() {
            let path = directory.join(path);
            // Custom target locations may have sibling Rust modules. Normal
            // build output and nested packages are excluded by collect().
            collect(path.parent().unwrap(), directory, generated, &mut sources)?;
        }
    }
    static CONSTRUCTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\buse\s+[^;]*\b(?:r#)?construction\b|::\s*(?:r#)?construction\b|\b(?:r#)?construction\s*::").unwrap()
    });
    for path in sources {
        let source = read(&path)?;
        let code = code_only(&source);
        if let Some(found) = CONSTRUCTION.find(&code) {
            let line = code[..found.start()]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1;
            return Err(format!(
                "{}:{line}: {} uses the construction API; applications and services must use named device accessors from the selected catalogue",
                path.display(),
                manifest["package"]["name"].as_str().unwrap_or("consumer")
            ));
        }
    }
    Ok(())
}

fn collect(
    path: &Path,
    package: &Path,
    generated: &Path,
    sources: &mut BTreeSet<std::path::PathBuf>,
) -> Result<()> {
    if path.starts_with(generated) || !path.exists() {
        return Ok(());
    }
    if path.is_file() {
        if path.extension().is_some_and(|extension| extension == "rs")
            && path.file_name().is_none_or(|name| name != "build.rs")
        {
            sources.insert(path.to_path_buf());
        }
        return Ok(());
    }
    if path.is_symlink() || (path != package && path.join("Cargo.toml").is_file()) {
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.')
            || matches!(
                name.as_ref(),
                "target" | "out" | "tests" | "examples" | "benches"
            )
        {
            continue;
        }
        collect(&entry.path(), package, generated, sources)?;
    }
    Ok(())
}

/// Hide comments and literals while retaining byte positions and line numbers.
/// No macro expansion, name resolution or cfg evaluation is attempted.
fn code_only(source: &str) -> String {
    static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)//|/\*|r(#{0,255})"|"(?:\\.|[^"\\])*"|'(?:\\(?:u\{[^}]*\}|x[0-9a-fA-F]{2}|.)|[^'\\])'"#).unwrap()
    });
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*|\*/").unwrap());
    let mut code = source.as_bytes().to_vec();
    let mut cursor = 0;
    while let Some(found) = LITERAL.captures_at(source, cursor) {
        let token = found.get(0).unwrap();
        cursor = token.end();
        match token.as_str() {
            "//" => cursor += source[cursor..].find('\n').unwrap_or(source.len() - cursor),
            "/*" => {
                let mut depth = 1;
                while depth != 0 {
                    let Some(delimiter) = BLOCK.find_at(source, cursor) else {
                        cursor = source.len();
                        break;
                    };
                    depth += if delimiter.as_str() == "/*" { 1 } else { -1 };
                    cursor = delimiter.end();
                }
            }
            _ => {
                if let Some(hashes) = found.get(1) {
                    let end = format!("\"{}", hashes.as_str());
                    cursor = source[cursor..]
                        .find(&end)
                        .map_or(source.len(), |offset| cursor + offset + end.len());
                }
            }
        }
        for byte in &mut code[token.start()..cursor] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(code).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TempDir;
    use serde_json::json;

    #[test]
    fn comments_and_literals_do_not_hide_following_construction_use() {
        let source = r###"
// motion::construction
/* outer /* nested */ position::{construction} */
const TEXT: &str = "escaped \" motion::construction";
const RAW: &str = r##"a quote \"# motion::construction"##;
const QUOTE: char = '"';
fn borrow<'a>(text: &'a str) -> &'a str { text }
use motion::{construction::Instance};
"###;
        let code = code_only(source);
        assert_eq!(code.matches("construction").count(), 1);
        assert!(code.contains("use motion::{construction::Instance}"));
        assert!(code.contains("fn borrow<'a>"));
        assert_eq!(code.lines().count(), source.lines().count());
    }

    #[test]
    fn source_roots_exclude_build_output_and_nested_packages() {
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        for path in [
            "src/main.rs",
            "build.rs",
            "target/generated.rs",
            "out/generated.rs",
            "tests/fixture.rs",
            "prepared/generated.rs",
            "src/nested/Cargo.toml",
            "src/nested/src/lib.rs",
        ] {
            let path = temp.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "use motion::construction::Instance;").unwrap();
        }
        // A field or local variable with this name is not a construction path.
        fs::write(temp.0.join("src/main.rs"), "struct Build { construction: bool }\nfn main() { let Build { construction } = Build { construction: true }; }\n").unwrap();
        let manifest = json!({"package":{"name":"product"},"bin":[{"path":"app.rs"}]});
        fs::write(temp.0.join("app.rs"), "fn main() {}\n").unwrap();
        let generated = temp.0.join("prepared");
        check(&temp.0, &manifest, &generated).unwrap();
        fs::write(
            temp.0.join("src/owner.rs"),
            "use motion::{construction as factory};\n",
        )
        .unwrap();
        let error = check(&temp.0, &manifest, &generated).unwrap_err();
        let expected = format!("{}:1", temp.0.join("src").join("owner.rs").display());
        assert!(error.contains(&expected), "{error}");
        assert!(error.contains("named device accessors"), "{error}");
    }
}
