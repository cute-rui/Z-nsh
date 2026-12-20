//! Optional routing and additional leaf certificate checks for delivery.
//! Always run rustls' standard verification first, including the server name.
use super::Target;
use crate::{Error, Result};
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(super) fn proxy(raw: &str) -> Result<Option<ureq::Proxy>> {
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 512
        || !raw.is_ascii()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Error::InvalidConfig);
    }
    let (scheme, authority) = raw.split_once("://").ok_or(Error::InvalidConfig)?;
    let (host, port) = authority.rsplit_once(':').ok_or(Error::InvalidConfig)?;
    if !matches!(scheme, "http" | "socks5")
        || host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || !port.bytes().all(|b| b.is_ascii_digit())
        || port.parse::<u16>().unwrap_or(0) == 0
    {
        return Err(Error::InvalidConfig);
    }
    ureq::Proxy::new(raw)
        .map(Some)
        .map_err(|_| Error::InvalidConfig)
}

pub(super) fn fingerprints(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() {
        return Ok(vec![]);
    }
    let list = raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    if list.len() > 2
        || list
            .iter()
            .any(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(Error::InvalidConfig);
    }
    Ok(list)
}

#[derive(Debug)]
struct Pinned {
    trust: Arc<WebPkiServerVerifier>,
    accepted: Vec<String>,
}
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let verified = self.trust.verify_server_cert(end, chain, name, ocsp, now)?;
        let digest = format!("{:x}", Sha256::digest(end.as_ref()));
        if !self.accepted.contains(&digest) {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(verified)
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.trust.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.trust.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.trust.supported_verify_schemes()
    }
}

pub(super) fn tls(t: &Target) -> Result<Arc<ClientConfig>> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[cfg(test)]
    let roots = {
        let mut roots = roots;
        if url::Url::parse(&t.url)
            .ok()
            .is_some_and(|url| url.host_str() == Some("127.0.0.1"))
        {
            if let Some(path) = std::env::var_os("NX_FTPS_CA") {
                roots
                    .add(CertificateDer::from(std::fs::read(path)?))
                    .map_err(|_| Error::InvalidConfig)?;
            }
        }
        roots
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::InvalidConfig)?;
    let accepted = fingerprints(&t.certificates)?;
    let client = if accepted.is_empty() {
        builder.with_root_certificates(roots)
    } else {
        let trust = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|_| Error::InvalidConfig)?;
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned { trust, accepted }))
    };
    Ok(Arc::new(client.with_no_client_auth()))
}

pub(super) fn agent(t: &Target) -> Result<ureq::Agent> {
    let mut builder = crate::client_builder().tls_config(tls(t)?);
    if let Some(route) = proxy(&t.proxy)? {
        builder = builder.proxy(route)
    }
    Ok(builder.build())
}
