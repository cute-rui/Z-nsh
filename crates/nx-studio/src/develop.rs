//! Invoke only the companion helper installed beside our executable.
//! Never search the library or PATH for programs.
use anyhow::{ensure, Context, Result};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn binary() -> Result<PathBuf> {
    let host = std::env::current_exe()?;
    let program = host.with_file_name(format!("nxraw{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        program.is_file() && !program.is_symlink(),
        "RAW development requires the nxraw desktop component"
    );
    Ok(program)
}
pub fn available() -> bool {
    binary().is_ok()
}
pub struct Developed {
    _temp: tempfile::TempDir,
    pub image: PathBuf,
}

pub fn decode(path: &Path) -> Result<Developed> {
    let binary = binary()?;
    let temp = tempfile::tempdir()?;
    let image = temp.path().join("rgb16.tif");
    let mut cmd = Command::new(binary);
    cmd.arg(path.canonicalize()?)
        .arg(&image)
        .current_dir(temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut job = cmd.spawn().context("Cannot start the RAW decoder")?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = job.try_wait()? {
            ensure!(
                status.success() && image.is_file(),
                "RAW image is damaged or unsupported by the decoder"
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = job.kill();
            let _ = job.wait();
            anyhow::bail!("RAW development timed out");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(Developed { _temp: temp, image })
}
