use crate::{tls::Prepared, config::Config, protocol::{line, Reader}, Error, Result};
use std::{process::Stdio, time::Duration, sync::{Arc, atomic::Ordering::Relaxed}};
use crate::metrics::Metrics;
use tokio::{io::{AsyncWriteExt, BufReader}, net::TcpStream, process::{Command, Child},
    sync::watch, time::{Instant, timeout, timeout_at, sleep}};

/// Detect *additional* backlog relative to the best observed offset this connection.
/// No clock synchronization or first-frame/exposure-age claim follows from this measurement.
#[derive(Default)]
pub(crate) struct Lag {
    baseline: Option<(Instant,u64)>,
    best: i128,
    metrics: Option<Arc<Metrics>>,
}
impl Lag {
    pub(crate) fn with_metrics(metrics: Option<Arc<Metrics>>) -> Self { Self { metrics, ..Self::default() } }
    pub(crate) fn observe(&mut self, capture_ms: u64, now: Instant) -> Result<()> {
        let Some((start,device))=self.baseline else {
            self.baseline=Some((now,capture_ms));
            if let Some(metrics) = &self.metrics { metrics.backlog_ms.store(0, Relaxed); }
            return Ok(());
        };
        let elapsed=now.duration_since(start).as_millis() as i128;
        let delta=elapsed-(i128::from(capture_ms)-i128::from(device));
        self.best=self.best.min(delta);
        if let Some(metrics) = &self.metrics {
            metrics.backlog_ms.store((delta-self.best).min(u64::MAX as i128) as u64, Relaxed);
        }
        if delta-self.best>1000 {
            eprintln!("nxrs-camera-ingest: source backlog exceeded freshness limit");
            return Err(Error::Stale);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncodedMedia { MpegTs, NutVideo, MatroskaAv }

pub(crate) fn epoch() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Configuration)?;
    Ok(bytes.iter().map(|v| format!("{v:02x}")).collect())
}

pub(crate) fn ffmpeg(config: &Config) -> Command {
    let mut command=Command::new(&config.ffmpeg);
    // No shell, environment-proxy fallback, image looping, or constant-rate frame duplication.
    command.env_clear().env("PATH","/usr/bin:/bin").env("LANG","C")
        .args(["-nostdin","-hide_banner","-loglevel","quiet","-nostats","-stats_period","0.5",
            "-xerror","-err_detect","explode","-progress","pipe:2",
            "-threads","2","-filter_threads","2"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    command
}
pub(crate) fn h264(command: &mut Command, fps_mode: &str) {
    command.args(["-c:v","libx264",
        "-threads","2","-preset","ultrafast","-tune","zerolatency","-profile:v","baseline",
        "-pix_fmt","yuv420p","-bf","0","-g","30","-fps_mode",fps_mode,
        "-b:v","1500k","-maxrate","1500k","-bufsize","1500k"]);
}
pub(crate) fn encoder(config: &Config, format: EncodedMedia) -> Command {
    match format {
        EncodedMedia::NutVideo => return crate::av::encoder(config, false),
        EncodedMedia::MatroskaAv => return crate::av::encoder(config, true),
        EncodedMedia::MpegTs => {}
    }
    let mut command=ffmpeg(config);
    command.args(["-f","image2pipe","-c:v","mjpeg","-framerate","30",
        "-probesize","32","-analyzeduration","1","-use_wallclock_as_timestamps","1",
        "-i","pipe:0","-an"]);
    h264(&mut command, "vfr");
    command.args(["-f","mpegts","-muxdelay","0","-flush_packets","1","pipe:1"]);
    command
}
pub(crate) fn publisher(config: &Config, format: EncodedMedia) -> Command {
    let mut command=Command::new(&config.publisher);
    command.env_clear().env("PATH","/usr/bin:/bin").env("LANG","C")
        .args([config.rtsp.to_string(),config.publisher_user.clone(),config.stream_path.clone()]);
    match format {
        EncodedMedia::NutVideo => { command.arg("nut-video"); }
        EncodedMedia::MatroskaAv => { command.arg("matroska-av"); }
        EncodedMedia::MpegTs => {}
    }
    // The publisher suppresses SDK logs and emits only fixed failure categories.
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true);
    command
}
/// Only the publication pipe gets the credential; the encoder receives JPEGs only.
pub(crate) async fn preamble(output: &mut tokio::process::ChildStdin, token: &str) -> Result<()> {
    timeout(Duration::from_secs(3),output.write_all(token.as_bytes())).await.map_err(|_|Error::Encoder)??;
    Ok(())
}
pub(crate) async fn relay<R: tokio::io::AsyncRead + Unpin>(mut encoded:R, mut output:tokio::process::ChildStdin,
    token:&str, budget:Duration) -> Result<()> {
    use tokio::io::AsyncReadExt;
    preamble(&mut output,token).await?;
    let mut bytes=[0;4096];
    let mut deadline=Instant::now()+Duration::from_secs(10);
    loop {
        timeout_at(deadline,async {
            let n=encoded.read(&mut bytes).await?;
            if n==0 { return Err(Error::Encoder); }
            output.write_all(&bytes[..n]).await?;
            Ok::<(),Error>(())
        }).await.map_err(|_|Error::Encoder)??;
        deadline=Instant::now()+budget;
    }
}
async fn pump(mut source: Reader<crate::tls::Socket>, mut sink: tokio::process::ChildStdin,
              budget: Duration) -> Result<()> {
    let mut lag=Lag::with_metrics(source.metrics.clone());
    loop {
        // One deadline spans the entire next header, JPEG, metadata check and encoder write.
        // Neither a partial TCP byte nor a partial pipe write resets it.
        timeout(budget,async {
            let frame=source.next_frame().await?;
            lag.observe(frame.capture_ms,Instant::now())?;
            sink.write_all(source.payload(frame)).await?;
            Ok::<(),Error>(())
        }).await.map_err(|_|Error::Timeout)??;
    }
}
enum ProgressCounter { Encoded(u64), Published(u64) }
impl ProgressCounter {
    fn observe(&mut self, text: &str) -> Result<bool> {
        let (prefix,count)=match self {
            Self::Encoded(count)=>("frame=",count),
            Self::Published(count)=>("packet=",count),
        };
        let Some(value)=text.strip_prefix(prefix) else { return Ok(false); };
        advance_count(count, value)
    }
}
fn advance_count(count: &mut u64, value: &str) -> Result<bool> {
    let next:u64=value.trim().parse().map_err(|_|Error::Encoder)?;
    if next<*count { return Err(Error::Encoder); }
    let advanced=next>*count;
    *count=next;
    Ok(advanced)
}
async fn media_progress<R: tokio::io::AsyncRead + Unpin>(stdout: R, budget: Duration,
    mut counter: ProgressCounter, metrics: Option<&Metrics>) -> Result<()> {
    let mut input=BufReader::with_capacity(4096,stdout);
    let mut deadline=Instant::now()+Duration::from_secs(10);
    loop {
        let bytes=timeout_at(deadline,line(&mut input,512)).await.map_err(|_|Error::Encoder)??;
        let text=std::str::from_utf8(&bytes).map_err(|_|Error::Encoder)?;
        let previous = match counter { ProgressCounter::Encoded(count) => Some(count), _ => None };
        if counter.observe(text.trim())? {
            if let (Some(metrics), Some(previous), ProgressCounter::Encoded(count)) = (metrics, previous, &counter) {
                metrics.encoded.fetch_add(count - previous, Relaxed);
            }
            deadline=Instant::now()+budget;
        }
    }
}
pub(crate) async fn encoder_progress<R: tokio::io::AsyncRead + Unpin>(stdout: R, budget: Duration, metrics: Option<&Metrics>) -> Result<()> {
    media_progress(stdout,budget,ProgressCounter::Encoded(0),metrics).await
}
pub(crate) async fn publisher_progress<R: tokio::io::AsyncRead + Unpin>(stdout: R, budget: Duration) -> Result<()> {
    media_progress(stdout,budget,ProgressCounter::Published(0),None).await
}
pub(crate) async fn av_progress<R: tokio::io::AsyncRead + Unpin>(stdout: R, budget: Duration) -> Result<()> {
    let mut input = BufReader::with_capacity(4096, stdout);
    let mut deadlines = [Instant::now() + Duration::from_secs(10); 2];
    let mut counts = [0; 2];
    loop {
        let deadline = deadlines[0].min(deadlines[1]);
        let bytes = timeout_at(deadline, line(&mut input, 512)).await.map_err(|_| Error::Encoder)??;
        let now = Instant::now();
        if now >= deadline {
            return Err(Error::Encoder);
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| Error::Encoder)?.trim();
        for (index, key) in ["video_packet=", "audio_packet="].into_iter().enumerate() {
            if let Some(count) = text.strip_prefix(key) {
                if advance_count(&mut counts[index], count)? {
                    deadlines[index] = now + budget;
                }
                break;
            }
        }
    }
}
pub(crate) async fn retire(child: &mut Child) -> Result<()> {
    if child.try_wait().map_err(|_|Error::Cleanup)?.is_some() { return Ok(()); }
    child.start_kill().map_err(|_|Error::Cleanup)?;
    timeout(Duration::from_secs(3),child.wait()).await.map_err(|_|Error::Cleanup)?
        .map_err(|_|Error::Cleanup)?;
    Ok(())
}
pub(crate) async fn camera_source(config:&Config, policy:&Prepared, stop:&mut watch::Receiver<bool>, metrics: Option<Arc<Metrics>>) -> Result<Reader<crate::tls::Socket>> {
    if *stop.borrow() { return Err(Error::Stopped); }
    tokio::select! {
        biased;
        _=stop.changed()=>Err(Error::Stopped),
        error=policy.guard()=>Err(error),
        result=timeout(Duration::from_secs(5),async {
            let started=metrics.as_ref().map(|_| Instant::now());
            let socket=TcpStream::connect(config.camera).await?;
            socket.set_nodelay(true)?;
            let mut socket=policy.connect(socket).await?;
            let path=if config.camera_audio { media_stream::wire::CONTROLLED_AV_PATH } else if config.detections.is_some() { "/stream?metadata=1" } else { "/stream" };
            let request=format!("GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",config.camera);
            socket.write_all(request.as_bytes()).await?;
            let mut reader = if config.camera_audio {
                Reader::start_controlled(socket,config.width,config.height).await?
            } else {
                Reader::start(socket,config.width,config.height).await?
            };
            if let (Some(metrics),Some(started)) = (&metrics,started) { metrics.admission.observe(started.elapsed()); }
            reader.metrics = metrics;
            Ok(reader)
        })=>result.map_err(|_|Error::Timeout)?,
    }
}
async fn attempt(config:&Config, token:&str, policy:&Prepared, stop:&mut watch::Receiver<bool>, metrics: Option<Arc<Metrics>>) -> Result<()> {
    if *stop.borrow() { return Err(Error::Stopped); }
    if config.detections.is_some() || config.camera_audio { return crate::video::attempt(config, token, policy, stop, metrics).await; }
    let source=camera_source(config,policy,stop,metrics.clone()).await?;
    let mut encoder=encoder(config,EncodedMedia::MpegTs).spawn().map_err(|_|Error::Encoder)?;
    let mut publisher=match publisher(config,EncodedMedia::MpegTs).spawn() {
        Ok(child)=>child,
        Err(_)=>{ retire(&mut encoder).await?; return Err(Error::Encoder); }
    };
    let outcome=match (encoder.stdin.take(),encoder.stdout.take(),encoder.stderr.take(),publisher.stdin.take(),publisher.stdout.take()) {
        (Some(input),Some(encoded),Some(progress),Some(output),Some(published))=>{
            let budget=Duration::from_millis(config.frame_timeout_ms);
            tokio::select! {
                biased;
                _=stop.changed()=>Err(Error::Stopped),
                status=encoder.wait()=>{
                    eprintln!("nxrs-camera-ingest: encoder exit {:?}",status.ok().and_then(|s|s.code()));
                    Err(Error::Encoder)
                },
                status=publisher.wait()=>{
                    eprintln!("nxrs-camera-ingest: publisher exit {:?}",status.ok().and_then(|s|s.code()));
                    Err(Error::Encoder)
                },
                error=policy.guard()=>Err(error),
                result=pump(source,input,budget)=>result,
                result=relay(encoded,output,token,budget.max(Duration::from_secs(5)))=>{ eprintln!("nxrs-camera-ingest: encoded relay stopped"); result },
                result=encoder_progress(progress,budget.max(Duration::from_secs(3)),metrics.as_deref())=>{ eprintln!("nxrs-camera-ingest: encoder progress stopped"); result },
                result=publisher_progress(published,budget.max(Duration::from_secs(3)))=>{ eprintln!("nxrs-camera-ingest: publisher progress stopped"); result },
            }
        }
        _=>Err(Error::Encoder),
    };
    // Attempt both barriers. A failed reap forbids another source admission.
    let a=retire(&mut encoder).await;
    let b=retire(&mut publisher).await;
    if a.is_err() || b.is_err() { return Err(Error::Cleanup); }
    outcome
}
/// One source connection and encoder at a time. Retry delay caps at eight seconds.
pub async fn run(config:Config, stop:watch::Receiver<bool>) -> Result<()> {
    run_with_metrics(config, stop, None).await
}
pub async fn run_with_metrics(config:Config, stop:watch::Receiver<bool>, metrics: Option<Arc<Metrics>>) -> Result<()> {
    let policy=Prepared::load(&config)?;
    run_prepared(config, policy, stop, metrics).await
}
pub(crate) async fn run_prepared(config:Config, policy:Prepared, mut stop:watch::Receiver<bool>, metrics: Option<Arc<Metrics>>) -> Result<()> {
    config.validate()?;
    let token=zeroize::Zeroizing::new(config.token()?);
    let mut delay=1;
    loop {
        let start=Instant::now();
        if let Some(metrics) = &metrics { metrics.attempts.fetch_add(1, Relaxed); }
        let result = attempt(&config,&token,&policy,&mut stop,metrics.clone()).await;
        if let Some(metrics) = &metrics {
            if !matches!(result, Err(Error::Stopped)) { metrics.failures.fetch_add(1, Relaxed); }
            if matches!(result, Err(Error::Stale)) { metrics.stale.fetch_add(1, Relaxed); }
        }
        match result {
            Err(Error::Stopped)=>return Ok(()),
            Err(Error::Cleanup)=>return Err(Error::Cleanup),
            Err(Error::Authentication)=>return Err(Error::Authentication),
            result=>{
                let category=result.err().unwrap_or(Error::Encoder);
                eprintln!("nxrs-camera-ingest: retired source/encoder ({category}); retrying");
            }
        }
        if start.elapsed()>=Duration::from_secs(30) { delay=1; }
        tokio::select! {
            biased;
            _=stop.changed()=>return Ok(()),
            error=policy.guard()=>return Err(error),
            _=sleep(Duration::from_secs(delay))=>{},
        }
        delay=(delay*2).min(8);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audio_publication_cannot_keep_stale_video_alive() {
        let (mut tx, rx) = tokio::io::duplex(1024);
        let producer = tokio::spawn(async move {
            for count in 1.. {
                let progress = format!("audio_packet={count}\nvideo_packet=1\n");
                if tx.write_all(progress.as_bytes()).await.is_err() {
                    return;
                }
                sleep(Duration::from_millis(5)).await;
            }
        });
        let result = timeout(Duration::from_secs(1), av_progress(rx, Duration::from_millis(40))).await;
        producer.abort();
        let _ = producer.await;
        assert!(matches!(result, Ok(Err(Error::Encoder))));
    }

    #[tokio::test]
    #[ignore = "requires native FFmpeg with libx264; run in media qualification"]
    async fn small_paced_camera_frames_encode_within_startup_budget() {
        use tokio::io::AsyncBufReadExt;
        let ffmpeg=std::env::var("NXRS_TEST_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".into());
        let image=Command::new(&ffmpeg).args(["-nostdin","-hide_banner","-loglevel","error",
            "-f","lavfi","-i","testsrc2=size=320x240:rate=4","-frames:v","2",
            "-threads","1","-c:v","mjpeg","-f","image2pipe","pipe:1"])
            .output().await.unwrap();
        assert!(image.status.success() && !image.stdout.is_empty());
        let config:Config=serde_json::from_value(serde_json::json!({
            "camera":"127.0.0.1:1","allow_insecure_camera_http":true,"rtsp":"127.0.0.1:2",
            "stream_path":"reference","publisher_user":"publisher_reference","publisher_token_file":"/private/token",
            "ffmpeg":ffmpeg,"publisher":"/not/started","width":320,"height":240,"frame_timeout_ms":2000
        })).unwrap();
        let mut child=encoder(&config,EncodedMedia::MpegTs).spawn().unwrap();
        let mut input=child.stdin.take().unwrap();
        let mut output=child.stdout.take().unwrap();
        let progress=child.stderr.take().unwrap();
        let writer=tokio::spawn(async move {
            loop {
                if input.write_all(&image.stdout).await.is_err() || input.write_all(&image.stdout).await.is_err() { break; }
                sleep(Duration::from_millis(250)).await;
            }
        });
        let reader=tokio::spawn(async move { tokio::io::copy(&mut output,&mut tokio::io::sink()).await.unwrap() });
        let outcome=timeout(Duration::from_secs(10),async {
            let mut lines=BufReader::new(progress).lines();
            while let Some(line)=lines.next_line().await.unwrap() {
                if line.strip_prefix("frame=").and_then(|v|v.trim().parse::<u64>().ok()).is_some_and(|n|n>=10) {
                    return true;
                }
            }
            false
        }).await;
        retire(&mut child).await.unwrap();
        writer.abort(); let _=writer.await;
        let bytes=reader.await.unwrap();
        assert!(matches!(outcome,Ok(true)) && bytes>0,"progress={outcome:?}, bytes={bytes}");
    }
    #[test] fn progress_matches_encoded_and_copy_output_contracts() {
        let mut encoded=ProgressCounter::Encoded(0);
        assert_eq!(encoded.observe("out_time_us=40000"),Ok(false));
        assert_eq!(encoded.observe("frame=0"),Ok(false));
        assert_eq!(encoded.observe("frame=2"),Ok(true));
        assert_eq!(encoded.observe("frame=2"),Ok(false));
        assert_eq!(encoded.observe("frame=1"),Err(Error::Encoder));
        let mut copy=ProgressCounter::Published(0);
        assert_eq!(copy.observe("out_time_us=40000"),Ok(false));
        assert_eq!(copy.observe("packet=0"),Ok(false));
        assert_eq!(copy.observe("packet=1"),Ok(true));
        assert_eq!(copy.observe("packet=1"),Ok(false));
        assert_eq!(copy.observe("packet=0"),Err(Error::Encoder));
        assert_eq!(copy.observe("frame=1000"),Ok(false));
        assert_eq!(copy.observe("packet=invalid"),Err(Error::Encoder));
    }
    #[tokio::test] async fn copy_progress_renews_without_an_encoded_frame_counter() {
        let (mut output,input)=tokio::io::duplex(4096);
        let producer=tokio::spawn(async move {
            for packet in [1,2,3,4] {
                output.write_all(format!("packet={packet}\n").as_bytes()).await.unwrap();
                sleep(Duration::from_millis(100)).await;
            }
            std::future::pending::<()>().await;
        });
        let start=Instant::now();
        let outcome=timeout(Duration::from_secs(3),publisher_progress(input,Duration::from_millis(500))).await;
        producer.abort(); let _=producer.await;
        assert_eq!(outcome.unwrap(),Err(Error::Encoder));
        assert!(start.elapsed()>=Duration::from_millis(600));
    }
    #[tokio::test] async fn repeated_copy_time_and_unrelated_fields_do_not_renew_deadline() {
        let (mut output,input)=tokio::io::duplex(4096);
        let producer=tokio::spawn(async move {
            let mut frames=1;
            loop {
                if output.write_all(format!("frame={frames}\npacket=1\n").as_bytes()).await.is_err() { return; }
                frames+=1;
                sleep(Duration::from_millis(25)).await;
            }
        });
        let outcome=timeout(Duration::from_secs(2),publisher_progress(input,Duration::from_millis(250))).await;
        producer.abort(); let _=producer.await;
        assert_eq!(outcome.unwrap(),Err(Error::Encoder));
    }
    #[test] fn arrival_clock_is_relative_not_device_epoch() {
        let mut lag=Lag::default(); let t=Instant::now();
        let captured=9_000_000;
        assert!(lag.observe(captured,t).is_ok());
        assert!(lag.observe(captured+100,t+Duration::from_millis(100)).is_ok());
        assert_eq!(lag.observe(captured+150,t+Duration::from_millis(1200)),Err(Error::Stale));
    }
    #[tokio::test] async fn already_cancelled_does_not_connect_or_spawn() {
        let c:Config=serde_json::from_value(serde_json::json!({
            "camera":"127.0.0.1:1","allow_insecure_camera_http":true,"rtsp":"127.0.0.1:2",
            "stream_path":"reference","publisher_user":"publisher_reference","publisher_token_file":"/private/token",
            "ffmpeg":"/does/not/exist","publisher":"/also/not/present","width":320,"height":240,"frame_timeout_ms":3000
        })).unwrap();
        let (_tx,mut rx)=watch::channel(true);
        assert_eq!(attempt(&c,"not-used",&Prepared::load(&c).unwrap(),&mut rx,None).await,Err(Error::Stopped));
    }
}
