use nx_studio::calibration::{compare_linear, fit, freeze_linear, sample, verify, verify_suite};
fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [action, dir] = args.as_slice() {
        anyhow::ensure!(action == "verify-suite", "Expected verify-suite");
        println!("{}", verify_suite(std::path::Path::new(dir))?);
        return Ok(());
    }
    if let [action, dir, style, decoder] = args.as_slice() {
        anyhow::ensure!(action == "compare-linear", "Expected compare-linear");
        println!(
            "{}",
            compare_linear(
                std::path::Path::new(dir),
                style,
                std::path::Path::new(decoder)
            )?
        );
        return Ok(());
    }
    let [command, dir, style] = args.as_slice() else {
        anyhow::bail!("Usage: nxcalib verify-suite DIRECTORY or nxcalib sample|fit|verify|freeze-linear DIRECTORY auto|standard|flat|vivid or nxcalib compare-linear DIRECTORY STYLE PATH_TO_NXLINEAR")
    };
    let path = std::path::Path::new(dir);
    match command.as_str() {
        "freeze-linear" => freeze_linear(path, style)?,
        "sample" => sample(path, style)?,
        "fit" => fit(path, style)?,
        "verify" => println!("{}", verify(path, style)?),
        _ => anyhow::bail!("Unknown action"),
    }
    Ok(())
}
