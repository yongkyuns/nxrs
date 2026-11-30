//! One bounded request and reply over an already authenticated relay stream.
use super::{Query, ReceivedTime, Receiver, Reply};
use maps::wire::REQUEST_BYTES;
use navigation::aiding::{ArtifactDownload, TimeSample};
use std::io::{self, Read, Write};
use std::time::Duration;

const TIME_MAGIC: &[u8; 4] = b"NXT1";
const TIME_REPLY_BYTES: usize = 17;

pub(super) struct Exchange {
    request: [u8; REQUEST_BYTES],
    written: usize,
    reading: Reading,
}

enum Reading {
    Tile(super::Key, Receiver),
    Artifact(ArtifactDownload),
    Time {
        bytes: [u8; TIME_REPLY_BYTES],
        received: usize,
        started_us: Option<u64>,
    },
}

impl Exchange {
    pub fn new(query: Query) -> io::Result<Self> {
        let (request, reading) = match query {
            Query::Tile(key) => (key.request(), Reading::Tile(key, Receiver::default())),
            Query::Time => {
                let mut request = [0; REQUEST_BYTES];
                request[..4].copy_from_slice(TIME_MAGIC);
                (
                    request,
                    Reading::Time {
                        bytes: [0; TIME_REPLY_BYTES],
                        received: 0,
                        started_us: None,
                    },
                )
            }
            Query::Artifact(request) => (
                [0; REQUEST_BYTES],
                Reading::Artifact(ArtifactDownload::new(request)?),
            ),
        };
        Ok(Self {
            request,
            written: 0,
            reading,
        })
    }

    pub fn poll(
        &mut self,
        stream: &mut (impl Read + Write),
        mut stamp: impl FnMut() -> u64,
    ) -> io::Result<Option<Reply>> {
        if let Reading::Artifact(download) = &mut self.reading {
            return download
                .poll(stream, stamp)
                .map(|reply| reply.map(|reply| Reply::Artifact(Some(reply))));
        }
        if self.written < self.request.len() {
            if let Reading::Time { started_us, .. } = &mut self.reading {
                // A TLS write can send ciphertext before returning WouldBlock.
                // Keep the stamp from the first attempt, not its eventual success.
                started_us.get_or_insert_with(&mut stamp);
            }
            match stream.write(&self.request[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => self.written += count,
                Err(error) if retry(&error) => {}
                Err(error) => return Err(error),
            }
            return Ok(None);
        }
        match stream.flush() {
            Ok(()) => {}
            Err(error) if retry(&error) => return Ok(None),
            Err(error) => return Err(error),
        }
        match &mut self.reading {
            Reading::Artifact(_) => unreachable!(),
            Reading::Tile(key, receiver) => receiver
                .poll(stream, Some(*key))
                .map(|r| r.map(Reply::Tile)),
            Reading::Time {
                bytes,
                received,
                started_us,
            } => {
                *received += match stream.read(&mut bytes[*received..]) {
                    Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(count) => count,
                    Err(error) if retry(&error) => 0,
                    Err(error) => return Err(error),
                };
                if *received != bytes.len() {
                    return Ok(None);
                }
                let received_us = stamp();
                if &bytes[..4] != TIME_MAGIC {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let sample = match bytes[4] {
                    0 => Some(ReceivedTime {
                        sample: TimeSample {
                            unix_time_ms: i64::from_be_bytes(bytes[5..13].try_into().unwrap()),
                            uncertainty: Duration::from_millis(u64::from(u32::from_be_bytes(
                                bytes[13..17].try_into().unwrap(),
                            ))),
                        },
                        started_us: started_us.unwrap(),
                        received_us,
                    }),
                    1 if bytes[5..].iter().all(|byte| *byte == 0) => None,
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                };
                Ok(Some(Reply::Time(sample)))
            }
        }
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Stream {
        input: io::Cursor<Vec<u8>>,
        output: Vec<u8>,
        writes: VecDeque<io::Result<usize>>,
        block_read: bool,
        block_flush: bool,
        chunk: usize,
    }

    impl Read for Stream {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.block_read) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = self.chunk.min(output.len());
            self.input.read(&mut output[..count])
        }
    }

    impl Write for Stream {
        fn write(&mut self, input: &[u8]) -> io::Result<usize> {
            let count = self
                .writes
                .pop_front()
                .unwrap_or(Ok(self.chunk))?
                .min(input.len());
            self.output.extend_from_slice(&input[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            if std::mem::take(&mut self.block_flush) {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                Ok(())
            }
        }
    }

    fn stream(bytes: Vec<u8>) -> Stream {
        Stream {
            input: io::Cursor::new(bytes),
            output: Vec::new(),
            writes: VecDeque::new(),
            block_read: true,
            block_flush: true,
            chunk: 3,
        }
    }

    fn reply() -> Vec<u8> {
        let mut bytes = b"NXT1\0".to_vec();
        bytes.extend_from_slice(&1_800_000_000_000_i64.to_be_bytes());
        bytes.extend_from_slice(&11_u32.to_be_bytes());
        bytes
    }

    fn finish(exchange: &mut Exchange, stream: &mut Stream) -> io::Result<Reply> {
        let mut now = 100;
        for _ in 0..40 {
            if let Some(reply) = exchange.poll(stream, || now)? {
                return Ok(reply);
            }
            now += 10;
        }
        panic!("bounded reply did not finish")
    }

    #[test]
    fn partial_request_and_reply_preserve_first_attempt_and_final_receipt() {
        let mut stream = stream(reply());
        stream.writes.extend([
            Err(io::ErrorKind::WouldBlock.into()),
            Ok(2),
            Err(io::ErrorKind::Interrupted.into()),
        ]);
        let mut exchange = Exchange::new(Query::Time).unwrap();
        let Reply::Time(Some(time)) = finish(&mut exchange, &mut stream).unwrap() else {
            panic!("expected time");
        };
        assert_eq!(stream.output, b"NXT1\0\0\0\0\0\0\0\0\0");
        assert_eq!(time.started_us, 100);
        assert!(time.received_us > time.started_us);
        assert_eq!(time.sample.unix_time_ms, 1_800_000_000_000);
        assert_eq!(time.sample.uncertainty, Duration::from_millis(11));
    }

    #[test]
    fn unavailable_is_explicit_and_invalid_or_truncated_responses_fail() {
        let mut unavailable = b"NXT1\x01".to_vec();
        unavailable.extend_from_slice(&[0; 12]);
        assert!(matches!(
            finish(
                &mut Exchange::new(Query::Time).unwrap(),
                &mut stream(unavailable.clone())
            ),
            Ok(Reply::Time(None))
        ));
        let mut wrong_magic = reply();
        wrong_magic[0] = b'X';
        let mut wrong_status = reply();
        wrong_status[4] = 2;
        unavailable[16] = 1;
        for invalid in [wrong_magic, wrong_status, unavailable] {
            assert!(
                matches!(finish(&mut Exchange::new(Query::Time).unwrap(), &mut stream(invalid)), Err(e) if e.kind() == io::ErrorKind::InvalidData)
            );
        }
        let mut short = reply();
        short.pop();
        assert!(
            matches!(finish(&mut Exchange::new(Query::Time).unwrap(), &mut stream(short)), Err(e) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
    }

    #[test]
    fn map_query_keeps_its_existing_wire_protocol() {
        let key = super::super::Key {
            zoom: maps::Zoom::default(),
            x: 7,
            y: 8,
        };
        let mut bytes = key.request().to_vec();
        bytes.push(1);
        let mut stream = stream(bytes);
        assert!(
            matches!(finish(&mut Exchange::new(Query::Tile(key)).unwrap(), &mut stream), Ok(Reply::Tile(super::super::Response::Unavailable(received))) if received == key)
        );
        assert_eq!(stream.output, key.request());
    }
}
