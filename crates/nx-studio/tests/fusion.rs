use anyhow::Result;
use image::{ImageBuffer, Rgb};
use nx_studio::catalog::Catalog;
use std::fs;

#[test]
fn half_pixel_samples_restore_grid_detail_and_exclude_motion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut names = vec![];
    for i in 0..8 {
        let file = format!("capture-{i}.tif");
        let gray = 20000u16 + ((i % 4) as u16) * 2000;
        let mut frame = ImageBuffer::from_pixel(48, 32, Rgb([gray; 3]));
        if i % 4 == 3 {
            frame[(11, 10)] = Rgb([59500; 3]);
        }
        frame.save(root.join(&file))?;
        names.push(file);
    }
    let mut library = Catalog::open(root)?;
    library.scan(|_| true)?;
    for n in [1, 2, 4, 8] {
        let name = format!("Stack-{n}.tif");
        let doubled = n > 1;
        let rejected = library.combine(&names[..n], &name, doubled, true, |_, _| true)?;
        let photo = image::open(root.join(&name))?.into_rgb16();
        assert_eq!(
            photo.dimensions(),
            if doubled { (96, 64) } else { (48, 32) }
        );
        assert_eq!(photo[(10, 10)][0], 20000);
        if n == 2 {
            assert_eq!(photo[(11, 11)][0], 22000)
        }
        if n >= 4 {
            assert_eq!(photo[(11, 10)][0], 22000);
            assert_eq!(photo[(10, 11)][0], 24000);
            assert_eq!(photo[(11, 11)][0], 26000);
            assert_eq!(photo[(23, 21)][0], 20000);
            assert_eq!(rejected, n / 4);
        }
        assert!(library
            .combine(&names[..n], &name, doubled, true, |_, _| true)
            .is_err());
    }
    let run =
        |items: &[String]| library.combine(items, "incomplete.tif", false, false, |_, _| true);
    assert!(run(&names[..3]).is_err());
    assert!(run(&[names[0].clone(), names[0].clone()]).is_err());
    assert!(library
        .combine(&names, "incomplete.tif", false, false, |i, _| i < 1)
        .is_err());
    assert!(!root.join("incomplete.tif").exists());
    let original = fs::read(root.join(&names[0]))?;
    assert!(library
        .combine(&names, &names[0], true, true, |_, _| true)
        .is_err());
    assert_eq!(original, fs::read(root.join(&names[0]))?);
    Ok(())
}
