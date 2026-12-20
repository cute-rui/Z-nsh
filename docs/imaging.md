# Working with images and calibration data

## Library layout

An asset such as `Trip/Port.jpg` and its sibling `Trip/port.NEF` use a single `Trip/Port.nxs`. The index matches the stem without regard to ASCII case and preserves existing sidecar names. A second matching sidecar makes the pair ambiguous. Refresh after resolving a conflict. Editing a stale selection is rejected.

The workstation opens library-relative profile and LUT paths. A profile ID identifies `color-profiles/<id>.json`. The renderer processes the source in sRGB, applies the calibrated profile and adjustment fields, then applies enabled user LUTs before output conversion. The **Color** panel accepts a monitor ICC path for display and a soft-proof target. The proof changes the viewer only. For untagged input the working assumption is sRGB. Override it using **Assign source profile**. Choosing an output space converts samples even when embedding is disabled.

Three-dimensional `.cube` files use red-fastest order and an edge length of 2 through 65. Domain limits default to 0 and 1. RGB and Lab layers run in the saved order. Bypassed layers need no file. Store portable assets at the same relative path on each device. The sync service does not install third-party ICC files or LUT libraries.

## Headless export

The `nxexport` executable accepts an input file, a new output filename and a JSON options argument. It resolves the sibling sidecar and uses the source directory as the profile root. Existing files are never replaced.

```sh
nxexport photo.jpg proof.tif '{"format":"tiff16","lzw":true,"space":"Display P3","keep_icc":true}'
nxexport photo.jpg web.jpg '{"format":"jpeg","size":"long","length":1600,"quality":4}'
```

Use `jpeg`, `tiff8` or `tiff16`. JPEG quality ranges from 1 to 5. Resize modes are `original`, `long`, `short` and `percent`. Upscaling is disabled by default. EXIF retention applies to JPEG. XMP and EXIF retention are separate opt-ins because both can carry location data.

## Calibration evidence

A corpus directory contains one manifest each for `auto`, `standard`, `flat` and `vivid`. The manifest for `standard` is named `standard.json`. It includes `camera`, `version` and a `samples` array of at least nine distinct exposures. Each entry gives relative `input` and `target` TIFF paths and a nonempty `parameters` object with the shot settings. The paired TIFFs must be uncompressed RGB16 with matching dimensions and collectively cover shadows, midtones, highlights and saturated colors.

1. `nxcalib sample DIRECTORY standard` records the file hashes and rejects incomplete sets.
2. `nxcalib fit DIRECTORY standard` derives the tone and chromatic mapping and stores a 65³ lattice in `color-profiles/standard.json`.
3. `nxcalib verify DIRECTORY standard` checks the frozen manifest, calculates the residuals and exits unsuccessfully if the gate fails. Repeat for the other styles.

GitHub Actions verifies registered sets under `calibration/<camera>/` and uploads the residual reports. The synthetic CI set exercises all four mappings without a camera. Its numbers cannot certify a real camera style. Only cleared calibration material belongs in a repository. Never include a user's personal library, device secrets or provider credentials.
