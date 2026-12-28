//! Native Kconfig inputs, mandatory constraints, and finalized build identity.
use crate::{
    boot,
    build::{kconfig_value, App, Options},
    hash, hash_bytes,
    mutex_policy::MutexPolicy,
    profile::{NativeAssignments, Profile, KCONFIG_DEFAULT},
    read, reuse, Result,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

mod host;
pub(crate) use host::ConfigTools;
mod live;
pub(crate) use live::LiveModel;

const EXCLUSIVE_WIFI_CONFLICTS: &[&str] = &["NETINIT_DHCPC", "WIRELESS_WAPI", "SYSTEM_DHCPC_RENEW"];
const EXCLUSIVE_WIFI_NSH_DISABLE: &[&str] = &["NSH_DISABLE_IFCONFIG", "NSH_DISABLE_IFUPDOWN"];

pub(crate) fn line(key: &str, value: &str) -> String {
    if value == "n" {
        format!("# CONFIG_{key} is not set")
    } else {
        format!("CONFIG_{key}={value}")
    }
}
const PREPARATION_OWNED: &[&str] = &[
        "APPS_DIR",
        "BASE_DEFCONFIG",
        "ARCH_BOARD_CUSTOM_DIR",
        "ARCH_BOARD_CUSTOM_DIR_RELPATH",
        "CYW43439_FIRMWARE_BIN_PATH",
        "CYW43439_FIRMWARE_LEN",
        "CYW43439_BLUETOOTH_FIRMWARE_BIN_PATH",
];

fn preparation_owned(name: &str) -> bool {
    PREPARATION_OWNED.contains(&name)
}

pub(crate) fn assignment(text: &str) -> Option<(&str, &str)> {
    if let Some(key) = text
        .strip_prefix("# CONFIG_")
        .and_then(|s| s.strip_suffix(" is not set"))
    {
        return Some((key, "n"));
    }
    text.strip_prefix("CONFIG_")?.split_once('=')
}

#[derive(Debug, Clone)]
struct Request {
    value: String,
    source: String,
    command_line: bool,
    fragment_order: usize,
}

impl Request {
    fn json(&self) -> Value {
        json!({
            "value": self.value,
            "source": self.source,
            "command_line": self.command_line,
            "fragment_order": self.fragment_order,
        })
    }
}

fn explicit_requests(
    profile: &Profile,
    options: &Options,
) -> Result<BTreeMap<String, Vec<Request>>> {
    let mut history = BTreeMap::<String, Vec<Request>>::new();
    for (index, layer) in profile.native_layers().enumerate() {
        let fragment_order = index + 1;
        let path = &layer.path;
        let contents = match &layer.assignments {
            NativeAssignments::Values(values) => {
                for (key, value) in values {
                    if value == KCONFIG_DEFAULT {
                        history.remove(key);
                        continue;
                    }
                    history.entry(key.clone()).or_default().push(Request {
                        value: value.clone(),
                        source: format!("{}:kconfig.values.{key}", path.display()),
                        command_line: false,
                        fragment_order,
                    });
                }
                continue;
            }
            NativeAssignments::Fragment(contents) => contents,
        };
        add_fragment(&mut history, &path.display().to_string(), contents, Some(fragment_order))?;
    }
    for (key, value) in options.kconfig()? {
        history.entry(key).or_default().push(Request {
            value,
            source: "command line".into(),
            command_line: true,
            fragment_order: 0,
        });
    }
    Ok(history)
}

fn add_fragment(
    history: &mut BTreeMap<String, Vec<Request>>,
    source: &str,
    contents: &str,
    fragment_order: Option<usize>,
) -> Result<()> {
    for (index, raw) in contents.lines().enumerate() {
        let raw = raw.trim();
        if raw.is_empty() || (raw.starts_with('#') && !raw.starts_with("# CONFIG_")) {
            continue;
        }
        if raw.starts_with("# CONFIG_")
            && !raw.ends_with(" is not set")
            && !raw.ends_with(" not set")
        {
            // Comments mentioning a symbol need not be assignments.
            continue;
        }
        let source = format!("{source}:{}", index + 1);
        let fragment_order = fragment_order.unwrap_or(index + 1);
        let (key, value) = assignment(raw)
            .ok_or_else(|| format!("{source}: expected a native Kconfig assignment"))?;
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !kconfig_value(value)
        {
            return Err(format!("{source}: malformed Kconfig assignment for {key}"));
        }
        let entries = history.entry(key.into()).or_default();
        if let Some(previous) = entries.last().filter(|previous| {
            previous.fragment_order == fragment_order && previous.value != value
        }) {
            return Err(format!(
                "{source}: contradictory CONFIG_{key} request from {}",
                previous.source
            ));
        }
        entries.push(Request {
            value: value.into(),
            source,
            command_line: false,
            fragment_order,
        });
    }
    Ok(())
}

pub fn configure(path: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    configure_in_order(path, values, &BTreeMap::new())
}

fn configure_in_order(
    path: &Path,
    values: &BTreeMap<String, String>,
    requests: &BTreeMap<String, Vec<Request>>,
) -> Result<()> {
    for (key, value) in values {
        if !key
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b.is_ascii_digit() || b == b'_')
            || key.is_empty()
            || value.contains(['\n', '\r', '\0'])
        {
            return Err(format!("invalid Kconfig assignment for {key}"));
        }
    }
    let text = read(path)?;
    let mut result = String::new();
    for current in text.lines() {
        let key = assignment(current).map(|(key, _)| key);
        if !key.is_some_and(|k| values.contains_key(k)) {
            result.push_str(current);
            result.push('\n');
        }
    }
    // Kconfiglib picks the last enabled member of a choice. Write requests
    // after defaults, ordered by fragment and then by direct CLI overrides.
    let mut ordered: Vec<_> = values.iter().collect();
    ordered.sort_by_key(|(key, _)| {
        requests
            .get(*key)
            .and_then(|entries| entries.last())
            .map(|request| (request.command_line, request.fragment_order))
            .unwrap_or_default()
    });
    for (key, value) in ordered {
        result.push_str(&line(key, value));
        result.push('\n');
    }
    fs::write(path, result).map_err(|e| e.to_string())
}
fn equivalent(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    let hex = |value: &str| value.starts_with("0x") || value.starts_with("0X");
    if hex(left) || hex(right) {
        let parse = |value: &str| {
            let digits = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")).unwrap_or(value);
            u64::from_str_radix(digits, 16).ok()
        };
        parse(left)
            .zip(parse(right))
            .is_some_and(|(left, right)| left == right)
    } else {
        left.parse::<i64>()
            .ok()
            .zip(right.parse::<i64>().ok())
            .is_some_and(|(left, right)| left == right)
    }
}

pub fn required(config: &str, requirements: &[String]) -> Result<()> {
    let actual: BTreeMap<_, _> = config.lines().filter_map(assignment).collect();
    for value in requirements {
        let satisfied = if let Some((key, expected)) = assignment(value) {
            equivalent(actual.get(key).copied().unwrap_or("n"), expected)
        } else {
            config.lines().any(|line| line == value)
        };
        if !satisfied {
            return Err(format!("unresolved NuttX requirement: {value}"));
        }
    }
    Ok(())
}

pub(crate) const ESP32S3_KERNEL_OFFSET: u64 = 0x10000;
pub(crate) const ESP32S3_KERNEL_SIZE: u64 = 0x80000;
// Match the pinned ESP32-S3 PREBUILD formula before compiling Rust helpers.
pub(crate) const ESP32S3_USERSPACE: u64 = 0x3c000030 + ESP32S3_KERNEL_SIZE;

const WIFI_ASSOCIATION_WAIT: &str = "ESPRESSIF_WIFI_ASSOCIATION_WAIT";

fn wifi_association_wait(profile: &Profile) -> bool {
    profile.data["target"] == "xtensa-esp32s3-nuttx" && profile.wifi_exclusive_station()
}

fn standard(profile: &Profile, protected: bool) -> BTreeMap<String, String> {
    let mut v = BTreeMap::new();
    if wifi_association_wait(profile) {
        v.insert(WIFI_ASSOCIATION_WAIT.into(), "y".into());
    }
    if let Some(board) = profile.native_board() {
        v.extend([
            ("ARCH_BOARD_CUSTOM".into(), "y".into()),
            (
                "ARCH_BOARD_CUSTOM_NAME".into(),
                format!("\"{}\"", board.name),
            ),
            ("ARCH_BOARD_CUSTOM_DIR".into(), "\"../board\"".into()),
            ("ARCH_BOARD_CUSTOM_DIR_RELPATH".into(), "y".into()),
        ]);
    }
    for key in [
        "EXAMPLES_NXRS_STD_APP",
        "FS_LARGEFILE",
        "DEV_URANDOM",
        "SCHED_WAITPID",
        "SCHED_HAVE_PARENT",
        "SCHED_CHILD_STATUS",
    ] {
        v.insert(key.into(), "y".into());
    }
    if !protected {
        v.insert("TLS_GLOBAL_KEYS".into(), "y".into());
    }
    if profile.data.get("init").is_none() {
        // Keep the console available to inspect a running application in diagnostic builds.
        let background_disabled = if diagnostics_enabled(profile) { "n" } else { "y" };
        v.insert("NSH_DISABLEBG".into(), background_disabled.into());
        v.insert("NSH_ARGCAT".into(), "y".into());
    }
    for (key, value) in [
        ("TLS_NELEM", "16"),
        ("TLS_DTOR_ITERATIONS", "4"),
        ("TLS_NCLEANUP", "16"),
        ("RR_INTERVAL", "10"),
    ] {
        v.insert(key.into(), value.into());
    }
    v
}

fn protected_config() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("BUILD_PROTECTED".into(), "y".into()),
        ("ESP32S3_WCL".into(), "y".into()),
        ("ESP32S3_APP_FORMAT_LEGACY".into(), "y".into()),
        ("RAW_BINARY".into(), "y".into()),
        (
            "ESP32S3_KERNEL_OFFSET".into(),
            format!("{ESP32S3_KERNEL_OFFSET:#x}"),
        ),
        (
            "ESP32S3_KERNEL_IMAGE_SIZE".into(),
            format!("{ESP32S3_KERNEL_SIZE:#x}"),
        ),
        ("NUTTX_USERSPACE".into(), format!("{ESP32S3_USERSPACE:#x}")),
        (
            "PASS1_BUILDIR".into(),
            "\"boards/xtensa/esp32s3/common/kernel\"".into(),
        ),
    ])
}

fn diagnostics_enabled(profile: &Profile) -> bool {
    profile.data.pointer("/build/diagnostics").and_then(Value::as_bool) == Some(true)
}

fn uses_systimer_diagnostics(profile: &Profile) -> bool {
    diagnostics_enabled(profile) && profile.data["target"] == "xtensa-esp32s3-nuttx"
}

fn diagnostics(profile: &Profile) -> Result<Vec<(&'static str, String)>> {
    let Some(options) = profile.diagnostics()? else {
        return Ok(vec![]);
    };
    if profile.data.pointer("/build/protected-runtime") == Some(&json!(true)) {
        return Err("build.diagnostics requires flat NuttX".into());
    }
    let mut settings: Vec<(&'static str, String)> = vec![
        ("DEBUG_SYMBOLS", "y"),
        // The read-only stack exporter needs the exact compiled coloration
        // and architecture macros. Keep them in host debug information.
        ("DEBUG_SYMBOLS_LEVEL", "\"-g3\""),
        ("DEBUG_LINK_MAP", "y"),
        ("MM_ALLOC_REQUEST_TRACE", "y"),
        ("SCHED_INSTRUMENTATION", "y"),
        ("SCHED_INSTRUMENTATION_FILTER", "y"),
        ("SCHED_INSTRUMENTATION_FILTER_DEFAULT_MODE", "0x0"),
        ("SCHED_INSTRUMENTATION_SWITCH", "y"),
        ("SCHED_INSTRUMENTATION_IRQHANDLER", "y"),
        ("SCHED_INSTRUMENTATION_HEAP", "y"),
        ("SCHED_INSTRUMENTATION_DUMP", "y"),
        ("DRIVERS_NOTE", "y"),
        ("DRIVERS_NOTERAM", "y"),
        ("DRIVERS_NOTECTL", "y"),
        ("DRIVERS_NOTERAM_DEFAULT_NOOVERWRITE", "y"),
        ("DRIVERS_NOTE_TASKNAME_BUFSIZE", "1024"),
        ("SYSTEM_TRACE", "y"),
        ("SYSTEM_TRACE_CAPTURE", "y"),
        ("SYSTEM_TRACE_STACKSIZE", "4096"),
        ("STACK_COLORATION", "y"),
        ("FS_PROCFS", "y"),
        ("FS_PROCFS_EXCLUDE_MEMINFO", "n"),
        ("FS_PROCFS_EXCLUDE_PROCESS", "n"),
    ].into_iter().map(|(key, value)| (key, value.to_owned())).collect();
    settings.push(("DRIVERS_NOTERAM_BUFSIZE", options.trace_bytes.to_string()));
    if let Some(depth) = options.heap_backtrace_depth {
        settings.push(("MM_BACKTRACE", depth.to_string()));
        if depth > 0 {
            settings.push(("MM_BACKTRACE_DEFAULT", "y".into()));
        }
    }
    if uses_systimer_diagnostics(profile) {
        settings.extend([
            ("ARCH_PERF_EVENTS", "y".into()),
            ("PERF_OVERFLOW_CORRECTION", "n".into()),
            ("ESP32S3_SYSTIMER_CLOCK", "y".into()),
            ("ESP32S3_SYSTIMER_PERF", "y".into()),
        ]);
    }
    Ok(settings)
}

/// Reject qualification requests that contradict native wiring or required build settings.
/// This is also used by dry runs, before preparing an output directory or an SDK.
pub fn validate_overrides(profile: &Profile, app: &App, options: &Options) -> Result<()> {
    check_ownership(
        profile,
        app,
        &explicit_requests(profile, options)?,
        &MutexPolicy::resolve(app, options)?,
    )
}

fn cpu_values(
    profile: &Profile,
    requests: &BTreeMap<String, Vec<Request>>,
) -> Result<BTreeMap<String, String>> {
    let Some(cpus) = profile.cpu_count()? else {
        return Ok(BTreeMap::new());
    };
    let mut values = BTreeMap::from([("SMP".into(), if cpus == 2 { "y" } else { "n" }.into())]);
    if cpus == 2 {
        let shared_perf = uses_systimer_diagnostics(profile)
            || (profile.data["target"] == "xtensa-esp32s3-nuttx"
                && requests
                    .get("ESP32S3_SYSTIMER_PERF")
                    .and_then(|entries| entries.last())
                    .is_some_and(|request| request.value == "y"));
        values.extend([
            ("SMP_NCPUS".into(), "2".into()),
            (
                "ARCH_PERF_EVENTS".into(),
                if shared_perf { "y" } else { "n" }.into(),
            ),
            ("PERF_OVERFLOW_CORRECTION".into(), "n".into()),
        ]);
    }
    Ok(values)
}

fn cpu_requirements(
    profile: &Profile,
    requests: &BTreeMap<String, Vec<Request>>,
) -> Result<BTreeMap<String, String>> {
    let mut requirements = cpu_values(profile, requests)?;
    if profile.cpu_count()? == Some(2) {
        requirements.extend([
            ("TIMER_ARCH".into(), "n".into()),
            ("ALARM_ARCH".into(), "n".into()),
        ]);
    }
    Ok(requirements)
}

// NuttX derives ARCH_BOARD from its native board choice. The configured
// identity must still match the profile used to prepare the source tree.
fn board_requirement(profile: &Profile) -> Option<String> {
    if profile.native_board().is_some() {
        return None;
    }
    let (board, _) = profile.data["board"].as_str()?.split_once(':')?;
    Some(format!("\"{board}\""))
}

fn capability_requirements(profile: &Profile) -> Result<Vec<(&'static str, &'static str)>> {
    let mut settings = Vec::new();
    if profile.binding("display") == "nuttx" {
        let symbols: &[&str] = match profile.display_interface() {
            "lcddev" => &["LCD", "LCD_DEV"],
            "ili9342c-spi" => &["SPI_DRIVER", "SPI_EXCHANGE", "SPI_CMDDATA"],
            interface => return Err(format!("unknown display interface: {interface}")),
        };
        settings.extend(symbols.iter().map(|&name| (name, "display")));
    }
    if profile.data.pointer("/settings/write-quiescence") == Some(&json!("none")) {
        settings.push(("RP23XX_FLASH_MTD_SAFE_XIP", "settings.write-quiescence"));
    }
    if profile.data.get("memory").is_some() {
        settings.push(("MM_KERNEL_HEAP", "memory"));
    }
    Ok(settings)
}

fn check_ownership(
    profile: &Profile,
    app: &App,
    requested: &BTreeMap<String, Vec<Request>>,
    policy: &MutexPolicy,
) -> Result<()> {
    policy.check_profile(profile)?;
    for (key, entries) in requested {
        let request = entries.last().unwrap();
        policy.check_request(key, &request.value, &request.source)?;
    }
    let diagnostic_settings = diagnostics(profile)?;
    if requested.is_empty() {
        return Ok(());
    }
    let check = |key: &str, expected: &str, owner: &str| -> Result<()> {
        if let Some(request) = requested
            .get(key)
            .and_then(|entries| entries.last())
            .filter(|request| !equivalent(&request.value, expected))
        {
            return Err(format!(
                "Kconfig override for {key} conflicts with {owner} requirement {}",
                format_args!("{} ({})", line(key, expected), request.source)
            ));
        }
        Ok(())
    };
    let protected = profile.data.pointer("/build/protected-runtime") == Some(&json!(true));
    for (key, value) in standard(profile, protected) {
        check(&key, &value, "builder")?;
    }
    for (key, value) in crate::math::Policy::resolve(profile)?.native_settings() {
        check(&key, &value, "math")?;
    }
    if !wifi_association_wait(profile) {
        check(WIFI_ASSOCIATION_WAIT, "n", "wifi.exclusive-station")?;
    }
    if profile.wifi_exclusive_station() {
        for key in EXCLUSIVE_WIFI_CONFLICTS {
            check(key, "n", "wifi.exclusive-station")?;
        }
        for key in EXCLUSIVE_WIFI_NSH_DISABLE {
            check(key, "y", "wifi.exclusive-station")?;
        }
    }
    for (key, value) in diagnostic_settings {
        check(key, &value, "build.diagnostics")?;
    }
    check("SIG_DEFAULT", "n", "builder")?;
    if let Some((key, entries)) = requested.iter().find(|(key, _)| preparation_owned(key)) {
        return Err(format!(
            "{}: CONFIG_{key} is owned by NuttX board preparation",
            entries[0].source
        ));
    }
    if protected {
        for (key, value) in protected_config() {
            check(&key, &value, "protected build")?;
        }
        for key in ["BUILD_2PASS", "ARCH_USE_MPU"] {
            check(key, "y", "protected build")?;
        }
        check("TLS_GLOBAL_KEYS", "n", "protected build")?;
    } else {
        check("BUILD_FLAT", "y", "builder")?;
    }
    for (key, value) in
        boot::init_config(profile, &app.command, app.priority.into(), app.stack.into())?
    {
        check(&key, &value, "application init")?;
    }
    if profile.data.get("mcuboot").is_some() {
        check("ESP32S3_APP_FORMAT_MCUBOOT", "y", "signed build")?;
        check("ESP32S3_FLASH_16M", "y", "signed build")?;
        for (key, value) in boot::application_config(profile)? {
            check(&key, &value, "signed build")?;
        }
    }
    if let Some(settings) = profile
        .data
        .pointer("/resolved-nuttx-resources/kconfig")
        .and_then(Value::as_object)
    {
        for (key, value) in settings {
            check(
                key,
                value.as_str().ok_or("invalid BSP setting")?,
                "BSP resource",
            )?;
        }
    }
    for (key, value) in cpu_requirements(profile, requested)? {
        check(&key, &value, "cpus")?;
    }
    if let Some(board) = board_requirement(profile) {
        check("ARCH_BOARD", &board, "board")?;
    }
    for (key, owner) in capability_requirements(profile)? {
        check(key, "y", owner)?;
    }
    Ok(())
}

pub(crate) struct Configuration {
    pub values: BTreeMap<String, String>,
    requests: BTreeMap<String, Vec<Request>>,
    board_defconfig: Option<PathBuf>,
    requirements: Vec<String>,
    protected: bool,
    pub mutex_policy: MutexPolicy,
}

impl Configuration {
    pub fn assemble(p: &Profile, app: &App, protected: bool, options: &Options) -> Result<Self> {
        let requests = explicit_requests(p, options)?;
        let mutex_policy = MutexPolicy::resolve(app, options)?;
        check_ownership(p, app, &requests, &mutex_policy)?;
        let signed = p.data.get("mcuboot").is_some();
        let mut values = BTreeMap::new();
        for key in [
            "EXAMPLES_HELLO",
            "TESTING_OSTEST",
            "TESTING_GETPRIME",
            "SIG_DEFAULT",
        ] {
            values.insert(key.into(), "n".into());
        }
        let mut requirements: Vec<_> = capability_requirements(p)?
            .into_iter().map(|(key, _)| line(key, "y")).collect();
        if let Some(board) = board_requirement(p) {
            requirements.push(line("ARCH_BOARD", &board));
        }
        if let Some(settings) = p.data.pointer("/resolved-nuttx-resources/kconfig").and_then(Value::as_object) {
            for (key, value) in settings {
                values.insert(key.clone(), value.as_str().ok_or("invalid BSP setting")?.into());
            }
        }
        values.extend(cpu_values(p, &requests)?);
        if p.wifi_exclusive_station() {
            // Keep network bring-up, but remove the shell's station controls.
            for &key in EXCLUSIVE_WIFI_NSH_DISABLE {
                values.insert(key.into(), "y".into());
            }
        }
        if signed {
            values.insert("ESP32S3_APP_FORMAT_MCUBOOT".into(), "y".into());
            requirements.extend([
                "CONFIG_ESP32S3_APP_FORMAT_MCUBOOT=y".into(),
                "CONFIG_ESP32S3_FLASH_16M=y".into(),
            ]);
            let v = boot::application_config(p)?;
            requirements.extend(v.iter().map(|(k, v)| line(k, v)));
            values.extend(v);
        }
        let init = boot::init_config(p, &app.command, app.priority.into(), app.stack.into())?;
        requirements.extend(init.iter().map(|(k, v)| line(k, v)));
        values.extend(init);
        for (key, entries) in &requests {
            values.insert(key.clone(), entries.last().unwrap().value.clone());
        }
        let standard = standard(p, protected);
        requirements.extend(standard.iter().map(|(k, v)| line(k, v)));
        let diagnostic_settings = diagnostics(p)?;
        if !diagnostic_settings.is_empty() {
            requirements.push("CONFIG_MM_DEFAULT_MANAGER=y".into());
        }
        requirements.extend(cpu_requirements(p, &requests)?.iter().map(|(key, value)| line(key, value)));
        for (key, value) in diagnostic_settings {
            requirements.push(line(key, &value));
            values.insert(key.into(), value);
        }
        if protected {
            let mode = protected_config();
            requirements.extend(mode.iter().map(|(k, v)| line(k, v)));
            requirements.extend([
                "CONFIG_BUILD_2PASS=y".into(),
                "CONFIG_ARCH_USE_MPU=y".into(),
            ]);
            values.extend(mode);
        } else {
            requirements.push("CONFIG_BUILD_FLAT=y".into());
        }
        values.extend(standard);
        let math = crate::math::Policy::resolve(p)?.native_settings();
        requirements.extend(math.iter().filter(|(_, value)| value.as_str() == "y")
            .map(|(key, value)| line(key, value)));
        values.extend(math);
        values.extend(mutex_policy.values());
        Ok(Self {
            values,
            requests,
            board_defconfig: p.native_board().map(|board| {
                board.directory.join("configs").join(&board.configuration).join("defconfig")
            }),
            requirements,
            protected,
            mutex_policy,
        })
    }

    pub fn add_provenance(&self, profile: &Profile, report: &mut Value) -> Result<()> {
        report["mutex_policy"] = self.mutex_policy.evidence();
        let policy_values = self.mutex_policy.values();
        let cpu = cpu_requirements(profile, &self.requests)?;
        let capabilities = capability_requirements(profile)?.into_iter().collect::<BTreeMap<_, _>>();
        let symbols = report["symbols"]
            .as_object_mut()
            .ok_or("missing Kconfig catalog")?;
        let bsp = profile.data.pointer("/resolved-nuttx-resources/kconfig");
        let selections = profile.data.pointer("/resolved-nuttx-resources/selections");
        // Most NuttX symbols have no NXRS input. Index the names we can annotate
        // instead of searching the request lists for every entry in the catalog.
        let mut relevant = BTreeSet::from(["SIG_DEFAULT", "TLS_GLOBAL_KEYS"]);
        relevant.extend(PREPARATION_OWNED.iter().copied());
        relevant.extend(policy_values.keys().map(String::as_str));
        relevant.extend(self.requests.keys().map(String::as_str));
        relevant.extend(
            bsp.and_then(Value::as_object)
                .into_iter()
                .flat_map(|entries| entries.keys().map(String::as_str)),
        );
        relevant.extend(
            self.requirements
                .iter()
                .filter_map(|line| assignment(line).map(|(key, _)| key)),
        );
        for name in relevant {
            let Some(symbol) = symbols.get_mut(name) else {
                continue;
            };
            let mut provenance = symbol["provenance"].as_array().cloned().unwrap_or_default();
            let bsp_owned = bsp.is_some_and(|settings| settings.get(name).is_some());
            for request in self.requests.get(name).into_iter().flatten() {
                provenance.push(json!({"kind":"explicit request","source":request.source,"value":request.value}));
            }
            let requirement = self
                .requirements
                .iter()
                .filter_map(|line| assignment(line))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value);
            if let Some(value) = policy_values.get(name) {
                symbol["ownership"] = json!({
                    "owner":"NXRS resource-mutex policy",
                    "mode":self.mutex_policy.name(),
                    "value":value,
                });
                provenance.push(json!({
                    "kind":"resource-mutex policy",
                    "source":self.mutex_policy.evidence()["source"],
                    "reason":self.mutex_policy.evidence()["reason"],
                    "value":value,
                }));
            } else if preparation_owned(name) {
                symbol["ownership"] = json!({"owner":"NuttX board preparation"});
            } else if let Some(value) = cpu.get(name) {
                symbol["ownership"] = json!({"owner":"cpus", "source":profile.source_of("cpus"), "value":value});
            } else if bsp_owned {
                let resource = selections
                    .and_then(Value::as_object)
                    .and_then(|selections| {
                        selections
                            .iter()
                            .find(|(_, selected)| selected["kconfig"].get(name).is_some())
                    });
                let (owner, source) = resource.map_or_else(
                    || ("BSP resource".to_owned(), None),
                    |(id, _)| {
                        (
                            format!("resources.{id}.kconfig.{name}"),
                            profile.source_of(&format!("resources.{id}.kconfig.{name}")),
                        )
                    },
                );
                symbol["ownership"] = json!({"owner":owner,"source":source});
            } else if name == "ARCH_BOARD" && requirement.is_some() {
                symbol["ownership"] = json!({"owner":"board", "source":profile.source_of("board"), "value":requirement});
            } else if let Some(owner) = capabilities.get(name) {
                symbol["ownership"] = json!({"owner":owner, "source":profile.source_of(owner), "value":"y"});
            } else if requirement.is_some()
                || name == "SIG_DEFAULT"
                || (self.protected && name == "TLS_GLOBAL_KEYS")
            {
                symbol["ownership"] = json!({"owner":"build contract", "value":requirement});
            }
            if !provenance.is_empty() {
                symbol["provenance"] = json!(provenance);
            }
        }
        Ok(())
    }

    pub fn validate(&self, profile: &Profile, config: &str) -> Result<()> {
        self.mutex_policy.validate_config(config)?;
        required(config, &self.requirements)?;
        if profile.data["target"] == "xtensa-esp32s3-nuttx"
            && config.lines().any(|line| line == "CONFIG_SMP=y")
            && config.lines().any(|line| line == "CONFIG_ARCH_PERF_EVENTS=y")
            && !config.lines().any(|line| line == "CONFIG_ESP32S3_SYSTIMER_PERF=y")
        {
            return Err("ESP32-S3 SMP performance timestamps require the shared SYSTIMER clock".into());
        }
        let association_wait = line(WIFI_ASSOCIATION_WAIT, "y");
        if !wifi_association_wait(profile) && config.lines().any(|entry| entry == association_wait) {
            return Err(format!(
                "CONFIG_{WIFI_ASSOCIATION_WAIT} requires exclusive ESP32-S3 station ownership"
            ));
        }
        if profile.wifi_exclusive_station() {
            let effective: BTreeMap<_, _> = config.lines().filter_map(assignment).collect();
            for &key in EXCLUSIVE_WIFI_CONFLICTS {
                if effective.get(key).copied().unwrap_or("n") != "n" {
                    return Err(format!(
                        "wifi.exclusive-station requires CONFIG_{key} to be disabled"
                    ));
                }
            }
            if effective.get("NSH_LIBRARY") == Some(&"y") {
                for &key in EXCLUSIVE_WIFI_NSH_DISABLE {
                    if effective.get(key) != Some(&"y") {
                        return Err(format!("wifi.exclusive-station requires CONFIG_{key}=y"));
                    }
                }
            }
        }
        nxrs_build_support::nuttx_resources::validate_config(&profile.data, config)?;
        crate::math::Policy::resolve(profile)?.validate_config(config)?;
        if self.protected
            && config
                .lines()
                .any(|line| line == "CONFIG_TLS_GLOBAL_KEYS=y")
        {
            return Err(
                "protected direct-init qualification requires group-local pthread keys".into(),
            );
        }
        if config.lines().any(|s| s == "CONFIG_SIG_DEFAULT=y") {
            return Err("unqualified SIG_DEFAULT configuration".into());
        }
        Ok(())
    }

    pub fn evidence(&self, config: &Finalized) -> Value {
        let effective: BTreeMap<_, _> = config.config.lines().filter_map(assignment).collect();
        let requests: serde_json::Map<_, _> = self.requests.iter().map(|(name, entries)| {
            let history = entries.iter().map(Request::json).collect::<Vec<_>>();
            (name.clone(), json!({"history":history,"effective":effective.get(name.as_str()).copied().unwrap_or("n")}))
        }).collect();
        json!({"effective_config_sha256":config.effective_config_sha256,"mutex_policy":self.mutex_policy.evidence(),"requests":requests})
    }

    pub fn validate_context(&self, nuttx: &Path, initial: &str, prepared: &str) -> Result<()> {
        let initial: BTreeMap<_, _> = initial.lines().filter_map(assignment).collect();
        let prepared: BTreeMap<_, _> = prepared.lines().filter_map(assignment).collect();
        let defaults = self.board_defconfig.as_ref()
            .map(|source| board_defaults(nuttx, source)).transpose()?.unwrap_or_default();
        let inherited = defaults.iter().filter(|(name, _)| {
            !self.requests.contains_key(*name) && !preparation_owned(name)
        });
        for (name, entries) in self.requests.iter().chain(inherited) {
            let previous = initial.get(name.as_str()).copied().unwrap_or("n");
            let current = prepared.get(name.as_str()).copied().unwrap_or("n");
            if previous != current {
                let requested = entries.last().ok_or("missing Kconfig request")?;
                return Err(format!(
                    "{}: CONFIG_{name} requested {:?}; Make context changed the effective value from {previous:?} to {current:?}",
                    requested.source, requested.value,
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn seed(nuttx: &Path, board: &str, command: impl Fn(&str) -> Command) -> Result<String> {
    let host = if board.starts_with("sim:") && cfg!(target_os = "macos") {
        "-m"
    } else {
        "-l"
    };
    crate::output(
        command("bash")
            .current_dir(nuttx)
            .arg("tools/configure.sh")
            .args([host, board, "KCONFIG_OLDDEFCONFIG=olddefconfig"])
            .env_remove("KCONFIG_CONFIG"),
    )?;
    read(&nuttx.join(".config"))
}

// Select the interpreter by its PATH entry, not its canonical target: Python
// recognizes virtual environments from the path used to invoke their symlink.
fn kconfig_python(path: &std::ffi::OsStr) -> Result<std::path::PathBuf> {
    let name = format!("python3{}", std::env::consts::EXE_SUFFIX);
    for directory in std::env::split_paths(path) {
        let candidate = directory.join(&name);
        if candidate.is_file() {
            return std::path::absolute(candidate).map_err(|error| error.to_string());
        }
    }
    Err(format!("{name} not found in PATH for NuttX Kconfig"))
}

/// Configure only the native inputs. Make supplies the exact Kconfig environment
/// and generates the Apps and board Kconfig entries before starting the adapter.
pub(crate) fn resolve(
    root: &Path,
    nuttx: &Path,
    out: &Path,
    seed: &str,
    configuration: &Configuration,
    catalog: bool,
    command: impl Fn(&str) -> Command,
) -> Result<Value> {
    let temporary = crate::TempDir::new(out)?;
    let query = temporary.0.join("requests.json");
    let report = temporary.0.join("report.json");
    write_request(nuttx, seed, configuration, &query, catalog)?;
    let output = resolver_command(root, nuttx, &query, &report, false, command("make"))?
        .output()
        .map_err(|error| format!("could not start NuttX olddefconfig: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "NuttX olddefconfig failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    crate::read_json(&report)
}

fn write_request(
    nuttx: &Path,
    seed: &str,
    configuration: &Configuration,
    query: &Path,
    catalog: bool,
) -> Result<()> {
    let requests = requests_json(&configuration.requests);
    let mut request = json!({"requests": requests, "catalog": catalog});
    if let Some(source) = &configuration.board_defconfig {
        let defaults = board_defaults(nuttx, source)?;
        let board_config = query.with_file_name("board.config");
        reuse::write_if_changed(&board_config, seed.as_bytes())?;
        request["board"] = json!({"source": source, "config": board_config, "requests": requests_json(&defaults)});
    }
    crate::write_json(query, &request)?;
    let config = nuttx.join(".config");
    reuse::write_if_changed(&config, seed.as_bytes())?;
    configure_in_order(&config, &configuration.values, &configuration.requests)
}

fn requests_json(requests: &BTreeMap<String, Vec<Request>>) -> Value {
    json!(requests.iter().map(|(name, history)| {
        (name, history.iter().map(Request::json).collect::<Vec<_>>())
    }).collect::<BTreeMap<_, _>>())
}

// NuttX retains the original defconfig even after configure.sh normalizes
// .config. Check the authored settings in the standalone board configuration.
fn board_defaults(nuttx: &Path, source: &Path) -> Result<BTreeMap<String, Vec<Request>>> {
    let native = nuttx.join("defconfig");
    let mut contents = read(&native)?;
    let expanded = contents.lines().any(|line| line.starts_with("#include"));
    let mut source_label = source.display().to_string();
    if expanded {
        // Use the same include search paths and expansion as configure.sh.
        let name = source.parent().and_then(Path::file_name)
            .ok_or("missing board configuration name")?;
        let directory = nuttx.join("../board/configs").join(name);
        let scratch = crate::TempDir::new(nuttx)?;
        let expanded_config = scratch.0.join("board-expanded.config");
        crate::output(Command::new(nuttx.join("tools/process_config.sh"))
            .current_dir(nuttx)
            .arg("-I").arg(directory.join("../../common/configs"))
            .arg("-I").arg(directory.join("../common"))
            .arg("-I").arg(&directory)
            .args(["-I", "../apps", "-I", "../nuttx-apps", "-o"])
            .arg(&expanded_config).arg(&native))?;
        contents = read(&expanded_config)?;
        source_label.push_str(" (expanded)");
    }
    let mut defaults = BTreeMap::new();
    // Native includes allow later assignments to replace earlier defaults.
    add_fragment(&mut defaults, &source_label, &contents, (!expanded).then_some(0))?;
    Ok(defaults)
}

fn resolver_command(
    root: &Path,
    nuttx: &Path,
    query: &Path,
    report: &Path,
    live: bool,
    mut make: Command,
) -> Result<Command> {
    // Resolve the Python entry before invoking NuttX Make. Make can modify PATH,
    // and canonicalizing a venv symlink would lose its site-packages context.
    let inherited_path = std::env::var_os("PATH").unwrap_or_default();
    let path = make
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap_or(&inherited_path);
    let python = kconfig_python(path)?;
    let python = python
        .to_str()
        .ok_or("NuttX Kconfig Python path must be UTF-8")?;
    let adapter = root.join("tools/build/nuttx/kconfig.py");
    let adapter = adapter
        .to_str()
        .ok_or("Kconfig adapter path must be UTF-8")?;
    // Set the recipe operation only. Keep NuttX's KCONFIG_ENV and
    // apps_preconfig so the adapter sees the same tree as olddefconfig.
    make.current_dir(nuttx)
        .arg("olddefconfig")
        .arg(format!(
            "KCONFIG_OLDDEFCONFIG={} {}{}",
            crate::shell_quote(python),
            crate::shell_quote(adapter),
            if live { " --live" } else { "" },
        ))
        .env_remove("KCONFIG_CONFIG")
        .env("NXRS_KCONFIG_REQUESTS", query)
        .env("NXRS_KCONFIG_REPORT", report);
    Ok(make)
}

pub fn check_report(report: &Value) -> Result<()> {
    let problems = report["problems"]
        .as_array()
        .ok_or("missing native configuration diagnostics")?;
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems
        .iter()
        .map(|message| message.as_str().unwrap_or("invalid Kconfig diagnostic"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Make relabels the defconfig as dirty when generating config.h.
pub(crate) fn verify_preview(preview: &str, prepared: &str) -> Result<()> {
    fn values(config: &str) -> BTreeMap<&str, &str> {
        config
            .lines()
            .filter_map(assignment)
            .filter(|(key, _)| *key != "BASE_DEFCONFIG")
            .collect()
    }
    let preview = values(preview);
    let prepared = values(prepared);
    if let Some(key) = preview
        .keys()
        .chain(prepared.keys())
        .find(|key| preview.get(**key) != prepared.get(**key))
    {
        return Err(format!(
            "saved configuration differs from preview at CONFIG_{key}"
        ));
    }
    Ok(())
}

pub(crate) struct Finalized {
    pub config: String,
    pub effective_config_sha256: String,
    pub config_header_sha256: String,
    pub headers_sha256: String,
}

impl Finalized {
    pub fn capture(nuttx: &Path) -> Result<Self> {
        let config = read(&nuttx.join(".config"))?;
        let config_header_sha256 = hash(&nuttx.join("include/nuttx/config.h"))?;
        let headers = reuse::native_headers(nuttx, &config)?;
        let headers_sha256 = hash_bytes(&serde_json::to_vec(&headers).map_err(|e| e.to_string())?);
        Ok(Self {
            effective_config_sha256: hash_bytes(config.as_bytes()),
            config_header_sha256,
            headers_sha256,
            config,
        })
    }

    pub fn verify(&self, nuttx: &Path) -> Result<Self> {
        let current = Self::capture(nuttx)?;
        for (name, prepared, linked) in [
            (
                ".config",
                &self.effective_config_sha256,
                &current.effective_config_sha256,
            ),
            (
                "include/nuttx/config.h",
                &self.config_header_sha256,
                &current.config_header_sha256,
            ),
            (
                "configured NuttX headers",
                &self.headers_sha256,
                &current.headers_sha256,
            ),
        ] {
            if prepared != linked {
                return Err(format!(
                    "NuttX {name} changed after preparation ({prepared} -> {linked})"
                ));
            }
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_display_interface_requires_the_native_endpoint_contract() {
        let app = App {
            manifest: PathBuf::new(),
            package: "fixture".into(),
            bin: "fixture".into(),
            command: "fixture".into(),
            priority: 100,
            stack: 8192,
        };
        for (interface, expected) in [
            ("lcddev", vec!["CONFIG_LCD=y", "CONFIG_LCD_DEV=y"]),
            ("ili9342c-spi", vec!["CONFIG_SPI_DRIVER=y", "CONFIG_SPI_EXCHANGE=y", "CONFIG_SPI_CMDDATA=y"]),
        ] {
            let profile = Profile::from_data(json!({
                "target": "aarch64-nuttx-sim-darwin", "hal": {"display": "nuttx"},
                "display": {"interface":interface}, "kconfig": {},
                "math": {"library":"toolchain", "f32":"hardware", "f64":"hardware"},
            }), vec![]);
            let configuration = Configuration::assemble(&profile, &app, false, &Options::default()).unwrap();
            for requirement in expected {
                assert!(configuration.requirements.iter().any(|value| value == requirement));
            }
        }
    }

    #[test]
    fn resolved_native_board_must_match_profile_selection() {
        let app = App {
            manifest: Default::default(),
            package: "fixture".into(),
            bin: "fixture".into(),
            command: "fixture".into(),
            priority: 100,
            stack: 8192,
        };
        let profile = Profile::from_data(json!({
            "board":"nrf5340-dk:nsh_cpuapp", "target":"thumbv8m.main-nuttx-eabihf",
            "math":{"library":"toolchain","f32":"hardware","f64":"software","software-reason":"test input"}
        }), vec![]);
        let config = Configuration::assemble(&profile, &app, false, &Options::default()).unwrap();
        let mut effective = config.values.iter().map(|(k, v)| line(k, v) + "\n").collect::<String>();
        effective += "CONFIG_BUILD_FLAT=y\nCONFIG_ARCH_BOARD=\"nrf5340-dk\"\n";
        config.validate(&profile, &effective).unwrap();
        assert!(config.validate(&profile, &effective.replace("nrf5340-dk", "nrf52840-dk"))
            .unwrap_err().contains("CONFIG_ARCH_BOARD"));
    }

    #[test]
    fn selected_memory_and_settings_require_native_safety_after_resolution() {
        let app = App {
            manifest: Default::default(),
            package: "fixture".into(),
            bin: "fixture".into(),
            command: "fixture".into(),
            priority: 100,
            stack: 8192,
        };
        for (target, policy, symbol, owner) in [
            ("xtensa-esp32s3-nuttx", json!({"memory":{"kernel":"internal","user":"external"}}),
             "MM_KERNEL_HEAP", "memory"),
            ("thumbv8m.main-nuttx-eabihf", json!({"settings":{"write-quiescence":"none"}}),
             "RP23XX_FLASH_MTD_SAFE_XIP", "settings.write-quiescence"),
        ] {
            let mut data = policy;
            data["target"] = json!(target);
            data["math"] = json!({"library":"toolchain","f32":"hardware","f64":"software",
                                  "software-reason":"test input"});
            let profile = Profile::from_data(data, vec![]);
            let config = Configuration::assemble(&profile, &app, false, &Options::default()).unwrap();
            let valid = config.values.iter().map(|(k, v)| line(k, v) + "\n").collect::<String>()
                + "CONFIG_BUILD_FLAT=y\n" + &line(symbol, "y");
            config.validate(&profile, &valid).unwrap();
            let rejected = valid.replace(&line(symbol, "y"), &line(symbol, "n"));
            assert!(config.validate(&profile, &rejected).unwrap_err().contains(symbol));

            let requests = BTreeMap::from([(symbol.into(), vec![Request {
                value: "n".into(), source: "overlay".into(), command_line: false, fragment_order: 1,
            }])]);
            let error = check_ownership(&profile, &app, &requests, &config.mutex_policy).unwrap_err();
            assert!(error.contains(owner), "{error}");

            let mut report = json!({"symbols":{(symbol):{}}});
            config.add_provenance(&profile, &mut report).unwrap();
            assert_eq!(report["symbols"][symbol]["ownership"]["owner"], owner);
        }
    }

    #[test]
    fn expanded_board_overrides_keep_native_assignment_order() {
        let contents = "# CONFIG_GATE is not set\nCONFIG_GATE=y\n";
        let mut defaults = BTreeMap::new();
        assert!(add_fragment(&mut defaults, "defconfig", contents, Some(0)).is_err());
        defaults.clear();
        add_fragment(&mut defaults, "defconfig (expanded)", contents, None).unwrap();
        let history = &defaults["GATE"];
        assert_eq!(history[0].value, "n");
        assert_eq!(history[1].value, "y");
        assert!(history[0].fragment_order < history[1].fragment_order);
    }

    #[test]
    fn mutex_policy_is_required_after_resolution_and_owned_in_the_editor() {
        let app = App {
            manifest: std::path::PathBuf::new(),
            package: "fixture".into(),
            bin: "fixture".into(),
            command: "fixture".into(),
            priority: 100,
            stack: 8192,
        };
        let profile = Profile::from_data(json!({"target":"xtensa-esp32s3-nuttx", "kconfig":{},
            "math":{"library":"toolchain","f32":"hardware","f64":"software","software-reason":"test input"}}), vec![]);
        let configuration =
            Configuration::assemble(&profile, &app, false, &Options::default()).unwrap();
        let config = configuration
            .values
            .iter()
            .map(|(key, value)| line(key, value) + "\n")
            .collect::<String>()
            + "CONFIG_BUILD_FLAT=y\n";
        configuration.validate(&profile, &config).unwrap();
        let changed = config.replace(
            "CONFIG_SEM_PREALLOCHOLDERS=0",
            "CONFIG_SEM_PREALLOCHOLDERS=8",
        );
        assert!(configuration
            .validate(&profile, &changed)
            .unwrap_err()
            .contains("resource-mutex policy"));
        let mut report = json!({"symbols":{
            "PRIORITY_INHERITANCE":{}, "PTHREAD_MUTEX_DEFAULT_PRIO_INHERIT":{},
            "PTHREAD_MUTEX_DEFAULT_PRIO_NONE":{}, "SEM_PREALLOCHOLDERS":{}, "DEBUG_ASSERTIONS":{}
        }});
        configuration.add_provenance(&profile, &mut report).unwrap();
        for (name, value) in configuration.mutex_policy.values() {
            assert_eq!(
                report["symbols"][&name]["ownership"]["owner"],
                "NXRS resource-mutex policy"
            );
            assert_eq!(report["symbols"][&name]["ownership"]["value"], value);
        }
        assert!(report["symbols"]["DEBUG_ASSERTIONS"]
            .get("ownership")
            .is_none());
        assert_eq!(
            report["mutex_policy"]["holder_tracking"],
            "embedded-single-holder"
        );
    }

    #[test]
    fn exclusive_wifi_rejects_competing_native_station_owners() {
        let app = App {
            manifest: Default::default(),
            package: "fixture".into(),
            bin: "fixture".into(),
            command: "fixture".into(),
            priority: 100,
            stack: 8192,
        };
        let profile = Profile::from_data(
            json!({"target":"xtensa-esp32s3-nuttx", "hal":{"wifi":"nuttx"}, "wifi":{"interface":"wlan0", "exclusive-station":true}, "kconfig":{},
                "math":{"library":"toolchain","f32":"hardware","f64":"software","software-reason":"test input"}}),
            vec![],
        );
        let config = Configuration::assemble(&profile, &app, false, &Options::default()).unwrap();
        let base = config
            .values
            .iter()
            .map(|(k, v)| line(k, v) + "\n")
            .collect::<String>()
            + "CONFIG_BUILD_FLAT=y\n";
        config.validate(&profile, &base).unwrap();
        let symbol = line(WIFI_ASSOCIATION_WAIT, "y");
        assert!(base.lines().any(|entry| entry == symbol));
        let mut shared = profile.clone();
        shared.data["wifi"]["exclusive-station"] = json!(false);
        assert!(validate_overrides(
            &shared,
            &app,
            &Options {
                enable: vec![WIFI_ASSOCIATION_WAIT.into()],
                ..Options::default()
            },
        )
        .unwrap_err()
        .contains(WIFI_ASSOCIATION_WAIT));
        let shared_config =
            Configuration::assemble(&shared, &app, false, &Options::default()).unwrap();
        let shared_effective = shared_config
            .values
            .iter()
            .map(|(k, v)| line(k, v) + "\n")
            .collect::<String>()
            + &format!("CONFIG_BUILD_FLAT=y\n{symbol}\n");
        assert!(shared_config
            .validate(&shared, &shared_effective)
            .unwrap_err()
            .contains(WIFI_ASSOCIATION_WAIT));
        for &symbol in EXCLUSIVE_WIFI_CONFLICTS {
            let enabled = format!("{base}CONFIG_{symbol}=y\n");
            assert!(
                config
                    .validate(&profile, &enabled)
                    .unwrap_err()
                    .contains(symbol)
            );
            let options = Options {
                enable: vec![symbol.into()],
                ..Options::default()
            };
            assert!(
                validate_overrides(&profile, &app, &options)
                    .unwrap_err()
                    .contains(symbol)
            );
        }
        let shell = format!("{base}CONFIG_NSH_LIBRARY=y\n");
        config.validate(&profile, &shell).unwrap();
        for &symbol in EXCLUSIVE_WIFI_NSH_DISABLE {
            let line = format!("CONFIG_{symbol}=y\n");
            assert!(config
                .validate(&profile, &shell.replace(&line, ""))
                .unwrap_err()
                .contains(symbol));
        }
    }

    #[test]
    fn native_overlays_are_applied_after_the_profile_config() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.canonicalize().unwrap();
        let profile_dir = root.join("tests/profiles");
        fs::create_dir_all(&profile_dir).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(
            profile_dir.join("base.toml"),
            "board='test:nsh'\nnuttx-config='base.conf'\noverlays=['declared.conf', 'declared.overlay.toml']\n[kconfig.values]\nMODE=10\nW_PROFILE=true\n",
        )
        .unwrap();
        fs::write(profile_dir.join("child.toml"), "extends='base'\n[kconfig.values]\nMODE=11\nDEFAULT=true\n").unwrap();
        fs::write(profile_dir.join("declared.overlay.toml"), "[kconfig.values]\nMODE=20\nV_TOML=true\n").unwrap();
        for (path, contents) in [
            (
                profile_dir.join("base.conf"),
                "CONFIG_MODE=1\nCONFIG_Z_BASE=y\n",
            ),
            (
                profile_dir.join("declared.conf"),
                "CONFIG_MODE=2\nCONFIG_Y_DECLARED=y\n",
            ),
            (root.join("extra.conf"), "CONFIG_MODE=3\nCONFIG_X_EXTRA=y\n"),
        ] {
            fs::write(path, contents).unwrap();
        }
        let resolve =
            || Profile::resolve_with_overlays(&root, "child", &["extra.conf".into()]).unwrap();
        let profile = resolve();
        assert!(profile.native_config().unwrap().path.ends_with("base.conf"));
        let options = Options {
            set: vec!["MODE=4".into()],
            ..Options::default()
        };
        let requests = explicit_requests(&profile, &options).unwrap();
        let history: Vec<_> = requests["MODE"]
            .iter()
            .map(|request| request.value.as_str())
            .collect();
        assert_eq!(history, ["1", "10", "11", "2", "20", "3", "4"]);
        assert!(requests["MODE"][1].source.ends_with("base.toml:kconfig.values.MODE"));
        assert!(requests["MODE"][3].source.ends_with("declared.conf:1"));
        assert!(requests["MODE"][4].source.ends_with("declared.overlay.toml:kconfig.values.MODE"));
        assert!(requests["MODE"][5].source.ends_with("extra.conf:1"));
        assert_eq!(profile.data["kconfig"]["values"]["W_PROFILE"], "y");
        assert_eq!(profile.data["kconfig"]["values"]["DEFAULT"], "y");
        let values = requests
            .iter()
            .map(|(name, history)| (name.clone(), history.last().unwrap().value.clone()))
            .collect();
        let config = root.join(".config");
        fs::write(&config, "").unwrap();
        configure_in_order(&config, &values, &requests).unwrap();
        assert_eq!(
            read(&config).unwrap(),
            "CONFIG_Z_BASE=y\nCONFIG_W_PROFILE=y\nCONFIG_DEFAULT=y\nCONFIG_Y_DECLARED=y\nCONFIG_V_TOML=y\nCONFIG_X_EXTRA=y\nCONFIG_MODE=4\n"
        );

        // An imported fragment named by a child replaces the parent's legacy
        // fragment at the child's position, after inherited TOML requests.
        fs::write(profile_dir.join("child.config"), "CONFIG_MODE=12\n").unwrap();
        fs::write(profile_dir.join("child.toml"), "extends='base'\nnuttx-config='child.config'\n[kconfig.values]\nMODE=13\n").unwrap();
        let requests = explicit_requests(&resolve(), &Options::default()).unwrap();
        let history: Vec<_> = requests["MODE"].iter().map(|request| request.value.as_str()).collect();
        assert_eq!(history, ["10", "12", "13", "2", "20", "3"]);
        assert!(requests["MODE"][1].source.ends_with("child.config:1"));

        fs::write(profile_dir.join("child.toml"), "extends='base'\n[kconfig.values]\nW_PROFILE='default'\nMODE='default'\n").unwrap();
        let requests = explicit_requests(&resolve(), &Options::default()).unwrap();
        assert!(!requests.contains_key("W_PROFILE"));
        assert_eq!(requests["MODE"].iter().map(|request| request.value.as_str()).collect::<Vec<_>>(), ["2", "20", "3"]);

        fs::write(root.join("extra.conf"), "CONFIG_MODE=3\nCONFIG_MODE=4\n").unwrap();
        let error = explicit_requests(&resolve(), &Options::default()).unwrap_err();
        assert!(
            error.contains("extra.conf:2: contradictory CONFIG_MODE"),
            "{error}"
        );
    }

    #[test]
    fn olddefconfig_preserves_python_virtualenv_entry() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let venv = temp.0.join("venv with spaces/bin");
        let system = temp.0.join("system/bin");
        fs::create_dir_all(&venv).unwrap();
        fs::create_dir_all(&system).unwrap();
        let name = format!("python3{}", std::env::consts::EXE_SUFFIX);
        let binary = system.join(&name);
        fs::write(&binary, "stub").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&binary, venv.join(&name)).unwrap();
        #[cfg(not(unix))]
        fs::copy(&binary, venv.join(&name)).unwrap();
        let path = std::env::join_paths([venv.clone(), system]).unwrap();
        assert_eq!(kconfig_python(&path).unwrap(), venv.join(&name));
        let recipe = crate::shell_quote(venv.join(name).to_str().unwrap());
        assert!(recipe.contains("venv with spaces"));
    }

    #[test]
    fn diagnostics_allow_background_jobs_in_the_default_shell() {
        let mut profile = Profile::from_data(json!({}), vec![]);
        assert_eq!(standard(&profile, false)["NSH_DISABLEBG"], "y");
        profile.data["build"] = json!({ "diagnostics": true });
        assert_eq!(standard(&profile, false)["NSH_DISABLEBG"], "n");
        profile.data["init"] = json!({});
        assert!(!standard(&profile, false).contains_key("NSH_DISABLEBG"));
    }

    #[test]
    fn diagnostic_recording_is_bounded_and_preserves_requested_allocation_depth() {
        let profile = Profile::from_data(json!({"build": {"diagnostics": true}}), vec![]);
        let settings: BTreeMap<_, _> = diagnostics(&profile).unwrap().into_iter().collect();
        assert_eq!(settings["DRIVERS_NOTERAM_BUFSIZE"], "32768");
        assert_eq!(settings["DRIVERS_NOTERAM_DEFAULT_NOOVERWRITE"], "y");
        assert_eq!(settings["SCHED_INSTRUMENTATION_DUMP"], "y");
        assert_eq!(settings["SYSTEM_TRACE_CAPTURE"], "y");
        assert_eq!(settings["DEBUG_SYMBOLS"], "y");
        assert_eq!(settings["DEBUG_SYMBOLS_LEVEL"], "\"-g3\"");
        assert_eq!(settings["DEBUG_LINK_MAP"], "y");
        assert!(!settings.contains_key("MM_BACKTRACE"));
        // Native watchdog hooks do not honor the master trace filter on the
        // pinned source. Do not silently enable recording after trace stop.
        assert!(!settings.contains_key("SCHED_INSTRUMENTATION_WDOG"));
        let profile = Profile::from_data(json!({"build": {
            "diagnostics": true, "diagnostics-trace-bytes": 65536,
            "diagnostics-heap-backtrace-depth": 4
        }}), vec![]);
        let settings: BTreeMap<_, _> = diagnostics(&profile).unwrap().into_iter().collect();
        assert_eq!(settings["DRIVERS_NOTERAM_BUFSIZE"], "65536");
        assert_eq!(settings["MM_BACKTRACE"], "4");
        assert_eq!(settings["MM_BACKTRACE_DEFAULT"], "y");
    }

    #[test]
    fn esp32s3_diagnostics_require_shared_clock_without_rewriting_smp() {
        let app = App {
            manifest: "Cargo.toml".into(),
            package: "probe".into(),
            bin: "probe".into(),
            command: "probe".into(),
            priority: 100,
            stack: 4096,
        };
        for (target, diagnostics, shared_perf) in [
            ("xtensa-esp32s3-nuttx", true, true),
            ("xtensa-esp32s3-nuttx", false, false),
            ("thumbv8m.main-nuttx-eabi", true, false),
        ] {
            let profile = Profile::from_data(
                json!({
                    "target": target,
                    "build": { "diagnostics": diagnostics },
                    "math":{"library":"toolchain","f32":if target.starts_with("thumb") {"software"} else {"hardware"},"f64":"software","software-reason":"test input"},
                    "board":"test:nsh", "cpus":2
                }),
                vec![],
            );
            let configuration = Configuration::assemble(&profile, &app, false, &Options::default())
                .unwrap();
            assert_eq!(configuration.values["SMP"], "y", "preserve the product's SMP request");
            let other_requirements = configuration.requirements.iter()
                .filter(|line| assignment(line).map(|(key, _)| key) != Some("SMP"))
                .cloned()
                .chain(configuration.mutex_policy.values().into_iter()
                    .map(|(key, value)| line(&key, &value)))
                .collect::<Vec<_>>().join("\n");
            let smp = format!("{other_requirements}\nCONFIG_SMP=y\n");
            configuration.validate(&profile, &smp).unwrap();
            assert_eq!(configuration.values["ARCH_PERF_EVENTS"], if shared_perf { "y" } else { "n" });
            if shared_perf {
                assert_eq!(configuration.values["ESP32S3_SYSTIMER_PERF"], "y");
                assert_eq!(configuration.values["PERF_OVERFLOW_CORRECTION"], "n");
                let wrong_clock = smp.replace("CONFIG_ESP32S3_SYSTIMER_PERF=y", "# CONFIG_ESP32S3_SYSTIMER_PERF is not set");
                assert!(configuration.validate(&profile, &wrong_clock).is_err());
            }
            assert!(configuration.validate(
                &profile, &format!("{other_requirements}\n# CONFIG_SMP is not set\n")
            ).is_err());
            if target == "xtensa-esp32s3-nuttx" && !diagnostics {
                let mut manual = profile.clone();
                manual.data.as_object_mut().unwrap().remove("cpus");
                let configuration = Configuration::assemble(&manual, &app, false, &Options::default()).unwrap();
                let config = configuration.requirements.iter().cloned()
                    .chain(configuration.mutex_policy.values().into_iter()
                        .map(|(key, value)| line(&key, &value)))
                    .collect::<Vec<_>>().join("\n");
                let unsafe_config = format!("{config}\nCONFIG_SMP=y\nCONFIG_ARCH_PERF_EVENTS=y\n");
                let error = configuration.validate(&manual, &unsafe_config).unwrap_err();
                assert!(error.contains("require the shared SYSTIMER clock"), "{error}");
            }
        }
    }

    #[test]
    fn direct_application_init_does_not_require_a_shell() {
        let mut profile = Profile::from_data(json!({}), vec![]);
        assert_eq!(standard(&profile, false)["NSH_ARGCAT"], "y");
        assert_eq!(standard(&profile, false)["RR_INTERVAL"], "10");
        profile.data["init"] = json!({});
        let settings = standard(&profile, false);
        assert!(!settings.contains_key("NSH_ARGCAT"));
        assert!(!settings.contains_key("NSH_DISABLEBG"));
        assert_eq!(settings["TLS_GLOBAL_KEYS"], "y");
        assert!(!standard(&profile, true).contains_key("TLS_GLOBAL_KEYS"));
    }

    #[test]
    fn configuration_and_header_drift_cannot_replace_the_prepared_snapshot() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let nuttx = temp.0.join("nuttx");
        let config = nuttx.join(".config");
        let header = nuttx.join("include/nuttx/config.h");
        fs::create_dir_all(header.parent().unwrap()).unwrap();
        fs::write(&config, "CONFIG_MODE=1\n").unwrap();
        fs::write(&header, "#define CONFIG_MODE 1\n").unwrap();
        let authored = Finalized::capture(&nuttx).unwrap();

        // Context may change the input before compilation begins.
        fs::write(&config, "CONFIG_MODE=2\n").unwrap();
        fs::write(&header, "#define CONFIG_MODE 2\n").unwrap();
        let prepared = Finalized::capture(&nuttx).unwrap();
        assert_ne!(
            prepared.effective_config_sha256,
            authored.effective_config_sha256
        );
        let receipt = temp.0.join("resolved.config");
        fs::write(&receipt, &prepared.config).unwrap();
        assert!(prepared.verify(&nuttx).is_ok());

        for (path, changed, expected) in [
            (&config, "CONFIG_MODE=3\n", ".config"),
            (&header, "#define CONFIG_MODE 3\n", "include/nuttx/config.h"),
        ] {
            let original = fs::read(path).unwrap();
            fs::write(path, changed).unwrap();
            assert!(prepared.verify(&nuttx).err().unwrap().contains(expected));
            assert_eq!(read(&receipt).unwrap(), "CONFIG_MODE=2\n");
            fs::write(path, original).unwrap();
        }
        fs::write(nuttx.join("include/generated.h"), "new native input").unwrap();
        assert!(prepared
            .verify(&nuttx)
            .err()
            .unwrap()
            .contains("configured NuttX headers"));
    }
}
