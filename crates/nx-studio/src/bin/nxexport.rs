use nx_studio::imaging::{export, Output};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let [flag, path] = args.as_slice() {
        if flag == "--snapshot" {
            return nx_studio::run_helper(std::io::stdin().lock(), Path::new(path));
        }
    }
    let [input, output, options] = args.as_slice() else {
        anyhow::bail!(r#"Usage: nxexport INPUT OUTPUT '{{"format":"jpeg","quality":4}}'"#);
    };
    let source = std::fs::canonicalize(input)?;
    let root = source.parent().unwrap();
    let sidecar = nx_library::shared_sidecar(&source)?;
    let document = if sidecar.exists() {
        nx_core::sidecar_value(&std::fs::read(sidecar)?)?
    } else {
        serde_json::json!({"schema":2,"editor":"Z-nsh/2"})
    };
    let settings: Output = serde_json::from_str(options)?;
    let bytes = export(root, &source, &document, &settings, Path::new(output))?;
    println!("Exported {bytes} bytes");
    Ok(())
}
