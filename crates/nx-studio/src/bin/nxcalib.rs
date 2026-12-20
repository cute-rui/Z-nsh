use nx_studio::calibration::{fit, sample, verify};
fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [command, dir, style] = args.as_slice() else {
        anyhow::bail!("Usage: nxcalib sample|fit|verify DIRECTORY auto|standard|flat|vivid")
    };
    let path = std::path::Path::new(dir);
    match command.as_str() {
        "sample" => sample(path, style)?,
        "fit" => fit(path, style)?,
        "verify" => println!("{}", verify(path, style)?),
        _ => anyhow::bail!("Unknown action"),
    }
    Ok(())
}
