//! Thin command-line wrapper around the upstream decoder, not a second codec.
use defmt_decoder::{DecodeError, Table};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let elf = std::fs::read(args.next().ok_or("expected ELF path")?)?;
    let wire = std::fs::read(args.next().ok_or("expected capture path")?)?;
    let table = Table::parse(&elf)?.ok_or("ELF has no defmt dictionary")?;
    let mut decoder = table.new_stream_decoder();
    decoder.received(&wire);
    let mut good = 0;
    let mut malformed = 0;
    loop {
        match decoder.decode() {
            Ok(frame) => {
                println!("{}", frame.display_message());
                good += 1;
            }
            Err(DecodeError::UnexpectedEof) => break,
            Err(DecodeError::Malformed) if table.encoding().can_recover() => {
                malformed += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
    eprintln!("{{\"decoded\":{good},\"malformed\":{malformed}}}");
    if good == 0 {
        return Err("capture contains no decoded records".into());
    }
    Ok(())
}
