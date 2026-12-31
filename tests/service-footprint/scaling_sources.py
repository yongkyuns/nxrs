"""Print one of the exact Rust source fixtures used for the WROOM scaling study."""
import argparse

logger='''use std::{io::{self, Write}, process::ExitCode};
fn install() {
    let _ = logging::install(log::LevelFilter::Info, |_, line| {
        let _ = io::stdout().lock().write_all(line.as_bytes());
    });
}
'''
service='''use messaging::bounded;
use std::{hint::black_box, thread, time::Duration};
struct Message<const TAG: usize, const N: usize> { sequence: u32, bytes: [u8; N] }
#[inline(never)]
fn exchange<const TAG: usize, const N: usize>(id: u32) -> bool {
    let id = black_box(id);
    let (tx, rx) = bounded::<Message<TAG,N>>(1);
    let worker = thread::Builder::new().stack_size(4096).spawn(move || {
        tx.send(Message {sequence: id, bytes: [id as u8; N]}).is_ok()
    });
    let Ok(worker) = worker else { return false; };
    let event = rx.wait(Some(Duration::from_secs(2)));
    let joined = worker.join().unwrap_or(false);
    joined && event.is_ok_and(|event| event.sequence == id && event.bytes.iter().all(|b| *b == id as u8))
}
'''
variants={
 'empty': 'fn main() {}\n',
 'log': logger+'fn main() { install(); log::info!("PASS"); }\n',
}
for name,expr in [
 ('one','(0..black_box(1u32)).all(|id| exchange::<0,16>(id))'),
 ('same8','(0..black_box(8u32)).all(|id| exchange::<0,16>(id))'),
 ('distinct-tags8',' && '.join(f'exchange::<{tag},16>({tag})' for tag in range(8))),
 ('distinct-layouts8',' && '.join(f'exchange::<0,{n}>({i})' for i,n in enumerate([1,2,4,8,12,16,24,32]))),
]:
 variants[name]=logger+service+f'''fn main() -> ExitCode {{
    install();
    if {expr} {{ log::info!("PASS"); ExitCode::SUCCESS }} else {{ log::error!("FAIL"); ExitCode::FAILURE }}
}}
'''


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('case', choices=variants)
    args = parser.parse_args()
    print(variants[args.case], end='')
