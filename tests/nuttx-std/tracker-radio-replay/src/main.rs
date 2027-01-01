#[cfg(target_os = "nuttx")]
mod physical {
    use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, TrySendError};
    use std::io::{Read, Write};
    use std::process::ExitCode;
    use std::time::{Duration, Instant};
    use wifi::{Command, Completion, Credentials, Error, Event, LinkState, ProviderStatus, Update};

    struct Logs {
        file: Option<std::fs::File>,
        bytes: [u8; 4096],
    }

    impl Logs {
        fn new(enabled: bool) -> std::io::Result<Self> {
            Ok(Self {
                file: enabled
                    .then(|| std::fs::File::open("/dev/kmsg"))
                    .transpose()?,
                bytes: [0; 4096],
            })
        }

        fn drain(&mut self) {
            if let Some(file) = &mut self.file {
                if let Ok(count) = file.read(&mut self.bytes) {
                    let _ = std::io::stdout().write_all(&self.bytes[..count]);
                }
            }
        }
    }

    fn wait<D: wifi::Wifi>(
        controller: &mut wifi::Controller<D>,
        rx: &Receiver<Event>,
        start: Instant,
        logs: &mut Logs,
        expected: Option<Completion>,
    ) -> Result<(), Error> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            logs.drain();
            controller.reconcile().map_err(|_| Error::Protocol)?;
            if let ProviderStatus::Failed(error) = controller.status() {
                return Err(error);
            }
            if expected.is_none() && controller.status() == ProviderStatus::Ready {
                return Ok(());
            }
            let update = match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(event) => controller.on_event(event, start.elapsed().as_millis() as u64),
                Err(RecvTimeoutError::Timeout) => {
                    controller.advance(start.elapsed().as_millis() as u64)
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Io),
            }
            .map_err(|_| Error::Protocol)?;
            if let Update::Finished(outcome) = update {
                return if Some(outcome.result?) == expected {
                    Ok(())
                } else {
                    Err(Error::Protocol)
                };
            }
        }
        Err(Error::Timeout)
    }

    fn command<D: wifi::Wifi>(
        controller: &mut wifi::Controller<D>,
        rx: &Receiver<Event>,
        start: Instant,
        logs: &mut Logs,
        request: Command,
        expected: Completion,
        label: &str,
    ) -> Result<(), Error> {
        println!("NXRS_REPLAY_WIFI begin={label}");
        let issued = Instant::now();
        let deadline = issued + Duration::from_secs(25);
        let mut request = request;
        let mut retries = 0;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.as_millis() == 0 {
                println!("NXRS_REPLAY_WIFI admission_timeout={label}");
                return Err(Error::Timeout);
            }
            let pending = controller.is_busy();
            match controller.submit(
                request,
                start.elapsed().as_millis() as u64,
                remaining.as_millis() as u64,
            ) {
                Ok(_) => break,
                Err(rejected)
                    if !pending && rejected.error == wifi::ControllerError::Device(Error::Busy) =>
                {
                    // Admission is nonblocking. A rejected request has not
                    // started native I/O and retains its credentials.
                    request = rejected.value;
                    retries += 1;
                    match rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                        Ok(event) => {
                            controller
                                .on_event(event, start.elapsed().as_millis() as u64)
                                .map_err(|_| Error::Protocol)?;
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return Err(Error::Io),
                    }
                }
                Err(rejected) => {
                    println!(
                        "NXRS_REPLAY_WIFI admission_failed={label} error={:?}",
                        rejected.error
                    );
                    return Err(match rejected.error {
                        wifi::ControllerError::Device(error) => error,
                        _ => Error::Protocol,
                    });
                }
            }
        }
        if retries != 0 {
            println!("NXRS_REPLAY_WIFI admission_retries={label} count={retries}");
        }
        if let Err(error) = wait(controller, rx, start, logs, Some(expected)) {
            println!("NXRS_REPLAY_WIFI operation_failed={label} error={error:?}");
            return Err(error);
        }
        let link = controller.link();
        println!(
            "NXRS_REPLAY_WIFI complete={label} link={link:?} elapsed_ms={}",
            issued.elapsed().as_millis()
        );
        match (expected, link) {
            (Completion::Connected, LinkState::Addressed)
            | (Completion::Disconnected, LinkState::Disconnected) => Ok(()),
            _ => Err(Error::Protocol),
        }
    }

    fn copy_credentials(credentials: &Credentials) -> Result<Credentials, Error> {
        match credentials {
            Credentials::Open => Ok(Credentials::Open),
            Credentials::Wpa2Personal(passphrase) => {
                let value =
                    std::str::from_utf8(passphrase.as_bytes()).map_err(|_| Error::InvalidConfig)?;
                Ok(Credentials::Wpa2Personal(wifi::Passphrase::new(value)?))
            }
        }
    }

    fn run_wifi(
        ssid: wifi::Ssid,
        credentials: Credentials,
        reconnects: [u64; 3],
        persistent: bool,
        ready: crossbeam_channel::Sender<()>,
        done: Receiver<()>,
    ) -> Result<(), Error> {
        let connect = || -> Result<Command, Error> {
            Ok(Command::Connect {
                ssid,
                credentials: copy_credentials(&credentials)?,
            })
        };
        let (tx, rx) = bounded(16);
        let mut logs = Logs::new(!persistent).map_err(|_| Error::Io)?;
        let mut controller = match wifi::open(move |event| {
            tx.try_send(event).map_err(|error| match error {
                TrySendError::Full(value) => wifi::Rejected {
                    value,
                    error: wifi::DeliveryError::Full,
                },
                TrySendError::Disconnected(value) => wifi::Rejected {
                    value,
                    error: wifi::DeliveryError::Closed,
                },
            })
        }) {
            Ok(controller) => controller,
            Err(error) => {
                logs.drain();
                println!("NXRS_REPLAY_WIFI open_failed={error:?}");
                return Err(error);
            }
        };
        let start = Instant::now();
        let mut replay_started = false;
        let mut replay_finished = false;
        let result = (|| {
            wait(&mut controller, &rx, start, &mut logs, None)?;
            command(
                &mut controller,
                &rx,
                start,
                &mut logs,
                connect()?,
                Completion::Connected,
                "initial",
            )?;
            if let Ok(contents) = std::fs::read_to_string("/proc/meminfo") {
                println!("NXRS_REPLAY_HEAP before\n{contents}");
            }
            ready.send(()).map_err(|_| Error::Io)?;
            replay_started = true;
            let replay = Instant::now();
            let mut next_reconnect = reconnects.into_iter().peekable();
            let mut measurement_times = [20, 45, 55, 80, 140, 200, 260, 320, 380]
                .into_iter()
                .peekable();
            loop {
                logs.drain();
                let elapsed = replay.elapsed().as_secs();
                if next_reconnect.peek().is_some_and(|mark| elapsed >= *mark) {
                    let mark = next_reconnect.next().unwrap();
                    command(
                        &mut controller,
                        &rx,
                        start,
                        &mut logs,
                        Command::Disconnect,
                        Completion::Disconnected,
                        "disconnect",
                    )?;
                    std::thread::sleep(Duration::from_secs(if persistent { 12 } else { 1 }));
                    command(
                        &mut controller,
                        &rx,
                        start,
                        &mut logs,
                        connect()?,
                        Completion::Connected,
                        "reconnect",
                    )?;
                    println!("NXRS_REPLAY_WIFI cycle={mark} passed");
                }
                if measurement_times
                    .peek()
                    .is_some_and(|mark| elapsed >= *mark)
                {
                    measurement_times.next();
                    println!("NXRS_REPLAY_RESOURCE elapsed={elapsed}");
                    if persistent {
                        if let Ok(contents) = std::fs::read_to_string("/proc/meminfo") {
                            println!("NXRS_REPLAY_HEAP elapsed={elapsed}\n{contents}");
                        }
                    }
                    for path in ["/proc/0/critmon", "/proc/1/critmon"] {
                        if let Ok(contents) = std::fs::read_to_string(path) {
                            println!("NXRS_REPLAY_RESOURCE path={path}\n{contents}");
                        }
                    }
                    if let Ok(tasks) = std::fs::read_dir("/proc") {
                        for task in tasks.flatten() {
                            let path = task.path();
                            if !path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| name.parse::<u32>().is_ok())
                            {
                                continue;
                            }
                            if let Ok(status) = std::fs::read_to_string(path.join("status")) {
                                if let Some(name) =
                                    status.lines().find_map(|line| line.strip_prefix("Name:"))
                                {
                                    let name = name.trim();
                                    if !persistent {
                                        if let Ok(cpu) =
                                            std::fs::read_to_string(path.join("critmon"))
                                        {
                                            println!(
                                                "NXRS_REPLAY_TASK elapsed={elapsed} pid={} name={name} cpu={}",
                                                task.file_name().to_string_lossy(),
                                                cpu.trim()
                                            );
                                        }
                                    }
                                    if matches!(
                                        name,
                                        "fusion-service"
                                            | "tracker-comms"
                                            | "BT_HCI_Tx"
                                            | "BT_Conn_Tx"
                                            | "btController"
                                            | "esp_timer"
                                            | "hpwork"
                                            | "lpwork"
                                    ) || persistent
                                    {
                                        if let Ok(stack) =
                                            std::fs::read_to_string(path.join("stack"))
                                        {
                                            println!(
                                                "NXRS_REPLAY_STACK elapsed={elapsed} name={name}\n{stack}"
                                            );
                                            if name == "fusion-service" {
                                                println!(
                                                    "NXRS_REPLAY_FUSION_STACK elapsed={elapsed}\n{stack}"
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                match done.recv_timeout(Duration::from_millis(250)) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                        replay_finished = true;
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
                while let Ok(event) = rx.try_recv() {
                    controller
                        .on_event(event, start.elapsed().as_millis() as u64)
                        .map_err(|_| Error::Protocol)?;
                }
            }
            if persistent {
                if let Ok(contents) = std::fs::read_to_string("/proc/meminfo") {
                    println!("NXRS_REPLAY_HEAP joined\n{contents}");
                }
            }
            command(
                &mut controller,
                &rx,
                start,
                &mut logs,
                Command::Disconnect,
                Completion::Disconnected,
                "final",
            )?;
            Ok(())
        })();
        if let Err(error) = result {
            println!("NXRS_REPLAY_WIFI failure={error:?}");
        }
        controller.request_stop().map_err(|_| Error::Io)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while controller.status() != ProviderStatus::Stopped {
            controller.reconcile().map_err(|_| Error::Protocol)?;
            if controller.status() == ProviderStatus::Stopped {
                break;
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            if let Ok(event) = rx.recv_timeout(Duration::from_millis(250)) {
                controller
                    .on_event(event, start.elapsed().as_millis() as u64)
                    .map_err(|_| Error::Protocol)?;
            }
            logs.drain();
        }
        controller.finish()?;
        // A failed reconnect must not hide the tracker outcome from the host.
        if replay_started && !replay_finished && result.is_err() {
            while done.recv_timeout(Duration::from_millis(250)) == Err(RecvTimeoutError::Timeout) {
                logs.drain();
            }
        }
        logs.drain();
        if let Ok(contents) = std::fs::read_to_string("/proc/meminfo") {
            println!("NXRS_REPLAY_HEAP after\n{contents}");
        }
        result
    }

    fn pairing_key(key: &[u8; 32]) {
        // This is the fixture's private serial transport to the USB runner.
        // Production trackers keep the pairing key in their display path.
        let mut stdout = std::io::stdout().lock();
        if write!(stdout, "NXRS_TEST_PAIR NXRS1:").is_ok() {
            for byte in key {
                if write!(stdout, "{byte:02X}").is_err() {
                    return;
                }
            }
            let _ = writeln!(stdout);
        }
    }

    pub fn run() -> ExitCode {
        if !connectivity::configured(connectivity::Route::Wifi) {
            println!("NXRS_REPLAY_WIFI profile_binding_missing");
            return ExitCode::FAILURE;
        }
        let frames = match std::env::args().nth(1) {
            Some(value) if value.parse::<u32>().is_ok_and(|frames| frames > 0) => value,
            Some(_) => return ExitCode::FAILURE,
            None => "1984".into(),
        };
        let schedule = std::env::args().nth(2);
        let recovery = schedule.as_deref() == Some("ble-progress-recovery");
        let restart = recovery
            || matches!(
                schedule.as_deref(),
                Some("persistent-restarts" | "persistent-restarts-diagnostic")
            );
        let diagnostic = schedule.as_deref() == Some("persistent-restarts-diagnostic");
        let reconnects = match schedule.as_deref() {
            None => [65, 223, 350],
            Some("rapid-reconnects" | "ble-progress-recovery") => [20, 45, 65],
            Some("persistent-reconnects") => [45, 90, 135],
            Some("persistent-restarts" | "persistent-restarts-diagnostic") => {
                [20, u64::MAX, u64::MAX]
            }
            Some("reconnects") => [65, 223, 350],
            Some(_) => return ExitCode::FAILURE,
        };
        let Ok((ssid, credentials)) = wifi_scan_owner::station::credentials() else {
            println!("NXRS_REPLAY_WIFI credential_input_failed");
            return ExitCode::FAILURE;
        };
        let log_dir = std::env::args()
            .skip(3)
            .skip_while(|arg| arg != "--log-dir")
            .nth(1);
        let cycles = if recovery {
            2
        } else if restart {
            4
        } else {
            1
        };
        if diagnostic && heap_sequence().is_none() {
            println!("NXRS_RESTART allocation sequence unavailable");
            return ExitCode::FAILURE;
        }
        if restart {
            heap_snapshot("cold");
        }
        for cycle in 1..=cycles {
            println!("NXRS_RESTART begin={cycle}");
            let allocation_start = if diagnostic { heap_sequence() } else { None };
            let result = run_cycle(
                frames.clone(),
                ssid,
                copy_credentials(&credentials).expect("validated fixture credentials"),
                reconnects,
                log_dir.clone(),
                restart,
                allocation_start,
            );
            if restart {
                std::thread::sleep(Duration::from_secs(2));
                heap_snapshot("cycle-joined");
                if let Some(sequence) = allocation_start {
                    allocation_dump(sequence, "cycle-joined");
                }
            }
            println!("NXRS_RESTART complete={cycle} result={result:?}");
            if result != ExitCode::SUCCESS {
                return result;
            }
        }
        ExitCode::SUCCESS
    }

    fn heap_snapshot(stage: &str) {
        let Ok(mut file) = std::fs::File::open("/proc/meminfo") else {
            return;
        };
        println!("NXRS_RESTART_HEAP stage={stage}");
        let mut bytes = [0; 512];
        while let Ok(count) = file.read(&mut bytes) {
            if count == 0 {
                break;
            }
            let _ = std::io::stdout().write_all(&bytes[..count]);
        }
        println!();
    }

    fn heap_sequence() -> Option<u64> {
        let contents = std::fs::read_to_string("/proc/memdump").ok()?;
        contents.lines().find_map(|line| {
            line.strip_prefix("The current sequence number ")?
                .trim()
                .parse()
                .ok()
        })
    }

    fn allocation_dump(sequence: u64, stage: &str) {
        let Ok(mut logs) = std::fs::File::open("/dev/kmsg") else {
            return;
        };
        let mut bytes = [0u8; 4096];
        while let Ok(count) = logs.read(&mut bytes) {
            if count == 0 {
                break;
            }
            let _ = std::io::stdout().write_all(&bytes[..count]);
        }
        let command = format!("used {} {}\0", sequence.saturating_add(1), u32::MAX);
        if std::fs::OpenOptions::new()
            .write(true)
            .open("/proc/memdump")
            .and_then(|mut file| file.write_all(command.as_bytes()))
            .is_err()
        {
            println!("NXRS_RESTART dump_failed stage={stage}");
            return;
        }
        println!("NXRS_RESTART_DUMP stage={stage}");
        while let Ok(count) = logs.read(&mut bytes) {
            if count == 0 {
                break;
            }
            let _ = std::io::stdout().write_all(&bytes[..count]);
        }
        println!("NXRS_RESTART_DUMP end={stage}");
    }

    fn run_cycle(
        frames: String,
        ssid: wifi::Ssid,
        credentials: Credentials,
        reconnects: [u64; 3],
        log_dir: Option<String>,
        restart: bool,
        allocation_start: Option<u64>,
    ) -> ExitCode {
        let persistent = log_dir.is_some();
        let (ready_tx, ready_rx) = bounded(1);
        let (done_tx, done_rx) = bounded(1);
        let worker = std::thread::Builder::new()
            .name("radio-test".into())
            .stack_size(16384)
            .spawn(move || run_wifi(ssid, credentials, reconnects, persistent, ready_tx, done_rx))
            .expect("fixture worker");
        let ready = ready_rx.recv_timeout(Duration::from_secs(35)).is_ok();
        let app_allocation_start = if ready && allocation_start.is_some() {
            heap_sequence()
        } else {
            None
        };
        let app_result = if ready {
            let arguments: Vec<_> = [
                "--interval-ms".to_owned(),
                "200".to_owned(),
                "--frames".to_owned(),
                frames,
                "--ble".to_owned(),
            ]
            .into_iter()
            .chain(std::env::args().skip(3))
            .collect();
            let launch = move || {
                motion_tracker::run_with_pairing_observer(arguments.into_iter(), pairing_key)
            };
            if restart {
                std::thread::Builder::new()
                    .name("tracker-restart".into())
                    .stack_size(24576)
                    .spawn(launch)
                    .and_then(|task| task.join().map_err(|_| std::io::ErrorKind::Other.into()))
                    .unwrap_or(ExitCode::FAILURE)
            } else {
                launch()
            }
        } else {
            println!("NXRS_REPLAY_WIFI initial_connection_failed");
            ExitCode::FAILURE
        };
        let mut storage_ok = true;
        if let Some(directory) = log_dir {
            match std::fs::read_dir(directory) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        if let Ok(metadata) = entry.metadata() {
                            println!(
                                "NXRS_REPLAY_SD file={} bytes={}",
                                entry.file_name().to_string_lossy(),
                                metadata.len()
                            );
                        }
                    }
                }
                Err(error) => {
                    println!("NXRS_REPLAY_SD listing_failed={error}");
                    storage_ok = false;
                }
            }
        }
        if restart {
            std::thread::sleep(Duration::from_secs(2));
            heap_snapshot("app-joined");
            if let Some(sequence) = app_allocation_start {
                allocation_dump(sequence, "app-joined");
            }
        }
        let _ = done_tx.send(());
        let wifi_result = worker.join();
        println!("NXRS_REPLAY_FINISHED app={app_result:?} wifi={wifi_result:?}");
        if storage_ok && wifi_result.is_ok_and(|result| result.is_ok()) {
            app_result
        } else {
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "nuttx")]
fn main() -> std::process::ExitCode {
    physical::run()
}

#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("This qualification requires the physical NuttX target.");
}
