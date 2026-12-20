//! Example private v1 image worker. The caller supplies a TIFF on stdin.
//! Print a receipt for a service request or a grayscale PNG for an output job.
use anyhow::{bail, Result};
use sha2::{Digest, Sha256};
use std::io::{self, Cursor, Read, Write};

fn main() -> Result<()> {
    let mut input = Vec::new();
    io::stdin().take(768 << 20).read_to_end(&mut input)?;
    let image = image::load_from_memory_with_format(&input, image::ImageFormat::Tiff)?;
    match std::env::args().nth(1).as_deref() {
        Some("--znsh-service-v1") => {
            let receipt = serde_json::json!({
                "schema":1,
                "image":format!("{:x}",Sha256::digest(&input)),
                "message":format!("{} × {} pixels",image.width(),image.height())
            });
            serde_json::to_writer(io::stdout().lock(), &receipt)?;
        }
        Some("--znsh-output-v1") => {
            let mut png = Cursor::new(Vec::new());
            image
                .grayscale()
                .write_to(&mut png, image::ImageFormat::Png)?;
            io::stdout().lock().write_all(png.get_ref())?;
        }
        _ => bail!("Expected a version 1 service or output request"),
    }
    Ok(())
}
