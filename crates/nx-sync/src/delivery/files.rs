//! SFTP and explicit FTPS. Both use a temporary name in the destination
//! directory, check byte counts and publish only after the upload succeeds.
use super::{Mode, Progress, Target, UploadTarget};
use crate::{engine::relative, Error, Result};
use russh::{
    client,
    keys::{HashAlg, PublicKeyOrCertificate},
};
use russh_sftp::{client::SftpSession, protocol::OpenFlags};

use std::{
    fs::File,
    io::Read,
    sync::{Arc, Mutex},
    time::Duration,
};
use suppaftp::{FtpError, RustlsConnector, RustlsFtpStream};
use tokio::{io::AsyncWriteExt, runtime::Builder, time::timeout};

const WAIT: Duration = Duration::from_secs(20);

struct Endpoint {
    host: String,
    port: u16,
    display: String,
}
fn endpoint(mode: Mode, url: &str) -> Result<Endpoint> {
    let (scheme, port) = match mode {
        Mode::Sftp => ("sftp", 22),
        Mode::Ftps => ("ftps", 21),
        _ => return Err(Error::InvalidConfig),
    };
    let uri = url::Url::parse(url).map_err(|_| Error::InvalidConfig)?;
    if url.chars().any(char::is_control)
        || url.len() > 512
        || uri.scheme() != scheme
        || !uri.username().is_empty()
        || uri.password().is_some()
        || !matches!(uri.path(), "" | "/")
        || uri.fragment().is_some()
        || uri.query().is_some()
        || uri.port() == Some(0)
    {
        return Err(Error::InvalidConfig);
    }
    let host = match uri.host().ok_or(Error::InvalidConfig)? {
        url::Host::Domain(name)
            if !name.is_empty()
                && name.len() <= 253
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)) =>
        {
            name.to_ascii_lowercase()
        }
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => ip.to_string(),
        _ => return Err(Error::InvalidConfig),
    };
    let port = uri.port().unwrap_or(port);
    let display = if host.contains(':') {
        format!("{scheme}://[{host}]:{port}")
    } else {
        format!("{scheme}://{host}:{port}")
    };
    Ok(Endpoint {
        host,
        port,
        display,
    })
}
pub(super) fn validate(t: &Target) -> Result<String> {
    let ep = endpoint(t.mode, &t.url)?;
    super::route::proxy(&t.proxy)?;
    super::route::fingerprints(&t.certificates)?;
    if !t.account.is_empty()
        || (t.mode == Mode::Sftp && !t.certificates.is_empty())
        || t.auth.is_empty()
        || t.user.is_empty()
        || t.user.starts_with('-')
        || [
            t.auth.as_str(),
            t.user.as_str(),
            t.folder.as_str(),
            t.camera.as_str(),
            t.date.as_str(),
        ]
        .iter()
        .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
        || t.mode == Mode::Sftp && (!t.pin.starts_with("SHA256:") || t.pin.len() != 50)
        || t.mode == Mode::Ftps && !t.pin.is_empty()
        || !t.resource.is_empty()
        || !t.header.is_empty()
        || !t.value.is_empty()
        || !t.mime.is_empty()
        || t.folder.contains("{date}") && t.date.is_empty()
        || t.folder.contains("{camera}") && t.camera.is_empty()
    {
        return Err(Error::InvalidConfig);
    }
    Ok(ep.display)
}
pub(super) fn remote(t: &Target, path: &str, id: &str) -> Result<String> {
    let name = path.rsplit('/').next().ok_or(Error::InvalidPath)?;
    let (stem, ext) = name.rsplit_once('.').ok_or(Error::InvalidPath)?;
    let folder = nx_contract::remote_dir(&t.folder, &t.camera, &t.date, stem)
        .map_err(|_| Error::InvalidConfig)?;
    let filename = if t.replace {
        name.to_owned()
    } else {
        format!("{stem}-{id}.{ext}")
    };
    let full = if folder.is_empty() {
        filename
    } else {
        format!("{folder}/{filename}")
    };
    relative(&full)?;
    if full.len() > 1024 || full.split('/').any(|s| s.starts_with('-') || s.len() > 240) {
        return Err(Error::InvalidPath);
    }
    Ok(full)
}

struct Verify {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}
impl client::Handler for Verify {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let actual = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(actual.clone());
        // A discovery connection always stops before authentication.
        Ok(self.expected.as_deref() == Some(actual.as_str()))
    }
}
fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(Builder::new_current_thread().enable_all().build()?)
}
async fn connect(ep: &Endpoint, proxy: &str, handler: Verify) -> Result<client::Handle<Verify>> {
    let cfg = client::Config {
        inactivity_timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    };
    timeout(WAIT, async {
        if proxy.is_empty() {
            return client::connect(Arc::new(cfg), (ep.host.as_str(), ep.port), handler)
                .await
                .map_err(|_| Error::Network);
        }
        let socket = super::tunnel::dial(proxy, &ep.host, ep.port).map_err(|_| Error::Network)?;
        socket.set_nonblocking(true)?;
        let socket = tokio::net::TcpStream::from_std(socket)?;
        client::connect_stream(Arc::new(cfg), socket, handler)
            .await
            .map_err(|_| Error::Network)
    })
    .await
    .map_err(|_| Error::Network)?
    .map_err(|_| Error::Network)
}
pub(super) fn probe(url: &str, proxy: &str) -> Result<(String, String)> {
    let ep = endpoint(Mode::Sftp, url)?;
    super::route::proxy(proxy)?;
    let seen = Arc::new(Mutex::new(None));
    let _ = runtime()?.block_on(connect(
        &ep,
        proxy,
        Verify {
            expected: None,
            seen: seen.clone(),
        },
    ));
    let fingerprint = seen.lock().unwrap().clone().ok_or(Error::Network)?;
    Ok((ep.display, fingerprint))
}

async fn sftp(t: &Target, data: &mut File, p: &Progress, dest: &str) -> Result<()> {
    let ep = endpoint(t.mode, &t.url)?;
    let seen = Arc::new(Mutex::new(None));
    let mut session = connect(
        &ep,
        &t.proxy,
        Verify {
            expected: Some(t.pin.clone()),
            seen: seen.clone(),
        },
    )
    .await
    .map_err(|e| {
        if seen
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|pin| pin != &t.pin)
        {
            Error::HostKey
        } else {
            e
        }
    })?;
    if seen.lock().unwrap().as_ref() != Some(&t.pin) {
        return Err(Error::HostKey);
    }
    p.check()?;
    let auth = timeout(
        WAIT,
        session.authenticate_password(t.user.clone(), t.auth.clone()),
    )
    .await
    .map_err(|_| Error::Network)?
    .map_err(|_| Error::Auth)?;
    if !auth.success() {
        return Err(Error::Auth);
    }
    let sftp = timeout(WAIT, async {
        let channel = session
            .channel_open_session()
            .await
            .map_err(|_| Error::Network)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| Error::Unsupported)?;
        SftpSession::new(channel.into_stream())
            .await
            .map_err(|_| Error::Unsupported)
    })
    .await
    .map_err(|_| Error::Network)??;
    sftp.set_timeout(30);
    let (folder, _) = dest.rsplit_once('/').unwrap_or(("", dest));
    let mut dir = String::new();
    for part in folder.split('/').filter(|s| !s.is_empty()) {
        dir.push_str(part);
        if sftp.symlink_metadata(dir.as_str()).await.is_err() {
            let _ = sftp.create_dir(dir.as_str()).await;
        }
        if !sftp
            .symlink_metadata(dir.as_str())
            .await
            .map_err(|_| Error::InvalidPath)?
            .is_dir()
        {
            return Err(Error::InvalidPath);
        }
        dir.push('/');
    }
    let temp = format!("{dir}znsh-{}.part", p.job.id);
    let exists = sftp.try_exists(dest).await.map_err(|_| Error::Network)?;
    if exists && !t.replace {
        return Err(Error::Conflict);
    }
    if sftp
        .try_exists(temp.as_str())
        .await
        .map_err(|_| Error::Network)?
    {
        sftp.remove_file(temp.as_str())
            .await
            .map_err(|_| Error::Conflict)?;
    }
    let mut file = sftp
        .open_with_flags(
            temp.as_str(),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        )
        .await
        .map_err(|_| Error::Conflict)?;
    let result = async {
        let mut body = p.meter(data.take(p.job.bytes), 0);
        let mut buffer = vec![0u8; 32768];
        let mut written = 0;
        loop {
            p.check()?;
            let n = body.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])
                .await
                .map_err(|_| Error::Network)?;
            written += n as u64;
        }
        file.shutdown().await.map_err(|_| Error::Network)?;
        if written != p.job.bytes
            || sftp
                .metadata(temp.as_str())
                .await
                .map_err(|_| Error::Network)?
                .len()
                != written
        {
            return Err(Error::Integrity);
        }
        p.check()?;
        if exists {
            if !sftp
                .posix_rename(temp.as_str(), dest)
                .await
                .map_err(|_| Error::Conflict)?
            {
                return Err(Error::Unsupported);
            }
        } else {
            sftp.rename(temp.as_str(), dest)
                .await
                .map_err(|_| Error::Conflict)?;
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = sftp.remove_file(temp.as_str()).await;
    }
    let _ = sftp.close().await;
    result
}

fn failure(e: FtpError) -> Error {
    match e {
        FtpError::ConnectionError(_) => Error::Network,
        FtpError::SecureError(_) => Error::Auth,
        _ => Error::Unsupported,
    }
}
fn ftps(t: &Target, data: &mut File, p: &Progress, dest: &str) -> Result<()> {
    let ep = endpoint(t.mode, &t.url)?;
    let socket = super::tunnel::dial(&t.proxy, &ep.host, ep.port).map_err(|_| Error::Network)?;
    let peer = socket.peer_addr()?.ip();
    let proxy = t.proxy.clone();
    let host = ep.host.clone();
    let direct = proxy.is_empty();
    let mut ftp = RustlsFtpStream::connect_with_stream(socket)
        .map_err(failure)?
        .passive_stream_builder(move |addr| {
            // Only accept the port. Never follow a server-provided PASV address.
            let target = if direct {
                peer.to_string()
            } else {
                host.clone()
            };
            super::tunnel::dial(&proxy, &target, addr.port()).map_err(FtpError::ConnectionError)
        });
    ftp.set_passive_nat_workaround(true);
    ftp.set_mode(
        if (direct && peer.is_ipv6()) || (!direct && ep.host.contains(':')) {
            suppaftp::Mode::ExtendedPassive
        } else {
            suppaftp::Mode::Passive
        },
    );
    let config = super::route::tls(t)?;
    let mut ftp = ftp
        .into_secure(RustlsConnector::from(config), &ep.host)
        .map_err(failure)?;
    p.check()?;
    ftp.login(&t.user, &t.auth).map_err(|_| Error::Auth)?;
    ftp.transfer_type(suppaftp::types::FileType::Binary)
        .map_err(failure)?;
    let mut parts = dest.split('/').peekable();
    let name = loop {
        let part = parts.next().ok_or(Error::InvalidPath)?;
        if parts.peek().is_none() {
            break part;
        }
        if ftp.cwd(part).is_err() {
            let _ = ftp.mkdir(part);
            ftp.cwd(part).map_err(|_| Error::InvalidPath)?;
        }
    };
    if !t.replace && ftp.size(name).is_ok() {
        return Err(Error::Conflict);
    }
    let temp = format!("znsh-{}.part", p.job.id);
    let result = (|| {
        let n = ftp
            .put_file(&temp, &mut p.meter(data.take(p.job.bytes), 0))
            .map_err(failure)?;
        if n != p.job.bytes || ftp.size(&temp).map_err(failure)? as u64 != n {
            return Err(Error::Integrity);
        }
        p.check()?;
        ftp.rename(temp.as_str(), name).map_err(|_| Error::Conflict)
    })();
    if result.is_err() {
        let _ = ftp.rm(&temp);
    }
    let _ = ftp.quit();
    result
}

pub(super) struct Files;
impl UploadTarget for Files {
    fn put(&self, t: &mut Target, data: &mut File, p: &Progress) -> Result<()> {
        let dest = remote(t, &p.job.path, &p.job.id)?;
        match t.mode {
            Mode::Sftp => runtime()?.block_on(sftp(t, data, p, &dest)),
            Mode::Ftps => ftps(t, data, p, &dest),
            _ => Err(Error::InvalidConfig),
        }
    }
}
