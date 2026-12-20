use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

const SCRIPT: &str = include_str!("../../../../tools/windows-integration/Update.ps1");

fn publisher() -> Option<&'static str> {
    option_env!("ZNSH_WINDOWS_SIGNER_SHA256")
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn enabled() -> bool {
    publisher().is_some()
        && std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("unins000.exe").is_file()))
            .unwrap_or(false)
}

pub(super) fn schedule(offer: &Offer) -> Result<String> {
    if !enabled() {
        return Err(Error::Unsupported);
    }
    let old = offer.rollback.as_ref().ok_or(Error::InvalidConfig)?;
    let new = offer.verified.as_deref().ok_or(Error::Integrity)?;
    let previous = offer.dir.join(format!("{}.exe", old.sha256));
    check_file(&previous, old)?;
    check_file(new, &offer.entry)?;
    let shell = PathBuf::from(std::env::var_os("SystemRoot").ok_or(Error::Unsupported)?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !shell.is_absolute() || !shell.is_file() {
        return Err(Error::Unsupported);
    }
    let mut child = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("{SCRIPT}\nexit (Start-WorkstationUpdate)\n"))
        .env("ZNSH_WAIT_PID", std::process::id().to_string())
        .env("ZNSH_CURRENT_PATH", &previous)
        .env("ZNSH_CURRENT_DIGEST", &old.sha256)
        .env("ZNSH_NEW_PATH", new)
        .env("ZNSH_NEW_DIGEST", &offer.entry.sha256)
        .env("ZNSH_CERTIFICATE", publisher().ok_or(Error::Unsupported)?)
        .env("ZNSH_CATALOG_EXPIRY", offer.expires.to_string())
        .current_dir(&offer.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().ok_or(Error::LocalIo)?);
    if reader.read_line(&mut line).is_err() || line.trim() != "VERIFIED" {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Integrity);
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok("Both installers verified. Finish work and quit within 15 minutes to update.".into())
}
