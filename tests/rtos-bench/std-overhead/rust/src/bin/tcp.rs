// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::process::ExitCode;

fn check() -> io::Result<bool> {
    observe(Phase::Before);
    let address = (Ipv4Addr::LOCALHOST, 32022);
    let listener = TcpListener::bind(address)?;
    let mut sender = TcpStream::connect(address)?;
    let (mut receiver, peer) = listener.accept()?;
    observe(Phase::Live);
    sender.write_all(b"sensor=42!")?;
    sender.shutdown(Shutdown::Write)?;
    let mut bytes = [0; 10];
    receiver.read_exact(&mut bytes)?;
    let passed =
        &bytes == b"sensor=42!" && receiver.read(&mut [0])? == 0 && peer.ip().is_loopback();
    drop(receiver);
    drop(sender);
    drop(listener);
    observe(Phase::After);
    Ok(passed)
}

fn main() -> ExitCode {
    exit(matches!(check(), Ok(true)))
}
