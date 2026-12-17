use crate::{Result, TempDir};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default)]
pub(crate) struct ConfigTools {
    path: Option<OsString>,
    python_path: Option<PathBuf>,
    _bin: Option<TempDir>,
}

impl ConfigTools {
    pub fn prepare(root: &Path, path: &OsStr) -> Result<Self> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (root, path);
            Ok(Self::default())
        }
        #[cfg(target_os = "macos")]
        Self::prepare_macos(root, path)
    }

    pub fn command(&self, mut command: Command) -> Command {
        if let Some(path) = &self.path {
            command.env("PATH", path);
        }
        if let Some(path) = &self.python_path {
            command.env("PYTHONPATH", path);
        }
        command
    }

    #[cfg(target_os = "macos")]
    fn prepare_macos(root: &Path, path: &OsStr) -> Result<Self> {
        use crate::{fetch_verified, find_program_on_path, read};
        use std::{env, fs, iter, os::unix::fs::PermissionsExt};

        let python = super::kconfig_python(path)?;
        let pinned_python = Command::new(&python)
            .args([
                "-c",
                "import kconfiglib; raise SystemExit(kconfiglib.VERSION != (14, 1, 0))",
            ])
            .output()
            .map_err(|error| format!("checking Python for NuttX Kconfig: {error}"))?
            .status
            .success();
        let needs_tweak = find_program_on_path("kconfig-tweak", path).is_err();
        let needs_olddefconfig =
            !pinned_python || find_program_on_path("olddefconfig", path).is_err();
        if !needs_tweak && !needs_olddefconfig {
            return Ok(Self::default());
        }

        let cache = root.join("target/nxrs-config");
        let python_path = if pinned_python {
            None
        } else {
            let wheel = cache.join("kconfiglib-14.1.0-py2.py3-none-any.whl");
            fetch_verified(
                "https://files.pythonhosted.org/packages/8a/f1/d98a89231e779b079b977590efcc31249d959c8f1d4b5858cad69695ff9c/kconfiglib-14.1.0-py2.py3-none-any.whl",
                "edcd35a20e7e138a9a9e96149027f805f785e818d2eae400b6fa8b0c8845114a",
                145875,
                &wheel,
            )
            .map_err(|error| format!("preparing Kconfiglib for macOS: {error}"))?;
            Some(wheel)
        };
        let temp_dir = env::temp_dir()
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let bin = TempDir::new(&temp_dir)?;
        let executable = |name: &str, contents: &str| -> Result<()> {
            let file = bin.0.join(name);
            fs::write(&file, contents)
                .and_then(|_| fs::set_permissions(&file, fs::Permissions::from_mode(0o755)))
                .map_err(|error| format!("{}: {error}", file.display()))
        };
        if needs_olddefconfig {
            let python = python
                .to_str()
                .ok_or("NuttX Kconfig Python path must be UTF-8")?;
            executable(
                "olddefconfig",
                &format!(
                    "#!/bin/sh\nexec {} -m olddefconfig \"$@\"\n",
                    crate::shell_quote(python),
                ),
            )?;
        }
        if needs_tweak {
            let template = cache.join("kconfig-tweak-9484147c.in");
            fetch_verified(
                "https://raw.githubusercontent.com/patacongo/tools/9484147c12d051014f854852d59c21d75a9616bd/kconfig-frontends/utils/kconfig-tweak.in",
                "a847ac38cc80d77f5c3ef87976b912816b8d1b4546867920ccba3451a4e99790",
                4606,
                &template,
            )
            .map_err(|error| format!("preparing kconfig-tweak for macOS: {error}"))?;
            executable(
                "kconfig-tweak",
                &read(&template)?.replace("@CONFIG_@", "CONFIG_"),
            )?;
        }
        let path = env::join_paths(iter::once(bin.0.clone()).chain(env::split_paths(path)))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            path: Some(path),
            python_path,
            _bin: Some(bin),
        })
    }
}
