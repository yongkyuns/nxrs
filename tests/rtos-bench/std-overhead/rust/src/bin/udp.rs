// SPDX-License-Identifier: MIT
use nxrs_std_overhead::{Phase, exit, observe};
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, UdpSocket};
use std::process::ExitCode;

fn check() -> io::Result<bool> {
    observe(Phase::Before);
    let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 32021))?;
    let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    observe(Phase::Live);
    receiver.set_nonblocking(true)?;
    let mut packet = [0; 16];
    let empty = receiver
        .recv(&mut packet)
        .is_err_and(|err| err.kind() == ErrorKind::WouldBlock);
    receiver.set_nonblocking(false)?;
    let sent = sender.send_to(b"sensor=42!", (Ipv4Addr::LOCALHOST, 32021))?;
    let received = receiver.recv(&mut packet)?;
    drop(sender);
    drop(receiver);
    observe(Phase::After);
    Ok(empty && sent == 10 && &packet[..received] == b"sensor=42!")
}

fn main() -> ExitCode {
    exit(matches!(check(), Ok(true)))
}
