//! Normalize tagged input to the sRGB working space of the calibrated lattice.
//! Standard ICC transforms use RGB16 samples and reuse a single row buffer.
use crate::{bounded, calibration::Frame, presentation::PrintOptions, relative};
use anyhow::{ensure, Result};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use nx_contract::{Adjust, LutMode};
use std::path::Path;

fn load(root: &Path, name: &str) -> Result<Vec<u8>> {
    let icc = match name {
        "sRGB" => ColorProfile::new_srgb(),
        "Adobe RGB" => ColorProfile::new_adobe_rgb(),
        "ProPhoto RGB" => ColorProfile::new_pro_photo_rgb(),
        "Display P3" => ColorProfile::new_display_p3(),
        "BT.2020" => ColorProfile::new_bt2020(),
        file => {
            ensure!(
                file.to_ascii_lowercase().ends_with(".icc")
                    || file.to_ascii_lowercase().ends_with(".icm"),
                "Expected an RGB ICC profile"
            );
            return bounded(&relative(root, file)?, 8 << 20);
        }
    };
    Ok(icc.encode()?)
}
fn rgb(bytes: &[u8]) -> Result<ColorProfile> {
    ensure!(bytes.len() <= 8 << 20, "ICC profile too large");
    let profile = ColorProfile::new_from_slice(bytes)?;
    ensure!(
        profile.color_space == DataColorSpace::Rgb,
        "Expected an RGB ICC profile"
    );
    Ok(profile)
}
fn convert(frame: &mut Frame, src: &ColorProfile, dst: &ColorProfile) -> Result<()> {
    transform(frame, src, dst, TransformOptions::default())
}
fn intent(relative: bool) -> TransformOptions {
    TransformOptions {
        rendering_intent: if relative {
            moxcms::RenderingIntent::RelativeColorimetric
        } else {
            moxcms::RenderingIntent::Perceptual
        },
        ..Default::default()
    }
}
pub(crate) fn check_monitor(root: &Path, name: &str) -> Result<()> {
    rgb(&load(root, name)?)?;
    Ok(())
}
fn transform(
    frame: &mut Frame,
    src: &ColorProfile,
    dst: &ColorProfile,
    options: TransformOptions,
) -> Result<()> {
    let transform = src.create_transform_16bit(Layout::Rgb, dst, Layout::Rgb, options)?;
    let width = frame.width() as usize * 3;
    let mut converted = vec![0; width];
    for row in frame.as_mut().chunks_exact_mut(width) {
        transform.transform(row, &mut converted)?;
        row.copy_from_slice(&converted);
    }
    Ok(())
}
pub fn input(
    root: &Path,
    pixels: &mut Frame,
    embedded: Option<Vec<u8>>,
    assign: &str,
) -> Result<Option<Vec<u8>>> {
    let source = match assign {
        "" | "Embedded" => embedded,
        name => Some(load(root, name)?),
    };
    if let Some(bytes) = source.as_ref() {
        if assign != "sRGB" {
            convert(pixels, &rgb(bytes)?, &ColorProfile::new_srgb())?;
        }
    }
    Ok(source)
}
pub fn output(
    root: &Path,
    pixels: &mut Frame,
    source: Option<Vec<u8>>,
    space: &str,
    proof: &str,
    relative: bool,
    simulation: PrintOptions,
) -> Result<Option<Vec<u8>>> {
    let working = ColorProfile::new_srgb();
    if !proof.is_empty() && proof != "Off" {
        print(root, pixels, proof, relative, true, simulation)?;
    }
    let output = match space {
        "" | "Source" => source,
        name => Some(load(root, name)?),
    };
    if let Some(bytes) = &output {
        if space != "sRGB" {
            transform(pixels, &working, &rgb(bytes)?, intent(relative))?;
        }
    }
    Ok(output)
}

pub fn layers(root: &Path, pixels: &mut Frame, settings: &Adjust) -> Result<()> {
    let working = ColorProfile::new_srgb();
    let lab = ColorProfile::new_lab();
    if !settings.lch.is_empty() {
        convert(pixels, &working, &lab)?;
        for pixel in pixels.pixels_mut() {
            let a = pixel[1] as f64 - 32896.;
            let b = pixel[2] as f64 - 32896.;
            let chroma = a.hypot(b);
            if chroma < 2. {
                continue;
            }
            let hue = b.atan2(a);
            let index = (hue * 3. / std::f64::consts::PI).rem_euclid(6.);
            let left = index.floor() as usize % 6;
            let blend = |first: f64, next: f64| first + (next - first) * index.fract();
            let p = &settings.lch[left];
            let q = &settings.lch[(left + 1) % 6];
            let (sin, cos) = (hue + blend(p.h, q.h).clamp(-180., 180.).to_radians()).sin_cos();
            let updated = chroma * (1. + blend(p.c, q.c).clamp(-100., 100.) / 100.);
            pixel[0] =
                (pixel[0] as f64 + blend(p.m, q.m).clamp(-100., 100.) * 655.35).round() as u16;
            pixel[1] = (32896. + updated * cos).round() as u16;
            pixel[2] = (32896. + updated * sin).round() as u16;
        }
        convert(pixels, &lab, &working)?;
    }
    ensure!(settings.luts.len() <= 16, "Too many LUT layers");
    for layer in settings.luts.iter().filter(|l| !l.bypass) {
        ensure!(
            layer.path.to_ascii_lowercase().ends_with(".cube"),
            "Only 3D .cube LUTs are supported"
        );
        let file = relative(root, &layer.path)?;
        let data = bounded(&file, 24 << 20)?;
        let cube =
            nx_render::Cube::parse(std::str::from_utf8(&data)?).map_err(anyhow::Error::msg)?;
        let use_lab = matches!(layer.mode, LutMode::Lab);
        if use_lab {
            convert(pixels, &working, &lab)?;
        }
        for pixel in pixels.pixels_mut() {
            pixel.0 = cube.sample16(pixel.0);
        }
        if use_lab {
            convert(pixels, &lab, &working)?;
        }
    }
    Ok(())
}

/// Rendering intent applies to the printer conversion and the matching proof.
pub fn print(
    root: &Path,
    pixels: &mut Frame,
    profile: &str,
    relative: bool,
    proof: bool,
    simulation: PrintOptions,
) -> Result<Vec<u8>> {
    let data = load(root, profile)?;
    let _ = rgb(&data)?;
    #[cfg(not(target_os = "android"))]
    if profile != "sRGB"
        || simulation.paper_white
        || simulation.gamut_warning
        || simulation.black_point
    {
        printer_transform(pixels, &data, relative, proof, simulation)?;
    }
    #[cfg(target_os = "android")]
    {
        ensure!(
            !simulation.paper_white && !simulation.gamut_warning && !simulation.black_point,
            "Printer simulation requires the desktop color engine"
        );
        if profile != "sRGB" {
            let printer = rgb(&data)?;
            let working = ColorProfile::new_srgb();
            transform(pixels, &working, &printer, intent(relative))?;
            if proof {
                convert(pixels, &printer, &working)?;
            }
        }
    }
    Ok(data)
}

/// Use an independent context for the alarm palette. Proof options never
/// change printer output or another worker's color transform.
#[cfg(not(target_os = "android"))]
fn printer_transform(
    pixels: &mut Frame,
    data: &[u8],
    relative: bool,
    proof: bool,
    options: PrintOptions,
) -> Result<()> {
    use lcms2::{Flags, Intent, PixelFormat, Profile, ThreadContext, Transform};
    let mut context = ThreadContext::new();
    let mut alarm = context.alarm_codes();
    alarm[..3].copy_from_slice(&[65535, 0, 65535]);
    context.set_alarm_codes(alarm);
    let working = Profile::<ThreadContext>::new_srgb_context(&context);
    let printer = Profile::<ThreadContext>::new_icc_context(&context, data)?;
    let intent = if relative {
        Intent::RelativeColorimetric
    } else {
        Intent::Perceptual
    };
    let mut flags = Flags::default();
    if options.black_point {
        flags = flags | Flags::BLACKPOINT_COMPENSATION;
    }
    let format = PixelFormat::RGB_16;
    type RgbTransform = Transform<[u16; 3], [u16; 3], ThreadContext>;
    let pipeline = if proof {
        flags = flags | Flags::SOFT_PROOFING;
        if options.gamut_warning {
            flags = flags | Flags::GAMUT_CHECK;
        }
        let simulation = if options.paper_white {
            Intent::AbsoluteColorimetric
        } else {
            Intent::RelativeColorimetric
        };
        RgbTransform::new_proofing_context(
            &context, &working, format, &working, format, &printer, intent, simulation, flags,
        )?
    } else {
        RgbTransform::new_flags_context(
            &context, &working, format, &printer, format, intent, flags,
        )?
    };
    let (triples, rest) = pixels.as_mut().as_chunks_mut::<3>();
    ensure!(rest.is_empty(), "Invalid RGB16 frame");
    pipeline.transform_in_place(triples);
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
#[test]
fn paper_and_alarms_affect_only_the_simulation() -> Result<()> {
    use image::Rgb;
    // Transfer a calibrated RGB frame through both printer and proof links.
    let dir = tempfile::tempdir()?;
    let source = Frame::from_fn(256, 8, |x, y| {
        Rgb([x as u16 * 257, y as u16 * 8192, 65535 - x as u16 * 257])
    });
    for relative in [false, true] {
        let mut proof = source.clone();
        let settings = PrintOptions {
            paper_white: true,
            gamut_warning: true,
            black_point: true,
        };
        print(
            dir.path(),
            &mut proof,
            "Display P3",
            relative,
            true,
            settings,
        )?;
        let mut plain = source.clone();
        let mut with_warnings = source.clone();
        print(
            dir.path(),
            &mut plain,
            "Display P3",
            relative,
            false,
            PrintOptions {
                black_point: true,
                ..Default::default()
            },
        )?;
        print(
            dir.path(),
            &mut with_warnings,
            "Display P3",
            relative,
            false,
            settings,
        )?;
        assert_eq!(with_warnings, plain);
        assert_ne!(source, plain);
        assert_ne!(proof, plain);
    }
    Ok(())
}
