use nx_contract::{ColorProfile, Exposure, Nxa};
use nx_render::{
    apply_brightness_contrast_saturation, apply_brightness_contrast_saturation_highlights_shadows,
    apply_brightness_contrast_saturation_highlights_shadows_levels, export, grade_export,
    grade_preview, grade_preview_histogram, grade_preview_log2_histogram,
    grade_preview_log2_rgb_histogram, grade_preview_rgb_histogram, grade_thumbnail, lift_shadows,
    log2_histogram, luminance_histogram, passes_precision_gate, preview, pull_highlights, render,
    render_nxa, rgb_histogram, scale_contrast, scale_saturation, shift_brightness, shift_channel,
    stretch_levels, thumbnail, Channel, ChromaMatrix, Image, OutputSize, ProfileLut, ToneTable,
};

fn frame(width: u32, height: u32) -> OutputSize {
    OutputSize { width, height }
}

// IEC 61966-2-1 sRGB, 8-bit.
// Channel 118 is mid-gray, linear 0.1811642442.
// Exposure +1 doubles it to 0.3623284885, which encodes to 162.

#[test]
fn empty_pixels_count_as_256_zeros() {
    assert_eq!(luminance_histogram(&[]), [0; 256]);
}

#[test]
fn gray_118_increments_only_bin_118() {
    let mut bins = [0; 256];
    bins[118] = 1;
    assert_eq!(luminance_histogram(&[118, 118, 118]), bins);
}

#[test]
fn gray_pixel_lands_in_its_own_bin() {
    let mut bins = [0; 256];
    bins[0] = 1;
    bins[255] = 1;
    assert_eq!(luminance_histogram(&[0, 0, 0, 255, 255, 255]), bins);
}

#[test]
fn rec709_weights_place_pure_channels() {
    let mut red = [0; 256];
    red[53] = 1;
    assert_eq!(luminance_histogram(&[255, 0, 0]), red);
    let mut green = [0; 256];
    green[182] = 1;
    assert_eq!(luminance_histogram(&[0, 255, 0]), green);
    let mut blue = [0; 256];
    blue[18] = 1;
    assert_eq!(luminance_histogram(&[0, 0, 255]), blue);
}

#[test]
fn luminance_truncates_the_integer_division() {
    let mut bins = [0; 256];
    bins[118] = 1;
    assert_eq!(luminance_histogram(&[118, 118, 129]), bins);
}

#[test]
fn two_gray_118_pixels_count_two() {
    let mut bins = [0; 256];
    bins[118] = 2;
    assert_eq!(luminance_histogram(&[118, 118, 118, 118, 118, 118]), bins);
}

#[test]
fn histogram_counts_the_preview_pixels() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    let mut bins = [0; 256];
    bins[118] = 1;
    assert_eq!(luminance_histogram(&bytes), bins);
}

#[test]
fn pure_red_counts_red_bin_255_and_green_and_blue_bin_0() {
    let mut red = [0; 256];
    red[255] = 1;
    let mut zero = [0; 256];
    zero[0] = 1;
    assert_eq!(rgb_histogram(&[255, 0, 0]), (red, zero, zero));
}

#[test]
fn black_counts_bin_0_on_every_channel() {
    let mut bins = [0; 256];
    bins[0] = 1;
    assert_eq!(rgb_histogram(&[0, 0, 0]), (bins, bins, bins));
}

#[test]
fn each_channel_increments_its_own_bin() {
    let mut red = [0; 256];
    red[10] = 1;
    let mut green = [0; 256];
    green[20] = 1;
    let mut blue = [0; 256];
    blue[30] = 1;
    assert_eq!(rgb_histogram(&[10, 20, 30]), (red, green, blue));
}

#[test]
fn empty_pixels_count_as_three_rgb_zero_arrays() {
    assert_eq!(rgb_histogram(&[]), ([0; 256], [0; 256], [0; 256]));
}

#[test]
fn gray_118_increments_bin_118_on_every_channel_and_luminance() {
    let mut bins = [0; 256];
    bins[118] = 1;
    assert_eq!(rgb_histogram(&[118, 118, 118]), (bins, bins, bins));
    assert_eq!(luminance_histogram(&[118, 118, 118]), bins);
}

#[test]
fn log2_histogram_keeps_zero_and_one_and_maps_three_to_two() {
    let mut counts = [0u32; 256];
    counts[1] = 1;
    counts[3] = 3;
    let mut expected = [0u32; 256];
    expected[1] = 1;
    expected[3] = 2;
    assert_eq!(log2_histogram(counts), expected);
}

#[test]
fn log2_histogram_maps_floor_log2_of_count_plus_one() {
    let mut counts = [0u32; 256];
    counts[2] = 2;
    counts[4] = 4;
    counts[7] = 7;
    counts[8] = 8;
    counts[15] = 15;
    counts[255] = u32::MAX;
    let mut expected = [0u32; 256];
    expected[2] = 1;
    expected[4] = 2;
    expected[7] = 3;
    expected[8] = 3;
    expected[15] = 4;
    expected[255] = 32;
    assert_eq!(log2_histogram(counts), expected);
}

#[test]
fn two_gray_pixels_scale_to_one_in_the_same_bin() {
    let linear = luminance_histogram(&[118, 118, 118, 118, 118, 118]);
    let mut expected_linear = [0u32; 256];
    expected_linear[118] = 2;
    assert_eq!(linear, expected_linear);
    let mut expected = [0u32; 256];
    expected[118] = 1;
    assert_eq!(log2_histogram(linear), expected);
}

#[test]
fn shift_red_by_ten_leaves_green_and_blue() {
    assert_eq!(
        shift_channel([118, 118, 118], Channel::Red, 10),
        [128, 118, 118]
    );
}

#[test]
fn shift_red_by_200_clamps_to_255() {
    assert_eq!(
        shift_channel([118, 118, 118], Channel::Red, 200),
        [255, 118, 118]
    );
}

#[test]
fn shift_red_by_minus_200_clamps_to_zero() {
    assert_eq!(
        shift_channel([118, 118, 118], Channel::Red, -200),
        [0, 118, 118]
    );
}

#[test]
fn shift_green_by_ten_leaves_red_and_blue() {
    assert_eq!(
        shift_channel([118, 118, 118], Channel::Green, 10),
        [118, 128, 118]
    );
}

#[test]
fn shift_blue_by_ten_leaves_red_and_green() {
    assert_eq!(
        shift_channel([118, 118, 118], Channel::Blue, 10),
        [118, 118, 128]
    );
}

#[test]
fn shift_brightness_by_ten_raises_every_channel() {
    assert_eq!(shift_brightness([118, 118, 118], 10), [128, 128, 128]);
}

#[test]
fn shift_brightness_by_200_clamps_every_channel_to_255() {
    assert_eq!(shift_brightness([118, 118, 118], 200), [255, 255, 255]);
}

#[test]
fn shift_brightness_by_minus_200_clamps_every_channel_to_zero() {
    assert_eq!(shift_brightness([118, 118, 118], -200), [0, 0, 0]);
}

#[test]
fn shift_brightness_adds_the_offset_on_each_channel() {
    assert_eq!(shift_brightness([10, 118, 200], 10), [20, 128, 210]);
    assert_eq!(shift_brightness([200, 118, 10], 200), [255, 255, 210]);
    assert_eq!(shift_brightness([50, 118, 250], -200), [0, 0, 50]);
}

#[test]
fn shift_brightness_clamps_the_extreme_offsets() {
    assert_eq!(shift_brightness([1, 118, 255], i32::MAX), [255, 255, 255]);
    assert_eq!(shift_brightness([1, 118, 255], i32::MIN), [0, 0, 0]);
}

#[test]
fn contrast_1000_leaves_the_pixel_unchanged() {
    assert_eq!(scale_contrast([200, 118, 0], 1000), Some([200, 118, 0]));
}

#[test]
fn contrast_2000_clamps_to_255_and_zero_and_keeps_118() {
    assert_eq!(scale_contrast([200, 118, 0], 2000), Some([255, 118, 0]));
}

#[test]
fn contrast_500_halves_the_distance_from_118() {
    assert_eq!(scale_contrast([200, 118, 0], 500), Some([159, 118, 59]));
}

#[test]
fn mid_gray_stays_118_at_0_500_1000_and_2000() {
    for thousandths in [0, 500, 1000, 2000] {
        assert_eq!(
            scale_contrast([118, 118, 118], thousandths),
            Some([118, 118, 118])
        );
    }
}

#[test]
fn negative_contrast_returns_no_pixel() {
    assert_eq!(scale_contrast([200, 118, 0], -1), None);
}

#[test]
fn contrast_10_truncates_small_distances_to_118() {
    assert_eq!(scale_contrast([200, 118, 100], 10), Some([118, 118, 118]));
}

#[test]
fn saturation_1000_leaves_the_pixel_unchanged() {
    assert_eq!(scale_saturation([200, 118, 0], 1000), Some([200, 118, 0]));
}

#[test]
fn saturation_zero_turns_pure_red_into_53() {
    assert_eq!(scale_saturation([255, 0, 0], 0), Some([53, 53, 53]));
}

#[test]
fn saturation_zero_turns_pure_green_into_182() {
    assert_eq!(scale_saturation([0, 255, 0], 0), Some([182, 182, 182]));
}

#[test]
fn saturation_zero_turns_pure_blue_into_18() {
    assert_eq!(scale_saturation([0, 0, 255], 0), Some([18, 18, 18]));
}

#[test]
fn saturation_zero_truncates_weighted_luminance() {
    assert_eq!(scale_saturation([118, 118, 129], 0), Some([118, 118, 118]));
}

#[test]
fn saturation_500_truncates_toward_zero() {
    assert_eq!(scale_saturation([255, 0, 0], 500), Some([154, 27, 27]));
}

#[test]
fn saturation_10_truncates_small_distances_to_luminance() {
    assert_eq!(scale_saturation([200, 118, 100], 10), Some([133, 133, 133]));
}

#[test]
fn saturation_2000_clamps_channels_into_the_byte() {
    assert_eq!(scale_saturation([200, 10, 10], 2000), Some([255, 0, 0]));
}

#[test]
fn gray_stays_itself_at_0_500_1000_and_2000() {
    for thousandths in [0, 500, 1000, 2000] {
        assert_eq!(
            scale_saturation([118, 118, 118], thousandths),
            Some([118, 118, 118])
        );
    }
}

#[test]
fn negative_saturation_returns_no_pixel() {
    assert_eq!(scale_saturation([255, 0, 0], -1), None);
}

#[test]
fn brightness_contrast_saturation_lifts_mid_gray_to_128() {
    assert_eq!(
        apply_brightness_contrast_saturation([118, 118, 118], 10, 1000, 1000),
        Some([128, 128, 128])
    );
}

#[test]
fn brightness_contrast_saturation_turns_pure_red_into_53() {
    assert_eq!(
        apply_brightness_contrast_saturation([255, 0, 0], 0, 1000, 0),
        Some([53, 53, 53])
    );
}

#[test]
fn brightness_then_contrast_then_saturation_reaches_152() {
    assert_eq!(
        apply_brightness_contrast_saturation([200, 118, 0], 10, 2000, 0),
        Some([152, 152, 152])
    );
}

#[test]
fn negative_contrast_or_saturation_returns_no_pixel() {
    assert_eq!(
        apply_brightness_contrast_saturation([255, 0, 0], 10, -1, 1000),
        None
    );
    assert_eq!(
        apply_brightness_contrast_saturation([255, 0, 0], 10, 1000, -1),
        None
    );
}

#[test]
fn highlights_zero_leaves_the_pixel_unchanged() {
    assert_eq!(pull_highlights([255, 201, 0], 0), Some([255, 201, 0]));
}

#[test]
fn highlights_keep_channels_at_or_below_200() {
    assert_eq!(pull_highlights([200, 199, 0], 1000), Some([200, 199, 0]));
}

#[test]
fn highlights_1000_turns_255_into_200() {
    assert_eq!(
        pull_highlights([255, 201, 200], 1000),
        Some([200, 200, 200])
    );
}

#[test]
fn highlights_500_turns_255_into_228() {
    assert_eq!(pull_highlights([255, 200, 0], 500), Some([228, 200, 0]));
}

#[test]
fn highlights_500_truncates_toward_zero() {
    assert_eq!(pull_highlights([254, 201, 200], 500), Some([227, 201, 200]));
}

#[test]
fn highlights_5000_clamps_255_to_zero() {
    assert_eq!(pull_highlights([255, 201, 200], 5000), Some([0, 196, 200]));
}

#[test]
fn negative_highlights_returns_no_pixel() {
    assert_eq!(pull_highlights([255, 200, 0], -1), None);
}

#[test]
fn shadows_zero_leaves_the_pixel_unchanged() {
    assert_eq!(lift_shadows([0, 54, 200], 0), Some([0, 54, 200]));
}

#[test]
fn shadows_keep_channels_at_or_above_55() {
    assert_eq!(lift_shadows([55, 56, 255], 1000), Some([55, 56, 255]));
}

#[test]
fn shadows_1000_turns_0_into_55() {
    assert_eq!(lift_shadows([0, 54, 200], 1000), Some([55, 55, 200]));
}

#[test]
fn shadows_500_turns_0_into_27() {
    assert_eq!(lift_shadows([0, 55, 200], 500), Some([27, 55, 200]));
}

#[test]
fn shadows_500_truncates_toward_zero() {
    assert_eq!(lift_shadows([2, 54, 55], 500), Some([28, 54, 55]));
}

#[test]
fn shadows_5000_clamps_0_to_255() {
    assert_eq!(lift_shadows([0, 54, 55], 5000), Some([255, 59, 55]));
}

#[test]
fn negative_shadows_returns_no_pixel() {
    assert_eq!(lift_shadows([0, 54, 255], -1), None);
}

#[test]
fn grade_highlights_1000_turns_255_118_0_into_200_118_0() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows(
            [255, 118, 0],
            0,
            1000,
            1000,
            1000,
            0
        ),
        Some([200, 118, 0])
    );
}

#[test]
fn grade_shadows_1000_turns_0_118_118_into_55_118_118() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows(
            [0, 118, 118],
            0,
            1000,
            1000,
            0,
            1000
        ),
        Some([55, 118, 118])
    );
}

#[test]
fn negative_highlight_or_shadow_amount_returns_no_pixel() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows(
            [255, 118, 0],
            0,
            1000,
            1000,
            -1,
            0
        ),
        None
    );
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows(
            [0, 118, 118],
            0,
            1000,
            1000,
            0,
            -1
        ),
        None
    );
}

#[test]
fn levels_black_0_white_255_leave_the_pixel_unchanged() {
    assert_eq!(stretch_levels([0, 118, 255], 0, 255), Some([0, 118, 255]));
    assert_eq!(stretch_levels([10, 118, 200], 0, 255), Some([10, 118, 200]));
}

#[test]
fn levels_black_10_white_255_turn_10_into_0_and_118_into_112() {
    assert_eq!(stretch_levels([10, 118, 255], 10, 255), Some([0, 112, 255]));
}

#[test]
fn levels_map_outside_black_and_white_to_the_ends() {
    assert_eq!(stretch_levels([0, 9, 10], 10, 255), Some([0, 0, 0]));
    assert_eq!(
        stretch_levels([200, 201, 255], 10, 200),
        Some([255, 255, 255])
    );
}

#[test]
fn levels_truncate_the_stretch() {
    assert_eq!(stretch_levels([1, 0, 2], 0, 2), Some([127, 0, 255]));
    assert_eq!(stretch_levels([11, 118, 199], 10, 200), Some([1, 144, 253]));
}

#[test]
fn white_at_or_below_black_returns_no_pixel() {
    assert_eq!(stretch_levels([118, 118, 118], 10, 10), None);
    assert_eq!(stretch_levels([0, 118, 255], 255, 0), None);
}

#[test]
fn grade_levels_black_10_white_255_turns_118_into_112() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows_levels(
            [118, 118, 118],
            0,
            1000,
            1000,
            0,
            0,
            10,
            255
        ),
        Some([112, 112, 112])
    );
}

#[test]
fn grade_highlights_1000_then_levels_turns_255_118_0_into_200_118_0() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows_levels(
            [255, 118, 0],
            0,
            1000,
            1000,
            1000,
            0,
            0,
            255
        ),
        Some([200, 118, 0])
    );
}

#[test]
fn grade_levels_white_at_or_below_black_returns_no_pixel() {
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows_levels(
            [118, 118, 118],
            0,
            1000,
            1000,
            0,
            0,
            10,
            10
        ),
        None
    );
    assert_eq!(
        apply_brightness_contrast_saturation_highlights_shadows_levels(
            [0, 118, 255],
            0,
            1000,
            1000,
            0,
            0,
            255,
            0
        ),
        None
    );
}

#[test]
fn exposure_zero_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn exposure_plus_one_doubles_linear_before_encode() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn grade_preview_identity_keeps_exposed_mid_gray_at_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let bytes = grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(bytes, preview(&image, exposure, size));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn grade_preview_brightness_plus_ten_lifts_exposed_mid_gray_to_172() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let bytes = grade_preview(
        &image,
        Exposure::new(1.0).unwrap(),
        frame(1, 1),
        10,
        1000,
        1000,
        0,
        0,
        0,
        255,
    );
    assert_eq!(bytes, [172, 172, 172]);
}

#[test]
fn grade_preview_white_at_or_below_black_returns_no_bytes() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10).is_empty());
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0).is_empty());
}

#[test]
fn grade_export_identity_matches_graded_preview_at_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let exported = grade_export(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    let previewed = grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(exported, previewed);
    assert_eq!(exported, preview(&image, exposure, size));
    assert_eq!(exported, [162, 162, 162]);
}

#[test]
fn grade_export_brightness_plus_ten_matches_graded_preview_at_172() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let exported = grade_export(&image, exposure, size, 10, 1000, 1000, 0, 0, 0, 255);
    let previewed = grade_preview(&image, exposure, size, 10, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(exported, previewed);
    assert_eq!(exported, [172, 172, 172]);
}

#[test]
fn grade_export_white_at_or_below_black_returns_no_bytes() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert!(grade_export(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10).is_empty());
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10).is_empty());
    assert!(grade_export(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0).is_empty());
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0).is_empty());
}

#[test]
fn grade_thumbnail_identity_matches_graded_preview_at_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let thumb = grade_thumbnail(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    let previewed = grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(thumb, previewed);
    assert_eq!(thumb, preview(&image, exposure, size));
    assert_eq!(thumb, [162, 162, 162]);
}

#[test]
fn grade_thumbnail_brightness_plus_ten_matches_graded_preview_at_172() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let thumb = grade_thumbnail(&image, exposure, size, 10, 1000, 1000, 0, 0, 0, 255);
    let previewed = grade_preview(&image, exposure, size, 10, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(thumb, previewed);
    assert_eq!(thumb, [172, 172, 172]);
}

#[test]
fn grade_thumbnail_white_at_or_below_black_returns_no_bytes() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert!(grade_thumbnail(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10).is_empty());
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10).is_empty());
    assert!(grade_thumbnail(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0).is_empty());
    assert!(grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0).is_empty());
}

#[test]
fn grade_preview_histogram_identity_counts_one_in_bin_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[162] = 1;
    assert_eq!(
        grade_preview_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_white_162_maps_graded_162_to_255_and_black_162_maps_it_to_0() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255),
        [162, 162, 162]
    );

    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 162),
        [255, 255, 255]
    );
    let mut white = [0; 256];
    white[255] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 162),
        white
    );

    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 162, 255),
        [0, 0, 0]
    );
    let mut black = [0; 256];
    black[0] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 162, 255),
        black
    );
}

#[test]
fn grade_preview_black_100_white_200_maps_graded_162_to_158() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 100, 200),
        [158, 158, 158]
    );
    let mut bins = [0; 256];
    bins[158] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 100, 200),
        bins
    );
}

#[test]
fn grade_preview_black_200_clamps_graded_162_to_0_and_white_100_clamps_it_to_255() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255),
        [162, 162, 162]
    );

    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 200, 255),
        [0, 0, 0]
    );
    let mut below = [0; 256];
    below[0] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 200, 255),
        below
    );

    assert_eq!(
        grade_preview(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 100),
        [255, 255, 255]
    );
    let mut above = [0; 256];
    above[255] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 100),
        above
    );
}

#[test]
fn grade_preview_histogram_zero_contrast_counts_one_in_bin_118() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let mut bins = [0; 256];
    bins[118] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 0, 1000, 0, 0, 0, 255),
        bins
    );
    let color = Image::new(1, 1, vec![200, 40, 40]).unwrap();
    assert_eq!(
        grade_preview_rgb_histogram(&color, exposure, size, 0, 0, 1000, 0, 0, 0, 255),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_histogram_double_contrast_counts_one_in_bin_206() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let mut bins = [0; 256];
    bins[206] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 2000, 1000, 0, 0, 0, 255),
        bins
    );
}

#[test]
fn grade_preview_histogram_highlights_1000_pulls_to_200_and_keeps_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let mut pulled = [0; 256];
    pulled[200] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 2000, 1000, 1000, 0, 0, 255),
        pulled
    );
    let mut held = [0; 256];
    held[162] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 1000, 0, 0, 255),
        held
    );
}

#[test]
fn grade_preview_histogram_shadows_1000_lifts_to_55_and_keeps_118() {
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut held = [0; 256];
    held[118] = 1;
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 0, 1000, 0, 1000, 0, 255),
        held
    );

    let source = [0_u8, 0, 0];
    println!("source pixel {}, {}, {}", source[0], source[1], source[2]);
    let dark = Image::new(1, 1, source.to_vec()).unwrap();
    assert_eq!(
        grade_preview(&dark, exposure, size, 0, 1000, 1000, 0, 0, 0, 255),
        [0, 0, 0]
    );
    assert_eq!(
        grade_preview(&dark, exposure, size, 0, 1000, 1000, 0, 1000, 0, 255),
        [55, 55, 55]
    );
    let mut lifted = [0; 256];
    lifted[55] = 1;
    assert_eq!(
        grade_preview_histogram(&dark, exposure, size, 0, 1000, 1000, 0, 1000, 0, 255),
        lifted
    );
}

#[test]
fn grade_preview_histogram_shadows_500_lifts_graded_black_to_27() {
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let dark = Image::new(1, 1, vec![0, 0, 0]).unwrap();
    assert_eq!(
        grade_preview(&dark, exposure, size, 0, 1000, 1000, 0, 0, 0, 255),
        [0, 0, 0]
    );
    assert_eq!(
        grade_preview(&dark, exposure, size, 0, 1000, 1000, 0, 500, 0, 255),
        [27, 27, 27]
    );
    let mut halfway = [0; 256];
    halfway[27] = 1;
    assert_eq!(
        grade_preview_histogram(&dark, exposure, size, 0, 1000, 1000, 0, 500, 0, 255),
        halfway
    );
    let mut lifted = [0; 256];
    lifted[55] = 1;
    assert_eq!(
        grade_preview_histogram(&dark, exposure, size, 0, 1000, 1000, 0, 1000, 0, 255),
        lifted
    );
    let mut unlifted = [0; 256];
    unlifted[0] = 1;
    assert_eq!(
        grade_preview_histogram(&dark, exposure, size, 0, 1000, 1000, 0, 0, 0, 255),
        unlifted
    );
}

#[test]
fn grade_preview_histogram_brightness_plus_ten_counts_one_in_bin_172() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[172] = 1;
    assert_eq!(
        grade_preview_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            10,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_histogram_white_at_or_below_black_is_256_zeros() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10),
        [0; 256]
    );
    assert_eq!(
        grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0),
        [0; 256]
    );
}

#[test]
fn grade_preview_rgb_histogram_identity_counts_one_in_bin_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[162] = 1;
    assert_eq!(
        grade_preview_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_rgb_histogram_brightness_plus_ten_counts_one_in_bin_172() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[172] = 1;
    assert_eq!(
        grade_preview_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            10,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_rgb_histogram_white_at_or_below_black_is_three_zero_arrays() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let zeros = ([0; 256], [0; 256], [0; 256]);
    assert_eq!(
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10),
        zeros
    );
    assert_eq!(
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0),
        zeros
    );
}

#[test]
fn grade_preview_rgb_histogram_zero_saturation_collapses_color_onto_one_gray() {
    let image = Image::new(1, 1, vec![200, 40, 40]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let (red, green, blue) =
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    assert!(red != green || green != blue);
    let (red, green, blue) =
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 0, 0, 0, 0, 255);
    assert_eq!(red, green);
    assert_eq!(green, blue);
    assert_eq!(red.iter().sum::<u32>(), 1);
    let zeros = ([0; 256], [0; 256], [0; 256]);
    assert_eq!(
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10),
        zeros
    );
    assert_eq!(
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0),
        zeros
    );
}

#[test]
fn grade_preview_histogram_saturation_leaves_luminance_and_moves_rgb() {
    let image = Image::new(1, 1, vec![200, 40, 40]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let at_zero = grade_preview_histogram(&image, exposure, size, 0, 1000, 0, 0, 0, 0, 255);
    let at_1000 = grade_preview_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255);
    assert_eq!(at_zero, at_1000);
    assert_eq!(at_zero.iter().sum::<u32>(), 1);
    assert!(
        grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 0, 0, 0, 0, 255)
            != grade_preview_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 0, 255)
    );
}

#[test]
fn grade_preview_log2_histogram_identity_puts_two_in_bin_162() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[162] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_brightness_plus_ten_puts_two_in_bin_172() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[172] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            10,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_at_or_below_black_is_256_zeros() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(3, 1);
    assert_eq!(
        grade_preview_log2_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10),
        [0; 256]
    );
    assert_eq!(
        grade_preview_log2_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0),
        [0; 256]
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_puts_one_in_bin_255() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 1;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_puts_two_in_bin_255() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_four_pixels_puts_two_in_bin_255() {
    let image = Image::new(4, 1, vec![118; 12]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_seven_pixels_puts_three_in_bin_255() {
    let image = Image::new(7, 1, vec![118; 21]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 3;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(7, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_eight_pixels_puts_three_in_bin_255() {
    let image = Image::new(8, 1, vec![118; 24]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 3;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_fifteen_pixels_puts_four_in_bin_255() {
    let image = Image::new(15, 1, vec![118; 45]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 4;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(15, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_white_100_sixteen_pixels_puts_four_in_bin_255() {
    let image = Image::new(16, 1, vec![118; 48]).unwrap();
    let mut bins = [0; 256];
    bins[255] = 4;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            100,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_puts_one_in_bin_0() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 1;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_puts_two_in_bin_0() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_four_pixels_puts_two_in_bin_0() {
    let image = Image::new(4, 1, vec![118; 12]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 2;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_seven_pixels_puts_three_in_bin_0() {
    let image = Image::new(7, 1, vec![118; 21]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 3;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(7, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_eight_pixels_puts_three_in_bin_0() {
    let image = Image::new(8, 1, vec![118; 24]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 3;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_fifteen_pixels_puts_four_in_bin_0() {
    let image = Image::new(15, 1, vec![118; 45]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 4;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(15, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_sixteen_pixels_puts_four_in_bin_0() {
    let image = Image::new(16, 1, vec![118; 48]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 4;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_thirty_one_pixels_puts_five_in_bin_0() {
    let image = Image::new(31, 1, vec![118; 93]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 5;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(31, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_histogram_black_200_thirty_two_pixels_puts_five_in_bin_0() {
    let image = Image::new(32, 1, vec![118; 96]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 5;
    assert_eq!(
        grade_preview_log2_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(32, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        bins
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_identity_puts_two_in_bin_162() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[162] = 2;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            0,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_brightness_plus_ten_puts_two_in_bin_172() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[172] = 2;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            10,
            1000,
            1000,
            0,
            0,
            0,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_white_at_or_below_black_is_three_zero_arrays() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(3, 1);
    let zeros = ([0; 256], [0; 256], [0; 256]);
    assert_eq!(
        grade_preview_log2_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 10, 10),
        zeros
    );
    assert_eq!(
        grade_preview_log2_rgb_histogram(&image, exposure, size, 0, 1000, 1000, 0, 0, 255, 0),
        zeros
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_puts_one_in_bin_0() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 1;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_puts_two_in_bin_0() {
    let image = Image::new(3, 1, vec![118; 9]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 2;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(3, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_four_pixels_puts_two_in_bin_0() {
    let image = Image::new(4, 1, vec![118; 12]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 2;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_seven_pixels_puts_three_in_bin_0() {
    let image = Image::new(7, 1, vec![118; 21]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 3;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(7, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_eight_pixels_puts_three_in_bin_0() {
    let image = Image::new(8, 1, vec![118; 24]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 3;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_nine_pixels_puts_three_in_bin_0() {
    let image = Image::new(9, 1, vec![118; 27]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 3;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(9, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_fifteen_pixels_puts_four_in_bin_0() {
    let image = Image::new(15, 1, vec![118; 45]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 4;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(15, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixteen_pixels_puts_four_in_bin_0() {
    let image = Image::new(16, 1, vec![118; 48]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 4;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_one_pixels_puts_five_in_bin_0() {
    let image = Image::new(31, 1, vec![118; 93]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 5;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(31, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_two_pixels_puts_five_in_bin_0() {
    let image = Image::new(32, 1, vec![118; 96]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 5;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(32, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_three_pixels_puts_six_in_bin_0() {
    let image = Image::new(63, 1, vec![118; 189]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 6;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(63, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_four_pixels_puts_six_in_bin_0() {
    let image = Image::new(64, 1, vec![118; 192]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 6;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(64, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_hundred_twenty_seven_pixels_puts_seven_in_bin_0()
{
    let image = Image::new(127, 1, vec![118; 381]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 7;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(127, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_hundred_twenty_eight_pixels_puts_seven_in_bin_0()
{
    let image = Image::new(128, 1, vec![118; 384]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 7;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(128, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_hundred_fifty_five_pixels_puts_eight_in_bin_0() {
    let image = Image::new(255, 1, vec![118; 765]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 8;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(255, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_hundred_fifty_six_pixels_puts_eight_in_bin_0() {
    let image = Image::new(256, 1, vec![118; 768]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 8;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(256, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_five_hundred_eleven_pixels_puts_nine_in_bin_0() {
    let image = Image::new(511, 1, vec![118; 1533]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 9;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(511, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_five_hundred_twelve_pixels_puts_nine_in_bin_0() {
    let image = Image::new(512, 1, vec![118; 1536]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 9;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(512, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_thousand_twenty_three_pixels_puts_ten_in_bin_0() {
    let image = Image::new(1023, 1, vec![118; 3069]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 10;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1023, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_thousand_twenty_four_pixels_puts_ten_in_bin_0() {
    let image = Image::new(1024, 1, vec![118; 3072]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 10;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1024, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_thousand_forty_seven_pixels_puts_eleven_in_bin_0()
{
    let image = Image::new(2047, 1, vec![118; 6141]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 11;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(2047, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_thousand_forty_eight_pixels_puts_eleven_in_bin_0()
{
    let image = Image::new(2048, 1, vec![118; 6144]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 11;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(2048, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_four_thousand_ninety_five_pixels_puts_twelve_in_bin_0(
) {
    let image = Image::new(4095, 1, vec![118; 12285]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 12;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4095, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_four_thousand_ninety_six_pixels_puts_twelve_in_bin_0()
{
    let image = Image::new(4096, 1, vec![118; 12288]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 12;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4096, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_eight_thousand_one_hundred_ninety_one_pixels_puts_thirteen_in_bin_0(
) {
    let image = Image::new(8191, 1, vec![118; 24573]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 13;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8191, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_eight_thousand_one_hundred_ninety_two_pixels_puts_thirteen_in_bin_0(
) {
    let image = Image::new(8192, 1, vec![118; 24576]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 13;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8192, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixteen_thousand_three_hundred_eighty_three_pixels_puts_fourteen_in_bin_0(
) {
    let image = Image::new(16383, 1, vec![118; 49149]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 14;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16383, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixteen_thousand_three_hundred_eighty_four_pixels_puts_fourteen_in_bin_0(
) {
    let image = Image::new(16384, 1, vec![118; 49152]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 14;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16384, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_two_thousand_seven_hundred_sixty_seven_pixels_puts_fifteen_in_bin_0(
) {
    let image = Image::new(32767, 1, vec![118; 98301]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 15;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(32767, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_two_thousand_seven_hundred_sixty_eight_pixels_puts_fifteen_in_bin_0(
) {
    let image = Image::new(32768, 1, vec![118; 98304]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 15;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(32768, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_five_thousand_five_hundred_thirty_five_pixels_puts_sixteen_in_bin_0(
) {
    let image = Image::new(65535, 1, vec![118; 196605]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 16;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(65535, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_five_thousand_five_hundred_thirty_six_pixels_puts_sixteen_in_bin_0(
) {
    let image = Image::new(65536, 1, vec![118; 196608]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 16;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(65536, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_hundred_thirty_one_thousand_seventy_one_pixels_puts_seventeen_in_bin_0(
) {
    let image = Image::new(131071, 1, vec![118; 393213]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 17;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(131071, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_hundred_thirty_one_thousand_seventy_two_pixels_puts_seventeen_in_bin_0(
) {
    let image = Image::new(131072, 1, vec![118; 393216]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 17;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(131072, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_hundred_sixty_two_thousand_one_hundred_forty_three_pixels_puts_eighteen_in_bin_0(
) {
    let image = Image::new(262143, 1, vec![118; 786429]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 18;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(262143, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_hundred_sixty_two_thousand_one_hundred_forty_four_pixels_puts_eighteen_in_bin_0(
) {
    let image = Image::new(262144, 1, vec![118; 786432]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 18;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(262144, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_five_hundred_twenty_four_thousand_two_hundred_eighty_seven_pixels_puts_nineteen_in_bin_0(
) {
    let image = Image::new(524287, 1, vec![118; 1572861]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 19;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(524287, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_five_hundred_twenty_four_thousand_two_hundred_eighty_eight_pixels_puts_nineteen_in_bin_0(
) {
    let image = Image::new(524288, 1, vec![118; 1572864]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 19;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(524288, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_million_forty_eight_thousand_five_hundred_seventy_five_pixels_puts_twenty_in_bin_0(
) {
    let image = Image::new(1048575, 1, vec![118; 3145725]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 20;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1048575, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_one_million_forty_eight_thousand_five_hundred_seventy_six_pixels_puts_twenty_in_bin_0(
) {
    let image = Image::new(1048576, 1, vec![118; 3145728]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 20;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(1048576, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_million_ninety_seven_thousand_one_hundred_fifty_one_pixels_puts_twenty_one_in_bin_0(
) {
    let image = Image::new(2097151, 1, vec![118; 6291453]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 21;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(2097151, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_two_million_ninety_seven_thousand_one_hundred_fifty_two_pixels_puts_twenty_one_in_bin_0(
) {
    let image = Image::new(2097152, 1, vec![118; 6291456]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 21;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(2097152, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_four_million_one_hundred_ninety_four_thousand_three_hundred_three_pixels_puts_twenty_two_in_bin_0(
) {
    let image = Image::new(4194303, 1, vec![118; 12582909]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 22;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4194303, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_four_million_one_hundred_ninety_four_thousand_three_hundred_four_pixels_puts_twenty_two_in_bin_0(
) {
    let image = Image::new(4194304, 1, vec![118; 12582912]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 22;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(4194304, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_eight_million_three_hundred_eighty_eight_thousand_six_hundred_seven_pixels_puts_twenty_three_in_bin_0(
) {
    let image = Image::new(8388607, 1, vec![118; 25165821]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 23;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8388607, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_eight_million_three_hundred_eighty_eight_thousand_six_hundred_eight_pixels_puts_twenty_three_in_bin_0(
) {
    let image = Image::new(8388608, 1, vec![118; 25165824]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 23;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(8388608, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixteen_million_seven_hundred_seventy_seven_thousand_two_hundred_fifteen_pixels_puts_twenty_four_in_bin_0(
) {
    let image = Image::new(16777215, 1, vec![118; 50331645]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 24;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16777215, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixteen_million_seven_hundred_seventy_seven_thousand_two_hundred_sixteen_pixels_puts_twenty_four_in_bin_0(
) {
    let image = Image::new(16777216, 1, vec![118; 50331648]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 24;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(16777216, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_three_million_five_hundred_fifty_four_thousand_four_hundred_thirty_one_pixels_puts_twenty_five_in_bin_0(
) {
    let image = Image::new(33554431, 1, vec![118; 100663293]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 25;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(33554431, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_thirty_three_million_five_hundred_fifty_four_thousand_four_hundred_thirty_two_pixels_puts_twenty_five_in_bin_0(
) {
    let image = Image::new(33554432, 1, vec![118; 100663296]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 25;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(33554432, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_seven_million_one_hundred_eight_thousand_eight_hundred_sixty_three_pixels_puts_twenty_six_in_bin_0(
) {
    let image = Image::new(67108863, 1, vec![118; 201326589]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 26;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(67108863, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn grade_preview_log2_rgb_histogram_black_200_sixty_seven_million_one_hundred_eight_thousand_eight_hundred_sixty_four_pixels_puts_twenty_six_in_bin_0(
) {
    let image = Image::new(67108864, 1, vec![118; 201326592]).unwrap();
    let mut bins = [0; 256];
    bins[0] = 26;
    assert_eq!(
        grade_preview_log2_rgb_histogram(
            &image,
            Exposure::new(1.0).unwrap(),
            frame(67108864, 1),
            0,
            1000,
            1000,
            0,
            0,
            200,
            255,
        ),
        (bins, bins, bins)
    );
}

#[test]
fn nxa_exposure_plus_one_previews_mid_gray_at_162() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn nxa_exposure_zero_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":0}}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn nxa_without_exposure_keeps_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade"}"#).unwrap();
    let bytes = render_nxa(&image, &nxa, frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn identity_matrix_keeps_exposed_mid_gray() {
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_chroma(ChromaMatrix::new(1.0, 0.0, 0.0, 1.0).unwrap());
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn chroma_matrix_keeps_a_gray_pixel() {
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_chroma(ChromaMatrix::new(0.5, 0.0, 0.0, 0.5).unwrap());
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn half_chroma_pulls_a_saturated_pixel_toward_gray() {
    let matrix = ChromaMatrix::new(0.5, 0.0, 0.0, 0.5).unwrap();
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_chroma(matrix);
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
}

#[test]
fn chroma_matrix_rejects_a_non_finite_coefficient() {
    assert!(ChromaMatrix::new(f64::NAN, 0.0, 0.0, 1.0).is_none());
    assert!(ChromaMatrix::new(1.0, f64::INFINITY, 0.0, 1.0).is_none());
}

#[test]
fn tone_table_maps_exposed_mid_gray() {
    let tone = ToneTable::new(vec![0, 20, 40, 80]).unwrap();
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_tone(tone);
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, [40, 40, 40]);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
}

fn profile_from_placeholder(text: &str) -> ColorProfile {
    use std::sync::OnceLock;
    static CUBE: OnceLock<String> = OnceLock::new();
    let cube = CUBE.get_or_init(|| ProfileLut::data(&vec![[0u16; 3]; 65 * 65 * 65]));
    ColorProfile::from_json(&text.replacen("AA", cube, 1)).unwrap()
}

fn without_lattice(mut profile: ColorProfile) -> ColorProfile {
    profile.lut3d.data.clear();
    profile
}

#[test]
fn profile_tone_maps_exposed_mid_gray() {
    let profile = without_lattice(profile_from_placeholder(
        r#"{
      "id": "four",
      "schema": 1,
      "bins": 4,
      "tone": [0, 20, 40, 80],
      "matrix": [[1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#));
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(1, 1);
    let rendered = preview(&image, exposure, size);
    assert_eq!(rendered, [40, 40, 40]);
    assert_eq!(rendered, render(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":1}}"#).unwrap();
    assert_eq!(rendered, render_nxa(&image, &nxa, size));
}

fn profile_with_matrix(row: impl Fn(usize) -> [f64; 4]) -> ColorProfile {
    let tone = (0..256)
        .map(|code| code.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let matrix = (0..256)
        .map(|bin| {
            let [m11, m12, m21, m22] = row(bin);
            format!("[{m11},{m12},{m21},{m22}]")
        })
        .collect::<Vec<_>>()
        .join(",");
    let json = format!(
        r#"{{"id":"grade","schema":1,"bins":256,"tone":[{tone}],"matrix":[{matrix}],"lut3d":{{"size":65,"encoding":"srgb16","data":"AA"}}}}"#
    );
    without_lattice(profile_from_placeholder(&json))
}

#[test]
fn profile_identity_matrix_keeps_exposed_mid_gray() {
    let profile = profile_with_matrix(|_| [1.0, 0.0, 0.0, 1.0]);
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn profile_identity_matrix_keeps_a_saturated_pixel() {
    let profile = profile_with_matrix(|_| [1.0, 0.0, 0.0, 1.0]);
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, source);
}

#[test]
fn profile_chroma_matrix_keeps_a_gray_pixel() {
    let profile = profile_with_matrix(|_| [0.5, 0.0, 0.0, 0.5]);
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(0.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [118, 118, 118]);
}

#[test]
fn profile_half_chroma_pulls_a_saturated_pixel_toward_gray() {
    let profile = profile_with_matrix(|_| [0.5, 0.0, 0.0, 0.5]);
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":0}}"#).unwrap();
    assert_eq!(rendered, render_nxa(&image, &nxa, size));
}

#[test]
fn profile_chroma_uses_the_matrix_at_the_pixel_mean() {
    let profile = profile_with_matrix(|bin| {
        if bin == 100 {
            [0.5, 0.0, 0.0, 0.5]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        }
    });
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = preview(&image, exposure, size);
    let mean = (u16::from(source[0]) + u16::from(source[1]) + u16::from(source[2])) / 3;
    let halfway = |channel: u8| ((u16::from(channel) + mean) / 2) as u8;
    assert_eq!(
        rendered,
        [halfway(source[0]), halfway(source[1]), halfway(source[2])]
    );

    let bright = [200_u8, 100, 255];
    let bright_image = Image::new(1, 1, bright.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    assert_eq!(preview(&bright_image, exposure, size), bright);
}

#[test]
fn profile_with_an_empty_matrix_is_refused() {
    let mut profile = profile_from_placeholder(
        r#"{
      "id": "plain",
      "schema": 1,
      "bins": 1,
      "tone": [118],
      "matrix": [[1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    );
    profile.matrix.clear();
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    assert!(image.with_profile(&profile).is_none());
}

#[test]
fn profile_tone_rejects_a_sample_past_255() {
    let profile = profile_from_placeholder(
        r#"{
      "id": "wide",
      "schema": 1,
      "bins": 1,
      "tone": [300],
      "matrix": [[1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    );
    let image = Image::new(1, 1, vec![118, 118, 118]).unwrap();
    assert!(image.with_profile(&profile).is_none());
}

fn srgb16_node(index: u32) -> u16 {
    ((index * 65535 + 32) / 64) as u16
}

fn srgb16_code(channel: u8) -> u16 {
    u16::from(channel) * 257
}

fn identity_lattice() -> Vec<[u16; 3]> {
    let mut samples = Vec::with_capacity(65 * 65 * 65);
    for r in 0..65u32 {
        let red = srgb16_node(r);
        for g in 0..65u32 {
            let green = srgb16_node(g);
            for b in 0..65u32 {
                samples.push([red, green, srgb16_node(b)]);
            }
        }
    }
    samples
}

fn constant_lattice(size: u32, color: [u16; 3]) -> Vec<[u16; 3]> {
    vec![color; (size as usize).pow(3)]
}

fn with_lattice(mut profile: ColorProfile, samples: &[[u16; 3]]) -> ColorProfile {
    profile.lut3d.data = ProfileLut::data(samples);
    profile
}

#[test]
fn identity_lut_leaves_the_ungraded_pixel() {
    let profile = with_lattice(
        profile_with_matrix(|_| [0.5, 0.0, 0.0, 0.5]),
        &identity_lattice(),
    );
    let source = [100_u8, 0, 200];
    let image = Image::new(1, 1, source.to_vec())
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, source);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
}

#[test]
fn identity_lut_keeps_exposed_mid_gray() {
    let profile = profile_from_placeholder(
        r#"{
      "id": "four",
      "schema": 1,
      "bins": 4,
      "tone": [0, 20, 40, 80],
      "matrix": [[1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    );
    let profile = with_lattice(profile, &identity_lattice());
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [162, 162, 162]);
}

#[test]
fn constant_lut_paints_the_preview() {
    let color = [srgb16_code(7), srgb16_code(8), srgb16_code(9)];
    let profile = profile_from_placeholder(
        r#"{
      "id": "four",
      "schema": 1,
      "bins": 4,
      "tone": [0, 20, 40, 80],
      "matrix": [[0.5, 0, 0, 0.5], [0.5, 0, 0, 0.5], [0.5, 0, 0, 0.5], [0.5, 0, 0, 0.5]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    );
    let profile = with_lattice(profile, &constant_lattice(65, color));
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let exposure = Exposure::new(0.0).unwrap();
    let size = frame(1, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, [7, 8, 9]);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    let nxa = Nxa::from_json(r#"{"schema":1,"name":"grade","adjust":{"exposure":0}}"#).unwrap();
    assert_eq!(rendered, render_nxa(&image, &nxa, size));
}

#[test]
fn lut_size_other_than_65_is_rejected_and_unused() {
    let color = [srgb16_code(7), srgb16_code(8), srgb16_code(9)];
    assert!(ProfileLut::new(33, constant_lattice(33, color)).is_none());
    assert!(ProfileLut::new(65, constant_lattice(33, color)).is_none());
    let profile = profile_from_placeholder(
        r#"{
      "id": "four",
      "schema": 1,
      "bins": 4,
      "tone": [0, 20, 40, 80],
      "matrix": [[1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 1]],
      "lut3d": { "size": 65, "encoding": "srgb16", "data": "AA" }
    }"#,
    );
    let profile = with_lattice(profile, &constant_lattice(33, color));
    let image = Image::new(1, 1, vec![118, 118, 118])
        .unwrap()
        .with_profile(&profile)
        .unwrap();
    let bytes = preview(&image, Exposure::new(1.0).unwrap(), frame(1, 1));
    assert_eq!(bytes, [40, 40, 40]);
}

#[test]
fn tone_table_requires_a_monotonic_series() {
    assert!(ToneTable::new(vec![]).is_none());
    assert!(ToneTable::new(vec![2, 1]).is_none());
    assert!(ToneTable::new(vec![0, 0, 1]).is_some());
}

#[test]
fn preview_and_export_return_equal_bytes_for_the_same_size() {
    let image = Image::new(2, 2, vec![118, 118, 118, 20, 40, 60, 200, 10, 10, 0, 0, 0]).unwrap();
    let exposure = Exposure::new(1.0).unwrap();
    let size = frame(3, 1);
    let rendered = render(&image, exposure, size);
    assert_eq!(rendered, preview(&image, exposure, size));
    assert_eq!(rendered, export(&image, exposure, size));
    assert_eq!(rendered, thumbnail(&image, exposure, size));
    assert_eq!(rendered.len(), 9);
}

#[test]
fn precision_gate_passes_a_chosen_pair() {
    assert!(passes_precision_gate(0.015, 37.0));
}

#[test]
fn precision_gate_fails_a_chosen_pair() {
    assert!(!passes_precision_gate(0.016, 37.0));
}

#[test]
fn precision_gate_fails_an_in_range_rmse_with_psnr_under_37() {
    assert!(!passes_precision_gate(0.015, 36.9));
}

#[test]
fn precision_gate_fails_a_non_finite_rmse_with_psnr_37() {
    assert!(!passes_precision_gate(f64::NAN, 37.0));
}

#[test]
fn precision_gate_fails_a_non_finite_psnr_with_rmse_0_015() {
    assert!(!passes_precision_gate(0.015, f64::NAN));
}

#[test]
fn precision_gate_fails_a_negative_infinity_rmse_with_psnr_37() {
    assert!(!passes_precision_gate(f64::NEG_INFINITY, 37.0));
}

#[test]
fn precision_gate_fails_a_finite_negative_rmse_with_psnr_37() {
    assert!(!passes_precision_gate(-0.001, 37.0));
}

#[test]
fn precision_gate_passes_a_zero_rmse_with_psnr_37() {
    assert!(passes_precision_gate(0.0, 37.0));
}

#[test]
fn precision_gate_fails_a_zero_rmse_with_psnr_under_37() {
    assert!(!passes_precision_gate(0.0, 36.9));
}

#[test]
fn precision_gate_passes_an_infinite_psnr_with_rmse_0_015() {
    assert!(passes_precision_gate(0.015, f64::INFINITY));
}

#[test]
fn precision_gate_fails_a_negative_infinity_psnr_with_rmse_0_015() {
    assert!(!passes_precision_gate(0.015, f64::NEG_INFINITY));
}

#[test]
fn precision_gate_fails_an_infinite_rmse_with_psnr_37() {
    assert!(!passes_precision_gate(f64::INFINITY, 37.0));
}

#[test]
fn precision_gate_passes_an_in_range_rmse_with_psnr_37() {
    assert!(passes_precision_gate(0.014, 37.0));
}

#[test]
fn precision_gate_fails_an_in_range_rmse_0_014_with_psnr_under_37() {
    assert!(!passes_precision_gate(0.014, 36.9));
}

#[test]
fn precision_gate_fails_an_rmse_0_016_with_psnr_100() {
    assert!(!passes_precision_gate(0.016, 100.0));
}

#[test]
fn precision_gate_passes_an_rmse_0_015_with_psnr_100() {
    assert!(passes_precision_gate(0.015, 100.0));
}

#[test]
fn precision_gate_passes_a_negative_zero_rmse_with_psnr_37() {
    assert!(passes_precision_gate(-0.0, 37.0));
}

#[test]
fn precision_gate_fails_a_negative_zero_psnr_with_rmse_0_015() {
    assert!(!passes_precision_gate(0.015, -0.0));
}

#[test]
fn precision_gate_fails_a_zero_psnr_with_rmse_0_015() {
    assert!(!passes_precision_gate(0.015, 0.0));
}

#[test]
fn precision_gate_fails_the_minimum_finite_psnr_with_rmse_0_015() {
    assert!(!passes_precision_gate(0.015, f64::MIN));
}

#[test]
fn precision_gate_passes_the_maximum_finite_psnr_with_rmse_0_015() {
    assert!(passes_precision_gate(0.015, f64::MAX));
}
