use super::{resolver_command, write_request, Configuration};
use crate::{read_json, Result, TempDir};
use serde_json::{Map, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
};

/// One Kconfiglib model in the environment of NuttX's Make recipe.
pub(crate) struct LiveModel {
    child: Child,
    output: Option<BufReader<std::process::ChildStdout>>,
    files: TempDir,
    symbols: Map<String, Value>,
}

impl LiveModel {
    pub fn start(
        root: &Path,
        nuttx: &Path,
        seed: &str,
        config: &Configuration,
        make: Command,
    ) -> Result<(Self, Value)> {
        let files = TempDir::new(&env::temp_dir().canonicalize().map_err(|e| e.to_string())?)?;
        let query = files.0.join("request.json");
        write_request(nuttx, seed, config, &query, true)?;
        let stderr = fs::File::create(files.0.join("stderr")).map_err(|e| e.to_string())?;
        let mut child = resolver_command(
            root,
            nuttx,
            &query,
            &files.0.join("report.json"),
            true,
            make,
        )?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("could not start the NuttX config editor: {e}"))?;
        let output = child.stdout.take().map(BufReader::new);
        let mut live = Self {
            child,
            output,
            files,
            symbols: Map::new(),
        };
        let report = live.read_report()?;
        Ok((live, report))
    }

    pub fn resolve(&mut self, nuttx: &Path, seed: &str, config: &Configuration) -> Result<Value> {
        write_request(
            nuttx,
            seed,
            config,
            &self.files.0.join("request.json"),
            true,
        )?;
        self.read_report()
    }

    fn read_report(&mut self) -> Result<Value> {
        use std::io::Write;
        if self.child.stdin.as_mut().unwrap().write_all(b"\n").is_err() {
            return Err(self.failure());
        }
        let output = self.output.as_mut().unwrap();
        let mut line = String::new();
        loop {
            if output.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err(self.failure());
            }
            if line.trim_end() == "nxrs-kconfig-report" {
                break;
            }
            line.clear();
        }
        let mut report = read_json(&self.files.0.join("report.json"))?;
        let Value::Object(changed) = report["symbols"].take() else {
            return Err("missing live Kconfig report".into());
        };
        self.symbols.extend(changed);
        report["symbols"] = Value::Object(self.symbols.clone());
        Ok(report)
    }

    fn failure(&mut self) -> String {
        self.child.stdin.take();
        self.output.take();
        let _ = self.child.wait();
        let details = fs::read_to_string(self.files.0.join("stderr")).unwrap_or_default();
        format!("NuttX configuration worker stopped.\n{details}")
    }
}

impl Drop for LiveModel {
    fn drop(&mut self) {
        self.child.stdin.take();
        self.output.take();
        let _ = self.child.wait();
    }
}
