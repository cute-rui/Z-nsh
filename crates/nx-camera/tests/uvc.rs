//! Tiny in-memory UVC device responses. No connection to a user's hardware.
use anyhow::{bail, Result};
use image::codecs::jpeg::JpegEncoder;
use nx_camera::uvc::{Session, Stream};

fn descriptors(bulk: bool) -> Vec<u8> {
    let mut usb = vec![
        9, 2, 0, 0, 3, 2, 0, 128, 50, 9, 4, 1, 0, 0, 14, 1, 0, 0, 13, 36, 1, 0x10, 1, 13, 0, 0, 0,
        0, 0, 1, 2, 9, 4, 2, 0, 0, 14, 2, 0, 0, 13, 36, 1, 1, 0, 0, 0x83, 0, 1, 0, 0, 0, 0,
    ];
    if bulk {
        usb.extend([27, 36, 4, 2, 1]);
        usb.extend(b"YUY2\x00\x00\x10\x00\x80\x00\x00\xaa\x00\x38\x9b\x71");
        usb.extend([16, 1, 0, 0, 0, 0]);
    } else {
        usb.extend([11, 36, 6, 2, 2, 0, 1, 0, 0, 0, 0]);
    }
    for (index, w, h) in [(1, 16u16, 8u16), (2, 1920, 1080)] {
        usb.extend([30, 36, if bulk { 5 } else { 7 }, index, 0]);
        usb.extend(w.to_le_bytes());
        usb.extend(h.to_le_bytes());
        usb.extend([0; 12]);
        usb.extend(333_333u32.to_le_bytes());
        usb.push(1);
        usb.extend(333_333u32.to_le_bytes());
    }
    if bulk {
        usb.extend([7, 5, 0x83, 2, 0, 2, 0]);
    } else {
        for (alt, transactions) in [(1, 4), (2, 12), (3, 20)] {
            usb.extend([
                9,
                4,
                2,
                alt,
                1,
                14,
                2,
                0,
                0,
                7,
                5,
                0x83,
                1,
                0,
                transactions,
                1,
            ]);
        }
    }
    let size = usb.len() as u16;
    usb[2..4].copy_from_slice(&size.to_le_bytes());
    usb
}

fn negotiate(bulk: bool, edge: u32) -> Result<Session> {
    let stream = Stream::choose(&descriptors(bulk), 2, edge)?;
    assert_eq!(stream.interface, 2);
    let mut calls = vec![];
    let mut probe = vec![];
    let session = stream.negotiate(|kind, request, selector, data| {
        calls.push((kind, request, selector));
        match (request, selector) {
            (0x85, _) if !bulk => bail!("UVC 1.1 device without GET_LEN"),
            (0x85, _) => data.copy_from_slice(&26u16.to_le_bytes()),
            (1, 0x100) => {
                assert_eq!(data.len(), if bulk { 26 } else { 34 });
                assert_eq!(&data[..4], &[1, 0, 2, if edge == 1280 { 1 } else { 2 }]);
                probe = data.to_vec();
                probe[18..22].copy_from_slice(&65536u32.to_le_bytes());
                probe[22..26].copy_from_slice(&1280u32.to_le_bytes());
            }
            (0x81, _) => data.copy_from_slice(&probe),
            (1, 0x200) => assert_eq!(&*data, probe.as_slice()),
            _ => bail!("Unexpected request"),
        }
        Ok(data.len())
    })?;
    assert_eq!(
        calls,
        [
            (0xa1, 0x85, 0x100),
            (0x21, 1, 0x100),
            (0xa1, 0x81, 0x100),
            (0x21, 1, 0x200)
        ]
    );
    Ok(session)
}

#[test]
fn negotiate_iso_and_bulk_then_recover_after_packet_loss() -> Result<()> {
    let mut iso = negotiate(false, 1280)?;
    assert_eq!((iso.endpoint.alternate, iso.endpoint.packet), (2, 2048));
    let mut jpeg = vec![];
    JpegEncoder::new_with_quality(&mut jpeg, 92).encode(
        &[71; 16 * 8 * 3],
        16,
        8,
        image::ExtendedColorType::Rgb8,
    )?;
    let first = [&[2, 0][..], &jpeg[..13]].concat();
    let tail = [&[2, 2][..], &jpeg[13..]].concat();
    for failure in [&[2, 0x40][..], &[8, 0], &[2, 4], &[0, 0]] {
        assert!(iso.accept(&first).is_none());
        assert!(iso.accept(failure).is_none());
        assert!(iso.accept(&tail).is_none());
    }
    iso.accept(&first);
    iso.lost_packet();
    assert!(iso.accept(&tail).is_none());
    assert!(iso.accept(&first).is_none());
    let next = iso.accept(&tail).unwrap().into_frame()?;
    assert_eq!(next.jpeg, jpeg);
    assert!(next.area.is_none());
    let mut full = negotiate(false, 1920)?;
    assert!(full
        .accept(&[&[2, 2][..], &jpeg].concat())
        .unwrap()
        .into_frame()
        .is_err());
    let mut bulk = negotiate(true, 1280)?;
    assert!(!bulk.endpoint.isochronous);
    assert_eq!(bulk.endpoint.packet, 1280);
    let mut pixels = vec![2, 0];
    pixels.extend([16, 128, 235, 128].repeat(64));
    assert!(bulk.accept(&pixels).is_none());
    // A new FID can terminate the preceding frame if the EOF flag was absent.
    let frame = bulk.accept(&[2, 1]).unwrap().into_frame()?;
    let image = image::load_from_memory(&frame.jpeg)?.into_rgb8();
    assert_eq!(image.dimensions(), (16, 8));
    assert!(image[(0, 0)][0] < 20 && image[(1, 0)][0] > 230);
    Ok(())
}

#[test]
fn incompatible_or_truncated_devices_cannot_commit() -> Result<()> {
    let usb = descriptors(false);
    assert!(Stream::choose(&usb, 1, 1280).is_err());
    assert!(Stream::choose(&usb[..usb.len() - 1], 2, 1280).is_err());
    let stream = Stream::choose(&usb, 2, 1280)?;
    for (index, frame_size, payload) in [
        (9u8, 65536u32, 512u32),
        (1, 0, 512),
        (1, 65536, 3073),
        (1, 65536, 0),
    ] {
        let result = stream.negotiate(|_, request, selector, data| {
            assert_ne!(selector, 0x200);
            if request == 0x85 {
                data.copy_from_slice(&34u16.to_le_bytes())
            }
            if request == 0x81 {
                data[2..5].copy_from_slice(&[2, index, 1]);
                data[18..22].copy_from_slice(&frame_size.to_le_bytes());
                data[22..26].copy_from_slice(&payload.to_le_bytes());
            }
            Ok(data.len())
        });
        assert!(result.is_err());
    }
    Ok(())
}
