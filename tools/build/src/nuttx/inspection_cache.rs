use crate::{build, hash, hash_bytes, read, read_json, reuse, source, write_json, Result, TempDir};
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

// The receipt exists only when all users of the tree have stopped. A crashed
// editor's orphaned Make process may still use its generation, so the next
// writer allocates a different path rather than rebuilding in that directory.
struct Cache {
    root: PathBuf,
    lock: fs::File,
    receipt: Option<Value>,
}

pub(super) struct Directory {
    pub path: PathBuf,
    cache: Option<Cache>,
    _temporary: Option<TempDir>,
}

impl Directory {
    pub fn open(root: &Path, identity: Option<&Value>) -> Result<(Self, Option<String>)> {
        if let Some(identity) = identity {
            // Read-only checkouts and simultaneous editors can still configure.
            if let Ok(cached) = Self::cached(root, identity) {
                return Ok(cached);
            }
        }
        let parent = env::temp_dir()
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let directory = TempDir::new(&parent)?;
        Ok((
            Self {
                path: directory.0.clone(),
                cache: None,
                _temporary: Some(directory),
            },
            None,
        ))
    }

    fn cached(root: &Path, identity: &Value) -> Result<(Self, Option<String>)> {
        let root = build::prepare_output(root, &root.join("target/nxrs-config/inspection"))?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(".nxrs-build.json"))
            .map_err(|error| error.to_string())?;
        lock.try_lock().map_err(|error| error.to_string())?;
        let marker = root.join("prepared.json");
        let old = read_json(&marker).ok();
        crate::remove_file(&marker)?;

        let reusable = old.and_then(|record| {
            if record["schema"] != 1 || record["inputs"] != *identity {
                return None;
            }
            let name = record["tree"].as_str()?;
            if !generation(name) {
                return None;
            }
            let path = root.join(name);
            for directory in [&path, &path.join("nuttx"), &path.join("apps")] {
                if !directory.symlink_metadata().ok()?.is_dir() {
                    return None;
                }
            }
            let seed = read(&path.join("board.config")).ok()?;
            (record["seed"] == hash_bytes(seed.as_bytes())).then_some((path, record, seed))
        });
        let (path, receipt, seed) = match reusable {
            Some((path, record, seed)) => (path, Some(record), Some(seed)),
            None => {
                let id = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|error| error.to_string())?
                    .as_nanos();
                let path = root.join(format!("tree-{}-{id}", std::process::id()));
                fs::create_dir(&path).map_err(|error| error.to_string())?;
                (path, None, None)
            }
        };
        for entry in fs::read_dir(&root)
            .map_err(|error| error.to_string())?
            .flatten()
        {
            let candidate = entry.path();
            if candidate != path
                && entry.file_name().to_str().is_some_and(generation)
                && entry.file_type().is_ok_and(|metadata| metadata.is_dir())
            {
                // On hosts that keep open directories alive, retry cleanup on reopen.
                let _ = crate::remove_dir(&candidate);
            }
        }
        let cache = Cache {
            root,
            lock,
            receipt,
        };
        Ok((
            Self {
                path,
                cache: Some(cache),
                _temporary: None,
            },
            seed,
        ))
    }

    pub fn complete(&mut self, identity: &Value, seed: &str) -> Result<()> {
        if let Some(cache) = &mut self.cache {
            reuse::write_if_changed(&self.path.join("board.config"), seed.as_bytes())?;
            cache.receipt = Some(json!({
                "schema": 1,
                "inputs": identity,
                "seed": hash_bytes(seed.as_bytes()),
                "tree": self.path.file_name().and_then(|name| name.to_str()),
            }));
        }
        Ok(())
    }

    pub fn invalidate(&mut self) {
        if let Some(cache) = &mut self.cache {
            cache.receipt = None;
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        if let Some(cache) = &self.cache {
            if let Some(receipt) = &cache.receipt {
                let _ = write_json(&cache.root.join("prepared.json"), receipt);
                // A duplicate descriptor may outlive this owner briefly.
                // Release the lock after publishing the completed tree.
                let _ = cache.lock.unlock();
            }
        }
    }
}

fn generation(name: &str) -> bool {
    name.strip_prefix("tree-")
        .and_then(|suffix| suffix.split_once('-'))
        .is_some_and(|(pid, id)| pid.parse::<u32>().is_ok() && id.parse::<u128>().is_ok())
}

pub(super) fn inputs(root: &Path, board: &Value, iram: Option<&Path>) -> Result<Value> {
    Ok(json!({
        "nuttx": source::revision(root, "nuttx")?,
        "apps": source::revision(root, "nuttx-apps")?,
        "source_inputs": hash_bytes(reuse::snapshot(root, &[
            "upstream/build-patches.json",
            "upstream/nuttx/release.json",
            "upstream/nuttx/patches",
            "upstream/nuttx-apps/patches",
            "tools/build/nuttx/std-app",
        ])?.to_string().as_bytes()),
        "iram": iram.map(hash).transpose()?,
        "host": [env::consts::OS, env::consts::ARCH],
        "board": board,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_reopens_clean_trees_and_isolates_active_or_interrupted_editors() {
        let fixture = TempDir::new(&env::temp_dir()).unwrap();
        let root = fixture.0.canonicalize().unwrap();
        let identity = json!({"board": "test"});
        let (mut owner, seed) = Directory::open(&root, Some(&identity)).unwrap();
        let prepared = owner.path.clone();
        assert!(seed.is_none());
        for name in ["nuttx", "apps"] {
            fs::create_dir(prepared.join(name)).unwrap();
        }
        owner.complete(&identity, "CONFIG_TEST=y\n").unwrap();
        let (concurrent, seed) = Directory::open(&root, Some(&identity)).unwrap();
        assert_ne!(concurrent.path, prepared);
        assert!(seed.is_none());
        // A concurrent subprocess can temporarily retain a duplicate handle.
        let inherited = owner.cache.as_ref().unwrap().lock.try_clone().unwrap();
        drop(owner);
        let (mut reopened, seed) = Directory::open(&root, Some(&identity)).unwrap();
        assert_eq!(reopened.path, prepared);
        assert_eq!(seed.as_deref(), Some("CONFIG_TEST=y\n"));
        drop(inherited);
        reopened.invalidate();
        drop(reopened);
        let (recovered, seed) = Directory::open(&root, Some(&identity)).unwrap();
        assert_ne!(recovered.path, prepared);
        assert!(seed.is_none());
    }
}
