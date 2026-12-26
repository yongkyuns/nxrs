//! One bounded request and reply over an already authenticated relay stream.
use super::{Key, Query, Receiver, Reply};
use crate::communications::aiding::source::{AssistanceDownload, AssistanceReply};
use maps::wire::REQUEST_BYTES;
use std::io::{self, Read, Write};

pub(super) enum Exchange {
    Tile {
        request: [u8; REQUEST_BYTES],
        written: usize,
        key: Key,
        receiver: Receiver,
    },
    Aiding(AssistanceDownload),
}

impl Exchange {
    pub fn new(query: Query) -> io::Result<Self> {
        Ok(match query {
            Query::Tile(key) => Self::Tile {
                request: key.request(),
                written: 0,
                key,
                receiver: Receiver::default(),
            },
            Query::Time => Self::Aiding(AssistanceDownload::new(None)?),
            Query::Artifact(request) => Self::Aiding(AssistanceDownload::new(Some(request))?),
        })
    }

    pub fn poll(
        &mut self,
        stream: &mut (impl Read + Write),
        stamp: impl FnMut() -> u64,
    ) -> io::Result<Option<Reply>> {
        match self {
            Self::Aiding(download) => download.poll(stream, stamp).map(|reply| {
                reply.map(|reply| match reply {
                    AssistanceReply::Available(download) => Reply::Aiding(download),
                    AssistanceReply::Unavailable => Reply::AidingUnavailable,
                })
            }),
            Self::Tile {
                request,
                written,
                key,
                receiver,
            } => {
                if *written < request.len() {
                    match stream.write(&request[*written..]) {
                        Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                        Ok(count) => *written += count,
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
                receiver
                    .poll(stream, Some(*key))
                    .map(|r| r.map(Reply::Tile))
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
    use std::{collections::VecDeque, time::Duration};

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
        let Reply::Aiding(time) = finish(&mut exchange, &mut stream).unwrap() else {
            panic!("expected time");
        };
        assert_eq!(stream.output, b"NXT1\0\0\0\0\0\0\0\0\0");
        assert_eq!(time.started_us, 100);
        assert!(time.received_us > time.started_us);
        assert!(time.artifact.is_none());
        assert_eq!(time.time.unix_time_ms, 1_800_000_000_000);
        assert_eq!(time.time.uncertainty, Duration::from_millis(11));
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
            Ok(Reply::AidingUnavailable)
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
