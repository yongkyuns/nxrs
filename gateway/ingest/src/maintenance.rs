//! Operator commands use the same exact enrolled-peer policy as firmware upload.
use crate::{config::Config, tls::Prepared, Error, Result};
use std::{path::PathBuf, time::Duration};
use telemetry::{logs, maintenance as wire};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

#[derive(Clone, Debug)]
pub enum Operation {
    Version,
    Diagnostics(PathBuf),
    Info,
    Debug,
    Reboot,
}

pub async fn execute(config: &Config, operation: &Operation) -> Result<()> {
    config.validate()?;
    if config.camera_tls.is_none() {
        return Err(Error::Authentication);
    }
    let prepared = Prepared::load(config)?;
    let exchange = async {
        // The retired media peer can still occupy the sole device listener
        // while a TLS/clock exchange winds down. Retry only before sending
        // an operation, so a lost acknowledgement cannot repeat a reboot.
        let connect_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut io = loop {
            let attempt = async {
                let socket = TcpStream::connect(config.camera).await?;
                prepared.connect(socket).await
            };
            match tokio::time::timeout(Duration::from_secs(2), attempt).await {
                Ok(Ok(io)) => break io,
                Ok(Err(Error::Authentication)) => return Err(Error::Authentication),
                _ if tokio::time::Instant::now() >= connect_deadline => return Err(Error::Timeout),
                _ => tokio::time::sleep(Duration::from_millis(250)).await,
            }
        };
        if matches!(operation, Operation::Version) {
            io.write_all(firmware_update::INFO_REQUEST)
                .await
                .map_err(|_| {
                    eprintln!("camera version request write failed");
                    Error::Io
                })?;
            io.flush().await?;
            let mut response = [0; 12];
            io.read_exact(&mut response).await.map_err(|_| {
                eprintln!("camera version reply incomplete");
                Error::Io
            })?;
            if &response[..4] != firmware_update::INFO {
                return Err(Error::Protocol);
            }
            let revision = u16::from_le_bytes(response[6..8].try_into().unwrap());
            let build = u32::from_le_bytes(response[8..12].try_into().unwrap());
            println!("{}.{}.{}+{}", response[4], response[5], revision, build);
            return Ok(());
        }
        let command = match operation {
            Operation::Diagnostics(_) => wire::Command::Diagnostics,
            Operation::Info => wire::Command::Info,
            Operation::Debug => wire::Command::Debug,
            Operation::Reboot => wire::Command::Reboot,
            Operation::Version => unreachable!(),
        };
        io.write_all(wire::REQUEST).await?;
        io.write_all(&[command as u8]).await?;
        io.flush().await?;
        let mut prefix = [0; 4];
        io.read_exact(&mut prefix).await?;
        if &prefix != wire::OK {
            return Err(Error::Protocol);
        }
        if let Operation::Diagnostics(path) = operation {
            // Store only complete, validated NXL1 frames after the end marker.
            // The reply and retained storage are bounded independently of peer input.
            let mut records = Vec::with_capacity(wire::MAX_LOG_BYTES);
            let mut frame = [0; 16 + logs::SYSLOG_CHUNK_BYTES];
            let mut frames = 0;
            loop {
                io.read_exact(&mut frame[..4]).await?;
                if &frame[..4] == wire::END {
                    break;
                }
                if &frame[..4] != b"NXL1" || frames == wire::MAX_LOG_FRAMES {
                    return Err(Error::Protocol);
                }
                io.read_exact(&mut frame[4..16]).await?;
                let count = usize::from(u16::from_le_bytes([frame[6], frame[7]]));
                if count == 0
                    || count > logs::SYSLOG_CHUNK_BYTES
                    || frame[5] != 0
                    || records.len() + 16 + count > wire::MAX_LOG_BYTES
                {
                    return Err(Error::Protocol);
                }
                io.read_exact(&mut frame[16..16 + count]).await?;
                let bytes = &frame[..16 + count];
                if logs::decode(bytes).map_err(|_| Error::Protocol)?.kind != logs::Kind::Syslog {
                    return Err(Error::Protocol);
                }
                records.extend_from_slice(bytes);
                frames += 1;
            }
            // Reuse the gateway's private, exclusive, synchronized file creation.
            crate::bootstrap::write_new(path, &records)?;
            println!("Saved {} bytes of NXL1 system logs", records.len());
        } else {
            println!("Maintenance command acknowledged");
        }
        Ok(())
    };
    tokio::select! {
        biased;
        error = prepared.guard() => Err(error),
        result = tokio::time::timeout(Duration::from_secs(15), exchange) => result.map_err(|_| Error::Timeout)?,
    }
}
