//! Explicit target math requirements. Final instructions and library providers
//! are checked after linking; a configuration choice alone is not evidence.
use crate::{profile::Profile, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// GCC/AEABI floating helpers, including comparisons and integer conversions.
/// The final artifact checker reads the same classification.
pub(crate) fn runtime_symbols(nm: &str) -> BTreeSet<String> {
    let pattern = regex::Regex::new(include_str!("../nuttx/float-runtime-symbols.txt").trim()).unwrap();
    defined_symbols(nm).into_iter().filter(|symbol| pattern.is_match(symbol)).collect()
}

pub(crate) fn defined_symbols(nm: &str) -> BTreeSet<String> {
    nm.lines().filter_map(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        (fields.len() >= 3 && matches!(fields[fields.len() - 2], "T" | "W"))
            .then(|| fields[fields.len() - 1].to_owned())
    }).collect()
}

#[derive(Debug, Clone)]
pub(crate) struct Policy {
    pub(crate) f32_hardware: bool,
    arm: bool,
    settings: Value,
}

impl Policy {
    pub(crate) fn resolve(profile: &Profile) -> Result<Self> {
        let settings = profile.data.get("math").ok_or(
            "NuttX profiles must explicitly declare [math] library, f32 and f64; software arithmetic also needs software-reason",
        )?;
        if settings["library"] != "toolchain" {
            return Err("math.library must select toolchain; generic math fallback is not admitted".into());
        }
        let mode = |name: &str| match settings[name].as_str() {
            Some("hardware") => Ok(true),
            Some("software") => Ok(false),
            _ => Err(format!("math.{name} must explicitly select hardware or software")),
        };
        let (f32_hardware, f64_hardware) = (mode("f32")?, mode("f64")?);
        let target = profile.data["target"].as_str().unwrap_or("");
        let expected = match target {
            "xtensa-esp32s3-nuttx" | "thumbv8m.main-nuttx-eabihf" => (true, false),
            "thumbv8m.main-nuttx-eabi" => (false, false),
            "aarch64-nuttx-sim-darwin" => (true, true),
            _ => return Err(format!("math requirements are not qualified for target {target}")),
        };
        if (f32_hardware, f64_hardware) != expected {
            return Err(format!("math arithmetic modes contradict target {target}; select the matching target and explicit software allowance"));
        }
        if (!f32_hardware || !f64_hardware)
            && settings["software-reason"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Err("software arithmetic requires a nonempty math.software-reason".into());
        }
        let policy = Self { f32_hardware, arm: target.starts_with("thumb"), settings: settings.clone() };
        for (name, expected) in policy.native_settings() {
            for (field, value) in [("enable", "y"), ("disable", "n")] {
                if value != expected && profile.data["kconfig"][field].as_array()
                    .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(&name)))
                {
                    return Err(format!("kconfig.{field} {name} contradicts the explicit math requirements"));
                }
            }
            if let Some(items) = profile.data["kconfig"]["set"].as_array() {
                for item in items {
                    if let Some((key, value)) = item.as_str().and_then(|item| item.split_once('=')) {
                        if key == name && value != expected {
                            return Err(format!("kconfig.set {key}={value} contradicts the explicit math requirements"));
                        }
                    }
                }
            }
        }
        Ok(policy)
    }

    pub(crate) fn report(&self) -> Value {
        json!({"requirements":self.settings,"verification":"required after target link; see math-report.json"})
    }

    pub(crate) fn native_settings(&self) -> BTreeMap<String, String> {
        let mut result: BTreeMap<_, _> = [
            ("LIBM_TOOLCHAIN", "y"), ("LIBM", "n"), ("LIBM_NEWLIB", "n"),
            ("LIBM_LIBMCS", "n"), ("LIBM_OPENLIBM", "n"), ("LIBM_NONE", "n"),
            ("DEBUG_LINK_MAP", "y"),
        ].into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        if self.arm {
            result.insert("ARCH_FPU".into(), if self.f32_hardware { "y" } else { "n" }.into());
            result.insert("ARM_FPU_ABI_SOFT".into(), "n".into());
        }
        result
    }

    pub(crate) fn validate_config(&self, config: &str) -> Result<()> {
        for (name, value) in self.native_settings() {
            let enabled = config.lines().any(|line| line == format!("CONFIG_{name}=y"));
            if enabled != (value == "y") {
                return Err(format!("math requires CONFIG_{name}={value}; effective NuttX configuration differs"));
            }
        }
        Ok(())
    }

    pub(crate) fn validate_packages(&self, packages: &[String]) -> Result<()> {
        if packages.iter().any(|package| package.split_whitespace().next() == Some("libm")) {
            return Err("target dependencies select the portable Rust libm crate; enable their platform/std math implementation for this toolchain-math profile".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(target: &str, f32: &str, f64: &str) -> Profile {
        Profile::from_data(json!({"target":target,"math":{"library":"toolchain","f32":f32,"f64":f64,"software-reason":"qualification input"}}), vec![])
    }

    #[test]
    fn rejects_implicit_or_contradictory_math_and_unapproved_fallback() {
        assert!(Policy::resolve(&Profile::from_data(json!({"target":"xtensa-esp32s3-nuttx"}), vec![])).is_err());
        assert!(Policy::resolve(&profile("thumbv8m.main-nuttx-eabi", "hardware", "software")).is_err());
        assert!(Policy::resolve(&profile("xtensa-esp32s3-nuttx", "hardware", "hardware")).is_err());
        let mut p = profile("thumbv8m.main-nuttx-eabihf", "hardware", "software");
        p.data["math"].as_object_mut().unwrap().remove("software-reason");
        assert!(Policy::resolve(&p).is_err());
        let policy = Policy::resolve(&profile("thumbv8m.main-nuttx-eabihf", "hardware", "software")).unwrap();
        let mut conflicting = profile("thumbv8m.main-nuttx-eabihf", "hardware", "software");
        conflicting.data["kconfig"] = json!({"set":["ARCH_FPU=n"]});
        assert!(Policy::resolve(&conflicting).is_err());
        assert!(policy.validate_config("CONFIG_LIBM_TOOLCHAIN=y\nCONFIG_DEBUG_LINK_MAP=y\n").is_err());
        assert!(policy.validate_config("CONFIG_LIBM_TOOLCHAIN=y\nCONFIG_DEBUG_LINK_MAP=y\nCONFIG_ARCH_FPU=y\nCONFIG_ARM_FPU_ABI_SOFT=y\n").is_err());
        assert!(policy.validate_config("CONFIG_LIBM_TOOLCHAIN=y\nCONFIG_DEBUG_LINK_MAP=y\nCONFIG_ARCH_FPU=y\n").is_ok());
        assert!(policy.validate_packages(&["libm v0.2.16".into()]).is_err());
        assert!(policy.validate_packages(&["libm-sys v1.0.0".into()]).is_ok());
    }
}
