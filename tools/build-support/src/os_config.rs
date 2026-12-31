//! Admission of OS operations from the verified, effective NuttX configuration.

const RAMLOG_REQUIRED: &[(&str, &str)] = &[
    ("CONFIG_BUILD_FLAT", "1"),
    ("CONFIG_SYSLOG", "1"),
    ("CONFIG_RAMLOG", "1"),
    ("CONFIG_RAMLOG_SYSLOG", "1"),
    ("CONFIG_RAMLOG_NONBLOCKING", "1"),
    ("CONFIG_RAMLOG_BUFSIZE", "4104"),
    ("CONFIG_SYSLOG_MAX_CHANNELS", "1"),
    ("CONFIG_SYSLOG_BUFFER", "1"),
    ("CONFIG_SYSLOG_BUFSIZE", "384"),
];
const RAMLOG_FORBIDDEN: &[&str] = &[
    "CONFIG_ARCH_SYSLOG",
    "CONFIG_SYSLOG_NONE",
    "CONFIG_SYSLOG_REGISTER",
    "CONFIG_SYSLOG_IOCTL",
    "CONFIG_SYSLOG_INTBUFFER",
    "CONFIG_SYSLOG_DEFAULT",
    "CONFIG_SYSLOG_CHAR",
    "CONFIG_SYSLOG_CHARDEV",
    "CONFIG_SYSLOG_CONSOLE",
    "CONFIG_CONSOLE_SYSLOG",
    "CONFIG_SYSLOG_FILE",
    "CONFIG_SYSLOG_STREAM",
    "CONFIG_SYSLOG_RPMSG",
    "CONFIG_SYSLOG_RPMSG_SERVER",
    "CONFIG_SYSLOG_RTT",
    "CONFIG_SYSLOG_CDCACM",
    "CONFIG_SYSLOG_TO_SCHED_NOTE",
];

pub(crate) fn directives(header: &str, time: bool, syslog: bool) -> crate::Result<Vec<String>> {
    let config = |name: &str| {
        header.lines().find_map(|line| {
            let (key, value) = line
                .strip_prefix("#define ")?
                .split_once(char::is_whitespace)?;
            (key == name).then_some(value.trim())
        })
    };
    let mut output = Vec::new();
    if time && config("CONFIG_RTC_HIRES").is_none() {
        output.push("cargo:rustc-cfg=os_clock_available".into());
        if config("CONFIG_CLOCK_TIMEKEEPING") == Some("1")
            && config("CONFIG_CLOCK_ADJTIME") == Some("1")
        {
            output.push("cargo:rustc-cfg=os_clock_slew".into());
        }
    }
    if syslog {
        for &(name, value) in RAMLOG_REQUIRED {
            if config(name) != Some(value) {
                return Err(format!("NuttX RAM syslog requires {name}={value}"));
            }
        }
        for &name in RAMLOG_FORBIDDEN {
            if config(name).is_some() {
                return Err(format!("NuttX RAM syslog requires {name} to be disabled"));
            }
        }
        let path = config("CONFIG_SYSLOG_DEVPATH")
            .and_then(|value| serde_json::from_str::<String>(value).ok())
            .filter(|path| path.starts_with('/') && !path.contains(['\0', '\r', '\n']))
            .ok_or("NuttX RAM syslog requires a valid absolute CONFIG_SYSLOG_DEVPATH")?;
        output.push(format!("cargo:rustc-env=NXRS_SYSLOG_DEVICE={path}"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(entries: &[(&str, &str)]) -> String {
        entries
            .iter()
            .map(|(name, value)| format!("#define {name} {value}\n"))
            .collect()
    }

    #[test]
    fn only_independent_monotonic_clock_admits_clock_control() {
        for (symbols, available, slew) in [
            (vec![], true, false),
            (vec![("CONFIG_CLOCK_TIMEKEEPING", "1")], true, false),
            (vec![("CONFIG_CLOCK_ADJTIME", "1")], true, false),
            (
                vec![
                    ("CONFIG_CLOCK_TIMEKEEPING", "1"),
                    ("CONFIG_CLOCK_ADJTIME", "1"),
                ],
                true,
                true,
            ),
            (vec![("CONFIG_RTC_HIRES", "1")], false, false),
            (
                vec![
                    ("CONFIG_CLOCK_TIMEKEEPING", "1"),
                    ("CONFIG_CLOCK_ADJTIME", "1"),
                    ("CONFIG_RTC_HIRES", "1"),
                ],
                false,
                false,
            ),
        ] {
            let config = header(&symbols);
            let output = directives(&config, true, false).unwrap();
            assert_eq!(
                output
                    .iter()
                    .any(|s| s == "cargo:rustc-cfg=os_clock_available"),
                available
            );
            assert_eq!(
                output.iter().any(|s| s == "cargo:rustc-cfg=os_clock_slew"),
                slew
            );
            assert!(directives(&config, false, false).unwrap().is_empty());
        }
    }

    #[test]
    fn only_the_qualified_native_ram_ring_is_admitted() {
        let mut symbols = RAMLOG_REQUIRED.to_vec();
        symbols.push(("CONFIG_SYSLOG_DEVPATH", "\"/dev/ramlog\""));
        let expected = ["cargo:rustc-env=NXRS_SYSLOG_DEVICE=/dev/ramlog"];
        assert_eq!(
            directives(&header(&symbols), false, true).unwrap(),
            expected
        );
        assert!(directives(&header(&symbols), false, false)
            .unwrap()
            .is_empty());
        for index in 0..symbols.len() {
            let mut missing = symbols.clone();
            missing.remove(index);
            assert!(directives(&header(&missing), false, true)
                .unwrap_err()
                .contains(symbols[index].0));
        }
        for name in RAMLOG_FORBIDDEN {
            let mut conflicting = symbols.clone();
            conflicting.push((name, "1"));
            assert!(directives(&header(&conflicting), false, true)
                .unwrap_err()
                .contains(name));
        }
        for (name, value) in [
            ("CONFIG_RAMLOG_BUFSIZE", "4096"),
            ("CONFIG_SYSLOG_MAX_CHANNELS", "2"),
            ("CONFIG_SYSLOG_BUFSIZE", "64"),
            ("CONFIG_SYSLOG_DEVPATH", "\"relative\""),
            ("CONFIG_SYSLOG_DEVPATH", r#""/dev/kmsg\n""#),
            ("CONFIG_SYSLOG_DEVPATH", r#""/dev/kmsg\u0000""#),
        ] {
            let mut invalid = symbols.clone();
            invalid.iter_mut().find(|entry| entry.0 == name).unwrap().1 = value;
            assert!(directives(&header(&invalid), false, true)
                .unwrap_err()
                .contains(name));
        }
        symbols.push(("CONFIG_SMP", "1"));
        assert_eq!(
            directives(&header(&symbols), false, true).unwrap(),
            expected
        );
    }
}
