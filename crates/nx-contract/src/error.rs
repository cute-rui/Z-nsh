use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Json,
    Schema,
    Exposure,
    Rating,
    LutSize,
    LutEncoding,
    UploadCode,
    Range,
    Shape,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Error::Json => "invalid json",
            Error::Schema => "invalid schema",
            Error::Exposure => "exposure out of range",
            Error::Rating => "rating out of range",
            Error::LutSize => "lut3d size is not 65",
            Error::LutEncoding => "lut3d encoding is not srgb16",
            Error::UploadCode => "unknown upload error code",
            Error::Range => "value out of range",
            Error::Shape => "invalid shape",
        };
        f.write_str(text)
    }
}

impl std::error::Error for Error {}
