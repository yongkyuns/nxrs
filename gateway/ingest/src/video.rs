//! Annotated video uses the same framed encoder and copy-only publisher as A/V.
use crate::{
    config::Config,
    detections::Sample,
    matroska::{self, Track},
    protocol::Reader,
    runner,
    tls::Prepared,
    Error, Result,
};
use person_detection::wire::{Version, VideoFrame};
use std::{
    os::fd::OwnedFd, os::unix::net::UnixStream as LocalSocket, process::Stdio, time::Duration,
};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    net::{unix::OwnedWriteHalf, UnixStream},
    sync::watch,
    time::{timeout, Instant},
};

/// Keep source time intervals while admitting two captures within one millisecond.
#[derive(Default)]
struct PictureClock {
    origin: Option<u64>,
    previous: u64,
}
impl PictureClock {
    fn next(&mut self, capture_ms: u64) -> Result<u64> {
        let origin = *self.origin.get_or_insert(capture_ms);
        let relative = capture_ms
            .checked_sub(origin)
            .and_then(|ms| ms.checked_add(1))
            .ok_or(Error::Stale)?;
        let pts = relative.max(self.previous.checked_add(1).ok_or(Error::Stale)?);
        self.previous = pts;
        Ok(pts)
    }
}

async fn pump<W: AsyncWrite + Unpin>(
    mut source: Reader<crate::tls::Socket>,
    sink: W,
    mut annotations: OwnedWriteHalf,
    config: &Config,
    metadata: watch::Sender<Option<Sample>>,
    epoch: String,
    budget: Duration,
) -> Result<()> {
    let mut output = timeout(
        budget,
        matroska::Writer::start(sink, config.width, config.height, false),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    let mut lag = runner::Lag::with_metrics(source.metrics.clone());
    let mut clock = PictureClock::default();
    loop {
        timeout(budget, async {
            let frame = source.next_frame().await?;
            lag.observe(frame.capture_ms, Instant::now())?;
            let pts = clock.next(frame.capture_ms)?;
            let annotation = VideoFrame {
                api_version: Version::V1,
                epoch: epoch.clone(),
                frame_sequence: frame.sequence,
                frame_capture_ms: frame.capture_ms,
                source: source.metadata.clone(),
            }
            .encode()
            .map_err(|_| Error::Protocol)?;
            // The publisher waits for the identity matching the encoded PTS.
            // Drive both writes together under one deadline, including when a
            // socket or pipe cannot accept the entire frame at once.
            let mut header = [0; 12];
            header[..8].copy_from_slice(&pts.to_be_bytes());
            header[8..].copy_from_slice(&(annotation.len() as u32).to_be_bytes());
            tokio::try_join!(
                async {
                    annotations.write_all(&header).await?;
                    annotations.write_all(&annotation).await?;
                    Ok::<(), Error>(())
                },
                output.write(Track::Video, pts, source.payload(frame)),
            )?;
            if let Some(s) = &source.metadata {
                metadata.send_replace(Some(Sample {
                    frame,
                    source: s.clone(),
                    received: Instant::now(),
                }));
            }
            Ok::<(), Error>(())
        })
        .await
        .map_err(|_| Error::Timeout)??;
    }
}

pub(crate) async fn attempt(
    c: &Config,
    token: &str,
    policy: &Prepared,
    stop: &mut watch::Receiver<bool>,
    metrics: Option<std::sync::Arc<crate::metrics::Metrics>>,
) -> Result<()> {
    let source = runner::camera_source(c, policy, stop, metrics.clone()).await?;
    let format = if c.camera_audio {
        runner::EncodedMedia::MatroskaAv
    } else {
        runner::EncodedMedia::NutVideo
    };
    let mut publication = runner::publisher(c, format);
    // For video-only, use the publisher's progress socket in the opposite
    // direction for bounded frame annotations. No additional process or thread.
    let (annotation_read, annotation_write) = if c.camera_audio {
        (None, None)
    } else {
        let (local, peer) = LocalSocket::pair()?;
        local.set_nonblocking(true)?;
        publication.stdout(Stdio::from(OwnedFd::from(peer)));
        let (read, write) = UnixStream::from_std(local)?.into_split();
        (Some(read), Some(write))
    };
    let mut encoder = runner::encoder(c, format)
        .spawn()
        .map_err(|_| Error::Encoder)?;
    let mut publisher = match publication.spawn() {
        Ok(p) => p,
        Err(_) => {
            runner::retire(&mut encoder).await?;
            return Err(Error::Encoder);
        }
    };
    let (metadata, watch) = watch::channel(None);
    let (end, ended) = watch::channel(false);
    let forwarding = c.detections.clone().map(|detection| {
        tokio::spawn(crate::detections::run(
            detection,
            c.publisher_user.clone(),
            token.to_owned(),
            watch,
            ended,
        ))
    });
    let published = publisher.stdout.take();
    let outcome = match (
        encoder.stdin.take(),
        encoder.stdout.take(),
        encoder.stderr.take(),
        publisher.stdin.take(),
    ) {
        (Some(input), Some(encoded), Some(progress), Some(output)) => {
            let budget = Duration::from_millis(c.frame_timeout_ms);
            let encoded_budget = budget.max(Duration::from_secs(5));
            let progress_budget = budget.max(Duration::from_secs(3));
            tokio::select! {
                biased;
                _=stop.changed()=>Err(Error::Stopped),
                error=policy.guard()=>Err(error),
                _=encoder.wait()=>Err(Error::Encoder),
                _=publisher.wait()=>Err(Error::Encoder),
                result=async {
                    if c.camera_audio {
                        crate::av::pump(source,input,c,metadata,token).await
                    } else {
                        pump(source,input,annotation_write.ok_or(Error::Encoder)?,c,metadata,runner::epoch()?,budget).await
                    }
                }=>result,
                result=runner::relay(encoded,output,token,encoded_budget)=>result,
                result=runner::encoder_progress(progress,progress_budget,metrics.as_deref())=>result,
                result=async {
                    if c.camera_audio {
                        runner::av_progress(published.ok_or(Error::Encoder)?,progress_budget).await
                    } else {
                        runner::publisher_progress(annotation_read.ok_or(Error::Encoder)?,progress_budget).await
                    }
                }=>result,
            }
        }
        _ => Err(Error::Encoder),
    };
    let _ = end.send(true);
    let forward_failed = match forwarding {
        Some(task) => task.await.is_err(),
        None => false,
    };
    // Attempt both barriers even if one child fails to reap. A second source
    // is never admitted until both old children and the metadata task retire.
    let a = runner::retire(&mut encoder).await;
    let b = runner::retire(&mut publisher).await;
    if a.is_err() || b.is_err() || forward_failed {
        return Err(Error::Cleanup);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_clock_keeps_capture_intervals_and_unique_pts() {
        let mut clock = PictureClock::default();
        assert_eq!(clock.next(100), Ok(1));
        assert_eq!(clock.next(159), Ok(60));
        assert_eq!(clock.next(159), Ok(61));
        assert_eq!(clock.next(220), Ok(121));
        assert_eq!(clock.next(99), Err(Error::Stale));
    }
}
