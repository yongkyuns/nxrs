//! A per-camera pinned TLS issuer/time endpoint, owned by the Rust ingest process.
use crate::{
    config::{self, CameraTls, Config},
    runner, Error, Result,
};
use enrollment::{Commission, Enrollment};
use rcgen::{
    BasicConstraints, CertificateParams, CertificateRevocationListParams,
    CertificateSigningRequestParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyIdMethod,
    KeyPair, KeyUsagePurpose, PublicKeyData, SanType, SerialNumber, PKCS_ECDSA_P256_SHA256,
};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    ServerConfig,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use zeroize::Zeroizing;

fn configuration<T>(value: std::result::Result<T, impl std::fmt::Debug>) -> Result<T> {
    value.map_err(|_| Error::Configuration)
}
fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs())
        .map_err(|_| Error::Authentication)
}

fn observe_clock(previous: &AtomicU64) -> Result<u64> {
    let epoch = now()?;
    if epoch < previous.fetch_max(epoch, Ordering::Relaxed) {
        return Err(Error::Authentication);
    }
    Ok(epoch)
}

async fn request_header(
    tls: &mut tokio_rustls::server::TlsStream<TcpStream>,
    token: &[u8],
) -> Result<(bool, usize)> {
    let mut header = [0; 38];
    tls.read_exact(&mut header).await?;
    let renew = &header[..4] == enrollment::RENEW_MAGIC;
    if (!renew && &header[..4] != enrollment::MAGIC)
        || header[4..36].ct_eq(token).unwrap_u8() != 1
    {
        return Err(Error::Authentication);
    }
    let n = u16::from_be_bytes([header[36], header[37]]) as usize;
    if n > enrollment::MAX_CSR || (renew && n == 0) {
        return Err(Error::Protocol);
    }
    Ok((renew, n))
}

async fn renew_clock(
    mut tls: tokio_rustls::server::TlsStream<TcpStream>,
    token: Zeroizing<Vec<u8>>,
    clock: Arc<AtomicU64>,
) -> Result<()> {
    loop {
        // Renewal normally happens after 15 seconds. Retire idle peers and
        // bound a partially sent request without blocking new enrollments.
        if timeout(Duration::from_secs(25), request_header(&mut tls, &token))
            .await
            .map_err(|_| Error::Timeout)?? != (false, 0)
        {
            return Err(Error::Protocol);
        }
        let mut response = [0; 14];
        enrollment::response(&mut &mut response[..], observe_clock(&clock)?, &[])?;
        timeout(Duration::from_secs(5), async {
            tls.write_all(&response).await?;
            tls.flush().await
        })
            .await
            .map_err(|_| Error::Timeout)??;
    }
}

async fn retire_clock(task: &mut Option<JoinHandle<Result<()>>>) {
    if let Some(task) = task.take() {
        task.abort();
        let _ = task.await;
    }
}

#[cfg(unix)]
fn private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(Error::Io),
    }
    validate_dir(path)
}
#[cfg(unix)]
fn validate_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 {
        return Err(Error::Configuration);
    }
    Ok(())
}
#[cfg(not(unix))]
fn private_dir(_: &Path) -> Result<()> {
    Err(Error::Configuration)
}
#[cfg(not(unix))]
fn validate_dir(_: &Path) -> Result<()> {
    Err(Error::Configuration)
}
#[cfg(unix)]
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
#[cfg(not(unix))]
pub(crate) fn write_new(_: &Path, _: &[u8]) -> Result<()> {
    Err(Error::Configuration)
}

fn leaf(uri: &str, epoch: u64, serial: u64, client: bool) -> Result<CertificateParams> {
    let mut params = configuration(CertificateParams::new(Vec::<String>::new()))?;
    params.not_before = configuration(OffsetDateTime::from_unix_timestamp(epoch as i64 - 60))?;
    params.not_after = configuration(OffsetDateTime::from_unix_timestamp(epoch as i64 + 3600))?;
    params.serial_number = Some(SerialNumber::from(serial));
    params.is_ca = IsCa::ExplicitNoCa;
    params
        .distinguished_name
        .push(DnType::CommonName, "Nxrs camera enrollment");
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![if client {
        ExtendedKeyUsagePurpose::ClientAuth
    } else {
        ExtendedKeyUsagePurpose::ServerAuth
    }];
    params.subject_alt_names = vec![SanType::URI(configuration(uri.try_into())?)];
    params.use_authority_key_identifier_extension = true;
    Ok(params)
}

pub fn initialize(config: &Config) -> Result<()> {
    config.validate()?;
    let settings = config.bootstrap.as_ref().ok_or(Error::Configuration)?;
    private_dir(&settings.directory)?;
    if fs::read_dir(&settings.directory)?.next().is_some() {
        return Err(Error::Configuration);
    }
    let names = settings;
    let epoch = now()?;
    let ca_key = configuration(KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256))?;
    let mut ca = configuration(CertificateParams::new(Vec::<String>::new()))?;
    ca.distinguished_name
        .push(DnType::CommonName, "Nxrs enrollment authority");
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    ca.not_before = configuration(OffsetDateTime::from_unix_timestamp(epoch as i64 - 60))?;
    ca.not_after = configuration(OffsetDateTime::from_unix_timestamp(
        epoch as i64 + 10 * 365 * 86400,
    ))?;
    let ca_cert = configuration(ca.self_signed(&ca_key))?;
    let bootstrap_key = configuration(KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256))?;
    let mut bootstrap = leaf("urn:nxrs:bootstrap", epoch, 1, false)?;
    bootstrap.not_after = ca.not_after;
    let bootstrap_cert = configuration(bootstrap.self_signed(&bootstrap_key))?;
    let mut token = Zeroizing::new([0; 32]);
    configuration(getrandom::fill(&mut *token))?;
    let commission = configuration(Commission::new(
        settings.listen,
        Sha256::digest(bootstrap_cert.der()).into(),
        *token,
        names.site_id.clone(),
        names.camera_id.clone(),
        names.gateway_id.clone(),
    ))?;
    for (name, bytes) in [
        ("ca.pem", ca_cert.pem().into_bytes()),
        ("ca.key", ca_key.serialize_pem().into_bytes()),
        ("bootstrap.pem", bootstrap_cert.pem().into_bytes()),
        ("bootstrap.key", bootstrap_key.serialize_pem().into_bytes()),
        ("token", token.to_vec()),
        ("generation", b"0\n".to_vec()),
        ("commission.bin", configuration(commission.encode())?),
    ] {
        let bytes = Zeroizing::new(bytes);
        write_new(&settings.directory.join(name), &bytes)?;
    }
    Ok(())
}

struct Authority {
    config: Config,
    directory: PathBuf,
    issuer: Issuer<'static, KeyPair>,
    ca_der: Vec<u8>,
    bootstrap_pin: [u8; 32],
    token: Zeroizing<Vec<u8>>,
    generation: u64,
    clock: Arc<AtomicU64>,
    active: Option<Active>,
    grant_directory: Option<PathBuf>,
    metrics: Option<Arc<crate::metrics::Metrics>>,
}
struct Active {
    stop: watch::Sender<bool>,
    task: JoinHandle<Result<()>>,
    policy: crate::tls::Prepared,
}
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Authority {
    fn load(config: Config) -> Result<(Self, TlsAcceptor)> {
        config.validate()?;
        let directory = config
            .bootstrap
            .as_ref()
            .ok_or(Error::Configuration)?
            .directory
            .clone();
        validate_dir(&directory)?;
        let ca_pem = config::private_read(&directory.join("ca.pem"), 4096)?;
        let ca_key = Zeroizing::new(config::private_read(&directory.join("ca.key"), 4096)?);
        let issuer = configuration(Issuer::from_ca_cert_pem(
            configuration(std::str::from_utf8(&ca_pem))?,
            configuration(KeyPair::from_pem(configuration(std::str::from_utf8(
                &ca_key,
            ))?))?,
        ))?;
        let ca_der = configuration(CertificateDer::from_pem_slice(&ca_pem))?
            .as_ref()
            .to_vec();
        let certificate = configuration(CertificateDer::from_pem_slice(&config::private_read(
            &directory.join("bootstrap.pem"),
            4096,
        )?))?;
        let bootstrap_pin = Sha256::digest(&certificate).into();
        let key = Zeroizing::new(config::private_read(
            &directory.join("bootstrap.key"),
            4096,
        )?);
        let private = configuration(PrivateKeyDer::from_pem_slice(&key))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut server = configuration(
            ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13]),
        )?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], private)
        .map_err(|_| Error::Configuration)?;
        server.max_fragment_size = Some(4096);
        server.send_tls13_tickets = 0;
        server.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        let token = Zeroizing::new(config::private_read(&directory.join("token"), 32)?);
        if token.len() != 32 || token.iter().all(|b| *b == 0) {
            return Err(Error::Configuration);
        }
        let generation = configuration(std::str::from_utf8(&config::private_read(
            &directory.join("generation"),
            32,
        )?))?
        .trim()
        .parse()
        .map_err(|_| Error::Configuration)?;
        Ok((
            Self {
                config,
                directory,
                issuer,
                ca_der,
                bootstrap_pin,
                token,
                generation,
                clock: Arc::new(AtomicU64::new(now()?)),
                active: None,
                grant_directory: None,
                metrics: None,
            },
            TlsAcceptor::from(Arc::new(server)),
        ))
    }
    async fn retire(&mut self) -> Result<()> {
        if let Some(active) = self.active.as_mut() {
            let _ = active.stop.send(true);
            let result = (&mut active.task).await;
            self.active = None;
            if matches!(result, Err(_) | Ok(Err(Error::Cleanup))) {
                return Err(Error::Cleanup);
            }
        }
        Ok(())
    }
    fn config_for(&self, generation: u64) -> Result<Config> {
        let directory = self.directory.join(format!("grant-{generation}"));
        self.config_in(generation, &directory)
    }
    fn config_in(&self, generation: u64, directory: &Path) -> Result<Config> {
        let mut config = self.config.clone();
        let ip: [u8; 4] = config::private_read(&directory.join("camera.ip"), 4)?
            .try_into()
            .map_err(|_| Error::Configuration)?;
        config.camera.set_ip(ip.into());
        config.bootstrap = None;
        let names = self.config.bootstrap.as_ref().ok_or(Error::Configuration)?;
        config.camera_tls = Some(CameraTls {
            site_id: names.site_id.clone(),
            camera_id: names.camera_id.clone(),
            gateway_id: names.gateway_id.clone(),
            issuer_sha256: format!("{:x}", Sha256::digest(&self.ca_der)),
            enrollment_generation: generation,
            ca_certificate_file: self.directory.join("ca.pem"),
            camera_certificate_file: directory.join("camera.pem"),
            client_certificate_file: directory.join("client.pem"),
            client_key_file: directory.join("client.key"),
            crl_file: directory.join("crl.pem"),
        });
        Ok(config)
    }
    fn resume(&mut self) -> Result<()> {
        if self.generation == 0 {
            return Ok(());
        }
        let config = self.config_for(self.generation)?;
        config.validate()?;
        let _token = Zeroizing::new(config.token()?);
        match crate::tls::Prepared::load(&config) {
            Ok(policy) => {
                let (stop, receiver) = watch::channel(false);
                self.active = Some(Active {
                    stop,
                    task: tokio::spawn(runner::run_prepared(config, policy.clone(), receiver, self.metrics.clone())),
                    policy,
                });
            }
            Err(Error::Authentication) => {} // The camera's next renewal supplies a fresh grant.
            Err(error) => return Err(error),
        }
        self.grant_directory = Some(self.directory.join(format!("grant-{}", self.generation)));
        Ok(())
    }
    async fn enroll(
        &mut self,
        csr: &[u8],
        epoch: u64,
        address: std::net::Ipv4Addr,
        renew: bool,
    ) -> Result<Vec<u8>> {
        if !(address.is_private() || address.is_loopback()) {
            return Err(Error::Authentication);
        }
        let mut request = CertificateSigningRequestParams::from_pem(
            std::str::from_utf8(csr).map_err(|_| Error::Authentication)?,
        )
        .map_err(|_| Error::Authentication)?;
        if request.public_key.algorithm() != &PKCS_ECDSA_P256_SHA256 {
            return Err(Error::Authentication);
        }
        let client_key = if renew {
            let previous = self.grant_directory.as_ref().ok_or(Error::Authentication)?;
            if config::private_read(&previous.join("camera.ip"), 4)? != address.octets() {
                return Err(Error::Authentication);
            }
            crate::tls::check_public_key(&previous.join("camera.pem"), request.public_key.der_bytes())?;
            let pem = Zeroizing::new(config::private_read(&previous.join("client.key"), 32_768)?);
            configuration(KeyPair::from_pem(configuration(std::str::from_utf8(&pem))?))?
        } else {
            configuration(KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256))?
        };
        // Ignore all caller-requested names, usages, constraints and validity.
        let names = self.config.bootstrap.as_ref().ok_or(Error::Configuration)?;
        let own_uri = format!("urn:nxrs:camera:{}:{}", names.site_id, names.camera_id);
        let peer_uri = format!(
            "urn:nxrs:ingest:{}:{}:{}",
            names.site_id, names.gateway_id, names.camera_id
        );
        let generation = self
            .generation
            .checked_add(1)
            .filter(|n| *n <= 1_000_000_000)
            .ok_or(Error::Configuration)?;
        request.params = leaf(&own_uri, epoch, generation * 2, false)?;
        request
            .params
            .subject_alt_names
            .push(SanType::IpAddress(address.into()));
        let own = configuration(request.signed_by(&self.issuer))?;
        let peer = configuration(
            leaf(&peer_uri, epoch, generation * 2 + 1, true)?.signed_by(&client_key, &self.issuer),
        )?;
        let crl = configuration(
            CertificateRevocationListParams {
                this_update: configuration(OffsetDateTime::from_unix_timestamp(epoch as i64))?,
                next_update: configuration(OffsetDateTime::from_unix_timestamp(
                    epoch as i64 + 3600,
                ))?,
                crl_number: generation.into(),
                issuing_distribution_point: None,
                revoked_certs: vec![],
                key_identifier_method: KeyIdMethod::Sha256,
            }
            .signed_by(&self.issuer),
        )?;
        let enrollment = Enrollment {
            issuer_sha256: Sha256::digest(&self.ca_der).into(),
            own_uri,
            peer_uri,
            own: own.der().as_ref().to_vec(),
            issuer: self.ca_der.clone(),
            approved_peer: peer.der().as_ref().to_vec(),
            revocations: crl.der().as_ref().to_vec(),
        };
        let encoded = configuration(enrollment.encode())?;
        let mut nonce = [0; 16];
        configuration(getrandom::fill(&mut nonce))?;
        let staging = Staging(self.directory.join(format!(
            "pending-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        )));
        private_dir(&staging.0)?;
        for (name, bytes) in [
            ("camera.ip", address.octets().to_vec()),
            ("camera.pem", own.pem().into_bytes()),
            ("client.pem", peer.pem().into_bytes()),
            ("client.key", client_key.serialize_pem().into_bytes()),
            ("crl.pem", configuration(crl.pem())?.into_bytes()),
        ] {
            let bytes = Zeroizing::new(bytes);
            write_new(&staging.0.join(name), &bytes)?;
        }
        let config = self.config_in(generation, &staging.0)?;
        config.validate()?;
        let _token = Zeroizing::new(config.token()?);
        let policy = crate::tls::Prepared::load(&config)?;
        if !renew {
            // A replacement identity cannot overlap the old ingest/encoder.
            self.retire().await?;
        }
        let directory = self.directory.join(format!("grant-{generation}"));
        // An uncommitted orphan from an interrupted prior attempt is never active.
        if directory.exists() {
            fs::remove_dir_all(&directory)?;
        }
        fs::rename(&staging.0, &directory)?;
        let next = self.directory.join("generation.next");
        if next.exists() {
            fs::remove_file(&next)?;
        }
        write_new(&next, format!("{generation}\n").as_bytes())?;
        fs::rename(next, self.directory.join("generation"))?;
        self.generation = generation;
        if let Some(previous) = self.grant_directory.replace(directory) {
            fs::remove_dir_all(previous)?;
        }
        if renew {
            if let Some(active) = &self.active {
                active.policy.renew(&policy)?;
            }
        }
        Ok(encoded)
    }
}

/// Read-only authority preflight; an expired or absent media grant must not
/// prevent the endpoint starting to issue its replacement.
pub fn check(config: &Config) -> Result<()> {
    let _ = config.token()?;
    let _ = Authority::load(config.clone())?;
    Ok(())
}

pub async fn run(config: Config, stop: watch::Receiver<bool>) -> Result<()> {
    run_with_metrics(config, stop, None).await
}
/// Replaces the stopped normal gateway process. Binding the sole bootstrap
/// listener precedes upload; it remains owned through all retirement barriers.
/// After transfer this process continues enrollment/ingest for the new trial.
pub async fn update(config: Config, image: PathBuf, stop: watch::Receiver<bool>) -> Result<()> {
    execute(config, stop, Some(Exclusive::Update(image)), None).await
}
/// Replace the selected media owner for one authenticated maintenance exchange.
pub async fn maintenance(config: Config, operation: crate::maintenance::Operation, stop: watch::Receiver<bool>) -> Result<()> {
    execute(config, stop, Some(Exclusive::Maintenance(operation)), None).await
}
#[derive(Clone)]
enum Exclusive {
    Update(PathBuf),
    Maintenance(crate::maintenance::Operation),
}
pub async fn run_with_metrics(config: Config, stop: watch::Receiver<bool>, metrics: Option<Arc<crate::metrics::Metrics>>) -> Result<()> {
    execute(config, stop, None, metrics).await
}
async fn wait_upload(task: &mut Option<JoinHandle<Result<()>>>) -> Result<()> {
    match task {
        Some(task) => task.await.map_err(|_| Error::Cleanup)?,
        None => std::future::pending().await,
    }
}
/// Retain ownership through cancellation; a concurrent commit must not replay.
async fn cancel_upload(task: &mut Option<JoinHandle<Result<()>>>) -> Result<bool> {
    let Some(owner) = task.as_mut() else {
        return Ok(false);
    };
    owner.abort();
    let result = owner.await;
    *task = None;
    match result {
        Ok(Ok(())) => Ok(true),
        Ok(Err(error @ (Error::Configuration | Error::Cleanup))) => Err(error),
        Err(error) if !error.is_cancelled() => Err(Error::Cleanup),
        _ => Ok(false),
    }
}
fn start_upload(authority: &Authority, operation: &Exclusive) -> Result<JoinHandle<Result<()>>> {
    let config = authority.config_for(authority.generation)?;
    crate::check(&config)?;
    let operation = operation.clone();
    Ok(tokio::spawn(async move {
        match operation {
            Exclusive::Update(image) => crate::update::upload(&config, &image).await,
            Exclusive::Maintenance(operation) => crate::maintenance::execute(&config, &operation).await,
        }
    }))
}
async fn execute(
    config: Config,
    mut stop: watch::Receiver<bool>,
    mut operation: Option<Exclusive>,
    metrics: Option<Arc<crate::metrics::Metrics>>,
) -> Result<()> {
    let listen = config
        .bootstrap
        .as_ref()
        .ok_or(Error::Configuration)?
        .listen;
    let (mut authority, acceptor) = Authority::load(config)?;
    authority.metrics = metrics;
    let listener = TcpListener::bind(listen).await?;
    // Explicit wildcard binding opts into LAN discovery; static binds stay scoped.
    let discovery = if listen.ip().is_unspecified() { Some(UdpSocket::bind(listen).await?) } else { None };
    let mut packet = [0; enrollment::discovery::SIZE + 1];
    let operation_deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let mut upload = if let Some(operation) = &operation {
        if authority.generation == 0 {
            None
        } else {
            match start_upload(&authority, operation) {
                Ok(task) => Some(task),
                Err(Error::Authentication) => None,
                Err(error) => return Err(error),
            }
        }
    } else {
        authority.resume()?;
        None
    };
    let mut clock_session = None;
    let outcome=async {
        loop {
            let socket=tokio::select! {
                biased;
                _=stop.changed()=>return if matches!(operation, Some(Exclusive::Maintenance(_))) {
                    Err(Error::Stopped)
                } else { Ok(()) },
                _=tokio::time::sleep_until(operation_deadline), if operation.is_some()=>return Err(Error::Timeout),
                result=wait_upload(&mut upload)=>{
                    upload=None;
                    match result {
                        Ok(())=>{
                            if matches!(operation, Some(Exclusive::Maintenance(_))) { return Ok(()); }
                            operation=None;println!("Firmware transfer committed; continuing network enrollment and ingest.");
                        },
                        Err(error @ (Error::Configuration|Error::Cleanup))=>return Err(error),
                        Err(error) if matches!(operation, Some(Exclusive::Maintenance(_))) => return Err(error),
                        Err(_)=>eprintln!("Firmware transfer interrupted; awaiting fresh camera enrollment within the original deadline."),
                    }
                    continue;
                },
                value=listener.accept()=>value?.0,
                value=async { match &discovery {
                    Some(socket)=>socket.recv_from(&mut packet).await,
                    None=>std::future::pending().await,
                }}=>{
                    let (n,peer)=value?;
                    if enrollment::discovery::local_peer(peer).is_some() {
                        if let Some(reply)=enrollment::discovery::reply(&packet[..n],&authority.bootstrap_pin) {
                            let _=discovery.as_ref().unwrap().try_send_to(&reply,peer);
                        }
                    }
                    continue;
                },
            };
            let exclusive=operation.is_some();
            let maintenance_pending=matches!(operation, Some(Exclusive::Maintenance(_)));
            let request=async {
                #[cfg(feature="probe")]
                let handshake_started=tokio::time::Instant::now();
                let address=match socket.peer_addr()?.ip() {
                    std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_loopback()=>ip,
                    _=>return Err(Error::Authentication),
                };
                socket.set_nodelay(true)?;
                let mut tls=acceptor.accept(socket).await.map_err(|_|Error::Authentication)?;
                #[cfg(feature="probe")]
                eprintln!("nxrs-camera-ingest: bootstrap handshake ms={}",handshake_started.elapsed().as_millis());
                let (renew, n) = request_header(&mut tls, &authority.token).await?;
                let mut csr=vec![0;n];tls.read_exact(&mut csr).await?;
                retire_clock(&mut clock_session).await;
                let epoch=observe_clock(&authority.clock)?;
                let certificate=if n==0 { vec![] } else {
                    // A reboot changes the volatile key. Join the obsolete
                    // uploader before publishing/retrying against a new grant.
                    if !renew && upload.is_some() && matches!(operation, Some(Exclusive::Maintenance(_))) {
                        if cancel_upload(&mut upload).await? {
                            operation=None;
                            return Ok(());
                        }
                        return Err(Error::Cleanup);
                    }
                    if !renew && cancel_upload(&mut upload).await? { operation=None; }
                    let certificate=authority.enroll(&csr,epoch,address,renew).await?;
                    if !renew {
                        if let Some(operation)=&operation { upload=Some(start_upload(&authority,operation)?); }
                        else { authority.resume()?; }
                    } else if let (None, Some(operation @ Exclusive::Maintenance(_))) = (&upload, &operation) {
                        // A previously expired grant may now be usable. No command
                        // was dispatched before the new, authenticated renewal.
                        upload=Some(start_upload(&authority,operation)?);
                    } else if operation.is_none() && authority.active.as_ref().is_none_or(|a| a.task.is_finished()) {
                        authority.retire().await?;
                        authority.resume()?;
                    }
                    certificate
                };
                let response_epoch=observe_clock(&authority.clock)?;
                let mut bytes=Vec::new();enrollment::response(&mut bytes,response_epoch,&certificate)?;
                tls.write_all(&bytes).await?;tls.flush().await?;
                if n == 0 || renew {
                    clock_session = Some(tokio::spawn(renew_clock(
                        tls, authority.token.clone(), authority.clock.clone(),
                    )));
                }
                Ok(())
            };
            let result=tokio::select! {
                biased;
                _=stop.changed()=>return if maintenance_pending { Err(Error::Stopped) } else { Ok(()) },
                _=tokio::time::sleep_until(operation_deadline), if exclusive=>return Err(Error::Timeout),
                value=timeout(Duration::from_secs(5),request)=>value,
            };
            if maintenance_pending && operation.is_none() { return Ok(()); }
            if matches!(result,Ok(Err(Error::Cleanup|Error::Configuration))) { return Err(Error::Cleanup); }
        }
    }.await;
    retire_clock(&mut clock_session).await;
    if let Some(task) = upload {
        task.abort();
        let _ = task.await;
    }
    let retired = authority.retire().await;
    drop(listener);
    outcome?;
    retired
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (PathBuf, Config) {
        let root = std::env::temp_dir().join(format!(
            "nxrs-enroll-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_dir(&root).unwrap();
        write_new(
            &root.join("publisher.token"),
            b"1111111111111111111111111111111111111111111111111111111111111111",
        )
        .unwrap();
        let config:Config=serde_json::from_value(serde_json::json!({
            "camera":"127.0.0.1:9","allow_insecure_camera_http":false,"rtsp":"127.0.0.1:8554","stream_path":"camera","publisher_user":"publisher",
            "publisher_token_file":root.join("publisher.token"),"ffmpeg":"/missing/ffmpeg","publisher":"/missing/publisher","width":320,"height":240,"frame_timeout_ms":3000,
            "bootstrap":{"listen":"127.0.0.1:8444","directory":root.join("authority"),"site_id":"s","camera_id":"c","gateway_id":"g"}
        })).unwrap();
        (root, config)
    }
    #[tokio::test]
    async fn stopped_maintenance_without_acknowledgement_reports_failure() {
        let (root, mut config) = fixture();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        config.bootstrap.as_mut().unwrap().listen = match port {
            std::net::SocketAddr::V4(address) => address,
            _ => unreachable!(),
        };
        initialize(&config).unwrap();
        let (stop, receiver) = watch::channel(false);
        stop.send(true).unwrap();
        assert_eq!(maintenance(config, crate::maintenance::Operation::Reboot, receiver).await,
            Err(Error::Stopped));
        fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn verified_csr_permissions_are_replaced_and_ingest_retirement_survives_cancellation() {
        let (root, config) = fixture();
        initialize(&config).unwrap();
        assert!(initialize(&config).is_err());
        let packet = config::private_read(
            &root.join("authority/commission.bin"),
            Commission::MAX_BYTES as u64,
        )
        .unwrap();
        let commission = Commission::decode(&packet).unwrap();
        assert_eq!(commission.camera, "c");
        // Process interruption before pointer publication must not admit an
        // incomplete next grant. The next enrollment replaces that orphan.
        private_dir(&root.join("authority/grant-1")).unwrap();
        write_new(&root.join("authority/grant-1/orphan"), b"incomplete").unwrap();
        write_new(&root.join("authority/generation.next"), b"1\n").unwrap();
        check(&config).unwrap();
        let (mut authority, _) = Authority::load(config.clone()).unwrap();
        assert_eq!(authority.generation, 0);
        assert!(authority
            .enroll(
                b"invalid CSR",
                now().unwrap(),
                std::net::Ipv4Addr::LOCALHOST,
                false,
            )
            .await
            .is_err());
        assert_eq!(authority.generation, 0);
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let mut malicious = CertificateParams::new(vec!["evil.invalid".into()]).unwrap();
        malicious.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        malicious.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let request = malicious.serialize_request(&key).unwrap().pem().unwrap();
        let encoded = authority
            .enroll(
                request.as_bytes(),
                now().unwrap(),
                "127.0.0.2".parse().unwrap(),
                false,
            )
            .await
            .unwrap();
        let grant = Enrollment::decode(&encoded).unwrap();
        assert_eq!(grant.own_uri, commission.own_uri());
        let (_, certificate) = x509_parser::parse_x509_certificate(&grant.own).unwrap();
        let basic = certificate.basic_constraints().unwrap().unwrap();
        assert!(basic.critical);
        assert!(!basic.value.ca);
        let eku = certificate.extended_key_usage().unwrap().unwrap();
        assert!(eku.value.server_auth);
        assert!(!eku.value.client_auth);
        crate::check(&authority.config_for(1).unwrap()).unwrap();
        assert_eq!(
            authority.config_for(1).unwrap().camera.ip().octets(),
            [127, 0, 0, 2]
        );
        assert!(!root.join("authority/grant-1/orphan").exists());
        authority.retire().await.unwrap();
        let (release, wait) = tokio::sync::oneshot::channel();
        let (stop, _) = watch::channel(false);
        let policy = crate::tls::Prepared::load(&authority.config_for(1).unwrap()).unwrap();
        authority.active = Some(Active {
            stop,
            task: tokio::spawn(async {
                let _ = wait.await;
                Ok(())
            }),
            policy,
        });
        let other = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let other = CertificateParams::new(Vec::<String>::new()).unwrap()
            .serialize_request(&other).unwrap().pem().unwrap();
        let address = "127.0.0.2".parse().unwrap();
        assert!(matches!(
            authority.enroll(other.as_bytes(), now().unwrap(), address, true).await,
            Err(Error::Authentication)
        ));
        assert_eq!(authority.generation, 1);
        let renewed = authority.enroll(request.as_bytes(), now().unwrap(), address, true).await.unwrap();
        let renewed = Enrollment::decode(&renewed).unwrap();
        assert_ne!(renewed.own, grant.own);
        assert_ne!(renewed.approved_peer, grant.approved_peer);
        assert_eq!(authority.generation, 2);
        assert!(!authority.active.as_ref().unwrap().task.is_finished());
        assert!(timeout(Duration::from_millis(5), authority.retire())
            .await
            .is_err());
        assert!(authority.active.is_some());
        release.send(()).unwrap();
        authority.retire().await.unwrap();
        assert!(authority.active.is_none());
        let (restarted, _) = Authority::load(config).unwrap();
        assert_eq!(restarted.generation, 2);
        drop(restarted);
        for (outcome, expected) in [
            (Ok(()), Ok(true)),
            (Err(Error::Io), Ok(false)),
            (Err(Error::Configuration), Err(Error::Configuration)),
        ] {
            let mut upload = Some(tokio::spawn(async move { outcome }));
            tokio::task::yield_now().await; // Complete before the cancellation races it.
            assert_eq!(cancel_upload(&mut upload).await, expected);
            assert!(upload.is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
