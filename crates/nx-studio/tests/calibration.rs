use anyhow::Result;
use nx_studio::calibration::{fit, sample, verify, STYLES};
use serde_json::json;
use std::{fs, path::Path};
use tiff::encoder::{colortype::RGB16, TiffEncoder};

fn write(path: &Path, data: &[u16]) -> Result<()> {
    let file = fs::File::create(path)?;
    TiffEncoder::new(file)?.write_image::<RGB16>(data.len() as u32 / 3, 1, data)?;
    Ok(())
}

#[test]
fn cli_calibration_replays_known_channel_transforms_and_rejects_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    for (style, order) in STYLES
        .into_iter()
        .zip([[0, 1, 2], [1, 2, 0], [2, 0, 1], [0, 2, 1]])
    {
        let mut pairs = vec![];
        for shot in 0..9u16 {
            let input = format!("{shot}.tif");
            let target = format!("{shot}-{style}.tif");
            let mut pixels = vec![shot, shot, shot];
            for i in 0..=64 {
                let p = ((i * 65535 + 32) / 64) as u16;
                let d = p.min(65535 - p);
                pixels.extend([p, p, p, p - d, p + d, p, p, p - d, p + d]);
            }
            let output: Vec<_> = pixels
                .chunks_exact(3)
                .flat_map(|p| order.map(|i| p[i]))
                .collect();
            write(&dir.join(&input), &pixels)?;
            write(&dir.join(&target), &output)?;
            pairs.push(
                json!({"input":input,"target":target,"parameters":{"shot":shot,"style":style}}),
            );
        }
        fs::write(
            dir.join(format!("{style}.json")),
            json!({"version":"fixture-v1","camera":"synthetic RGB permutations","samples":pairs})
                .to_string(),
        )?;
        sample(dir, style)?;
        fit(dir, style)?;
        let result = verify(dir, style)?;
        assert_eq!(result["passed"], true);
        assert!(result["neutralMaxLsb"].as_u64().unwrap() <= 1);
        assert!(result["rmse"].as_f64().unwrap() < 0.0001);
        if let Some(out) = std::env::var_os("NX_CALIB_REPORT_DIR") {
            fs::create_dir_all(&out)?;
            fs::copy(
                dir.join(format!("{style}-report.json")),
                Path::new(&out).join(format!("{style}.json")),
            )?;
        }
        fs::write(dir.join(format!("0-{style}.tif")), b"modified")?;
        assert!(verify(dir, style).is_err());
    }
    Ok(())
}
