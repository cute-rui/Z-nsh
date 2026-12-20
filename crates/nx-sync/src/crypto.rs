use crate::{Error, Result};
use age::{secrecy::ExposeSecret, x25519::Identity};
use zeroize::Zeroizing;

pub struct Recovery(Identity);
impl Recovery {
    pub fn generate() -> Self {
        Self(Identity::generate())
    }
    pub fn import(key: &str) -> Result<Self> {
        key.trim().parse().map(Self).map_err(|_| Error::WrongKey)
    }
    pub fn expose(&self) -> Zeroizing<String> {
        Zeroizing::new(self.0.to_string().expose_secret().to_owned())
    }
    pub fn qr_svg(&self) -> Result<String> {
        let code =
            qrcode::QrCode::new(self.expose().as_bytes()).map_err(|_| Error::InvalidConfig)?;
        Ok(code
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(280, 280)
            .build())
    }
    pub(crate) fn seal(&self, data: &[u8]) -> Result<Vec<u8>> {
        age::encrypt(&self.0.to_public(), data).map_err(|_| Error::Integrity)
    }
    pub(crate) fn open(&self, data: &[u8]) -> Result<Vec<u8>> {
        age::decrypt(&self.0, data).map_err(|_| Error::WrongKey)
    }
}
