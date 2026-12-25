# Working with images and calibration data

## Library layout

An asset such as `Trip/Port.jpg` and its sibling `Trip/port.NEF` use a single `Trip/Port.nxs`. The index matches the stem without regard to ASCII case and preserves existing sidecar names. A second matching sidecar makes the pair ambiguous. Refresh after resolving a conflict.

If one device created `Trip/Port.nxs` from a JPEG and another created `Trip/port.NXS` from a RAW file, the sync worker keeps a single record using the original Git spelling. Each device updates its existing sidecar in place. Independent edits merge. Incompatible edits keep a conflict copy. The pairing rule applies only to the file name within the same directory. Restoring after deletion may recreate the name shown in the sync panel. Editing a stale selection is rejected.

The workstation opens library-relative profile and LUT paths. A custom profile ID identifies `color-profiles/<id>.json`. The renderer processes the source in sRGB, applies the calibrated profile and adjustment fields, then applies enabled user LUTs before output conversion. The **Color** panel accepts a monitor ICC path for display and a soft-proof target. The proof changes the viewer only. For untagged input the working assumption is sRGB. Override it using **Assign source profile**. Choosing an output space converts samples even when embedding is disabled. The built-in RGB spaces are sRGB, Adobe RGB, ProPhoto RGB, Display P3 and BT.2020. Input assignment, output conversion and soft proofing support ProPhoto RGB. The calibration lattice still operates in sRGB. A wider output cannot recover colors clipped at that stage.

Camera import and folder sync recognize NEFX and MPO, including mixed-case extensions. The JPEG reader presents the primary MPO image. RAW decoding still depends on the camera and decoder. Enabling an original folder also covers these files and BMP images. Their embedded metadata goes to the media service in cleartext along with the original bytes.

Three-dimensional `.cube` files use red-fastest order and an edge length of 2 through 65. Domain limits default to 0 and 1. RGB and Lab layers run in the saved order. Bypassed layers need no file. Store portable assets at the same relative path on each device. The sync service does not install third-party ICC files or LUT libraries.

## Opening large folders

Opening a library first shows any matching indexed results. For a new library, the worker checks the names of all files in each directory for linked originals and sidecars. It indexes metadata in batches. A large directory opened in ascending name order gives the first batch priority over the rest of the folder. **Partial results** indicates that additional results may still appear. The final page count appears after indexing. Linked indicators, sequence membership and sorting can change as more files are indexed.

On desktop the controls stay in the bottom bar when you hide the side panels. On Android they appear above the library. **Pause indexing** takes effect between transactions or during directory enumeration. You can browse or view indexed photos. Writes stay in the catalog queue, and subsequent requests wait behind the first pending write. Choose **Resume indexing** to continue the same scan. **Stop indexing** keeps completed batches and only stops the scan shown with the button. Use **Refresh** to scan again and reconcile entries that no longer exist. Avoid switching libraries with pending edits.

On desktop choose **Cache → Rebuild index** to read metadata again even when file size and modification time are unchanged. It also invalidates cached pixels. New previews replace old entries on demand. Original files, sidecars, history and saved versions are preserved.

Use shortcuts while the image area has focus. For example, **Alt+J** decreases chromatic aberration correction and **Alt+Shift+J** increases it. In **Settings**, search for a command, choose a binding and select **Assign**. **Defaults** restores all built-in bindings. Choose **Save settings** to retain changes with this library. A conflicting assignment leaves the current shortcuts in effect.

The PR scale job opens a new folder containing 100,000 separately written 32 × 24 JPEG files. It measures elapsed time to the first list, the first thumbnail and all 48 thumbnails through the application worker, with a one-second target for the initial page. The fixture also checks final membership and ordering.

The installed Linux application opens another new folder with 100,000 generated 160 × 120 JPEGs under virtual X11. The first eight photos have distinct colors. The display job samples the grid until both rows appear in the 1280 × 800 window. The one-second interval starts at catalog creation. The report in `workstation-display/catalog-display.json` also includes the time from process launch. Both measurements use freshly written files on the runner. Physical displays, slow disks and full-size camera originals require separate measurements.

The same Linux job uses desktop accessibility actions through [AT-SPI](https://gnome.pages.gitlab.gnome.org/at-spi2-core/libatspi/method.Action.do_action.html) to pause indexing, hide and restore the panels, open search, return to folder navigation and resume. It checks that the next control appears after each action. Full screen reader trials and keyboard navigation on physical displays remain separate acceptance tasks.

The workstation runs with fatal GTK criticals in this job. CI requests a window close at normal and double scale and ends the session during the large-folder trial. Each exit must return zero. The CLI, linkers and native modules use Native Shell 0.9.0, which includes the [window teardown fix](https://github.com/longbridge/nsh/pull/4694). The exit results accompany the screenshots in `workstation-display/launch.json`.

## Editing and recovery

**Settings → Save each edit** is the default. **Batch edits after a pause** commits the draft to the local library database and groups consecutive adjustments to the same sidecar into one undo step. The workstation writes the sidecar after 900 ms of inactivity, before export, or when you press **Save now**. On restart it replays unfinished writes. If a different edit reached the file in the meantime, the workspace shows the path of a separate recovered draft. Dismissing that notice keeps the draft.

**Edit → Save version** keeps the adjustments, crop, orientation and style of each selected photo group in the local catalog. Saving again replaces that group's previous version. Automatic saves and **Save now** write the current sidecar independently. **Restore version** brings back the saved appearance. **Reset** removes the edits. Both operations preserve current metadata and support Undo and Redo. Same-name RAW and JPEG share the version. Moves and renames inside the application carry it along. The automatic undo journal stays on each device. If a selected group has no saved version or its original file list, size, modification time or indexed header changed, the restore stops before staging any changes.

To keep multiple named copies, select one photo and open **Portable versions** in **Edit** on desktop or **Library** on Android. Save a name for the current adjustments, crop, orientation and style. Cloud sync carries these files under `presets/versions/` in encrypted Git records. Each file contains the appearance, name, save time and a fingerprint of the group. It omits source paths, photo metadata and undo history. Install any referenced styles and LUTs on the receiving device.

Download and index the entire group on both devices, including the matching RAW or JPEG. Refresh versions after sync. Matching reads all the original bytes so renames and timestamp differences are fine, but a missing or modified member will change the match. A byte-identical copy of the group can use the same versions. Confirm a restore to change the linked pair while preserving its current rating, color label and caption. You can undo that change. Refresh and review again if the photo or version changed.

## Portable adjustment sets

Choose **Library → Adjustment sets** on Android or **Edit → Presets → Adjustment sets** on desktop. Select one photo, enter a name and choose **Save set** to create a new `presets/<name>.nxa`. Only the adjustments and optional picture style are copied from the photo. Cloud sync carries the set as an encrypted Git document even if media storage is offline. Camera control presets in Remote are separate.

On either device use **Refresh adjustment sets** after sync. Filter by file name to distinguish copies with the same display name. **Review adjustment set** shows the target group count, adjustment fields, required files and any missing dependencies. Install custom styles, ICC profiles and LUTs separately. Apply replaces the adjustments on the entire group. A style in the set also replaces the current picture style. Ratings, labels, captions, crop and orientation are preserved. Choose **Undo** with the same selection to undo the edit.

To update an existing set, select one photo, review the file and confirm **Replace set**. The replacement will also sync. If the file or the reviewed selection changed, review again before applying or replacing it.

## Picture Control

Choose **Edit → Presets**. Natural, Flat, Vivid and Portrait use versioned studio curves with a luminance-dependent chroma matrix. Their IDs start with `znsh-v1-`. These are creative styles with no claim of fidelity to a camera manufacturer's processing. **Quick adjustment** replaces contrast, saturation, sharpening, mid-frequency sharpening and clarity together. Undo returns to the previous values.

Import a version 1 profile at an absolute JSON path. **Set profile** selects it directly. **Match camera** requires the calibration version and checks the profile's camera name against the model tag of every selected file. **Export active profile** writes the current transform into a new file. Save additional adjustments separately in a preset. Custom profiles must be installed on each receiving device. Reusing an ID with different bytes is refused.

Trilinear interpolation uses the exact fractions of each 16-bit input coordinate. The eight integer corner weights sum to 65535³. The renderer rounds once at the output.

The profile grid defaults to 65³. Choose 33³ to sample every second node on all three axes while retaining both endpoints. This compact option can change chromatic output. The selection travels in `adjust.profileGrid` and applies equally to thumbnails, previews and final exports. The profile itself and its calibration report always use the full grid. The last custom profile is reused only after checking its ID, file digest and grid. CI measures five uncached decodes on a release runner and checks the median against 100 ms and the allocated transform tables against 5 MB. The allocation figure excludes temporary JSON and the operating system file cache.

With the full grid selected, the preview, export and calibration report use the fitted equation at channel spreads through 16 codes, blend toward the trilinear 65³ LUT through 256 codes and use the LUT elsewhere. This keeps all three channels together on the neutral axis.

## Sequences and automatic corrections

A sequence contains at least two distinct sidecars in one folder. The index uses EXIF camera model, body serial number when available and a gap of at most one second between consecutive exposures. A JPEG and its paired RAW count once. Choosing a cover changes the local index only. An automatic group is an estimate, especially when two cameras omit serial numbers. Check the group before applying edits to all members.

**Copy adjustments** selects the full adjustment object. **Paste** replaces that object when all fields are selected. Deselect fields to merge only the chosen fields into each target. History is recorded per sidecar.

The automatic correction analyzes a preview up to 1024 pixels on the long edge. It estimates black and white points from the first and last percentiles and uses the linear-light channel averages of unclipped midtones for white balance. It ignores the previous grade and keeps the crop. The estimates are editable and reversible. The sharpness score uses Laplacian variance at the same preview size. Noise and differences in subject matter can affect the result.

## White balance and masks

In **Edit → White balance**, choose **Sample gray** and select a neutral part of one photo. The five-pixel square is sampled in working RGB after the input profile and geometry. Clipped pixels are excluded. The estimate uses linear light. The point itself is temporary. The sidecar stores the resulting gains. Automatic modes use a neutral-weighted estimate with different strengths. The temperature choices are approximate starting points for rendered RGB. Camera-specific behavior requires a measured profile.

**Masks** works on one image. Drag to place a point, a radial correction, a linear gradient, a brush stroke or a red-eye correction. Dragging a gradient sets its direction and transition width. Choose the tool again to resume navigation. Radii are percentages of the shorter image edge. The red-eye correction suppresses excess red in the chosen region. Adjust exposure and opacity and choose **Apply values** on a mask, or bypass individual masks. The renderer accepts 64 masks and up to 2,048 stored stroke points per photo. The color mixer normalizes monochrome channel weights and applies warm or cool toning around the midtones.

## Desktop display and proofing

In **Fit** the workstation can present the display image through a Native Shell shader. Enable **Display clipping** to mark near-maximum display channels in red and near-black pixels in blue. It measures the displayed preview. Disable **GPU preview** to use the native image view. The same fallback applies when the shader runtime is unavailable, either side exceeds 4096 device pixels, absolute zoom is selected or an ICC proof is active. The histogram and file export stay independent of the overlay.

Choose **Printer profile** under **Soft proof** and enter an RGB ICC path relative to the library. The photo and contact-sheet previews use [Little CMS proofing transforms](https://docs.rs/lcms2/latest/lcms2/struct.Transform.html#method.new_proofing). **Simulate paper white** requests absolute colorimetric simulation. **Gamut warning** marks colors outside the printer profile in magenta. Neither simulation changes printer pixels. **Black point compensation** applies to the printer conversion and the preview. Confirm intent, media and printer settings on the physical device.

## Print and video

The contact sheet preview and PDF share paper size, orientation, gutters, margins, grid and profile settings. To preserve physical dimensions, select actual size in the system print dialog. Device paper handling and measured printer output still require independent checks.

Video playback depends on codecs installed with the platform. Enter the source frames per second for frame stepping. **Save current frame** decodes a PNG at the requested timestamp. **Save clip** copies streams to a new MP4 without re-encoding. Use a new destination path for either operation. Variable-rate sources and keyframes can affect timing.

## Large RAW files on desktop

The workstation starts the installed `nxraw` helper for development. For RGB Bayer, X-Trans and linear RGB data the helper retains the decoded sensor buffer and processes overlapping bands. The overlap supplies neighboring pixels for interpolation. Each output row enters the RGB16 TIFF once. The helper keeps the sensor crop and orientation and publishes the completed TIFF without replacing an existing file. Diagonal Fuji rotation and other layouts still use whole-frame development.

The Linux PR job compares cropped Bayer and linear DNG samples against whole-frame development. The separate release measurement opens a generated 10,000 × 10,000 Bayer DNG through the catalog, edits it, reopens the cached preview and requests the full-resolution JPEG and histograms. It checks the source hash and writes memory and timing measurements to `raw-catalog.json` in the `editor-memory` artifact. The combined memory number samples the catalog process and live child processes every 20 ms. The individual high-water marks use the Linux process status. The fixture excludes window composition, a physical display and vendor-specific compressed formats.

The desktop foreground editor can keep one 2048-pixel RGB16 input in memory, up to 24 MiB of pixels and 4 MiB of embedded profile data. Repeated tone edits reuse the resized input. The source path, file timestamp and size, crop and orientation determine whether it can be reused. A full rescan, clearing previews or changing the cache location releases it. A dust reference requires fresh preparation. Exports, the background thumbnail worker and full-size previews always prepare the original independently. Uniform exposure uses the same channel function at every possible 16-bit input, preserving floating-point values until color mixing.

When the color controls preserve independent RGB channels, the renderer can include final rounding in the channel tables. This uses the same calculation in previews and exports. On multicore desktops a Fit preview can encode up to four horizontal bands concurrently and combine the histograms. The preview JPEG uses restart intervals on eight-row block boundaries. The output module continues to encode exports as a whole image.

The PR job checks that the first 100 MP preview and full-size inspection start two decoders in total. It also reports the median of three different 24 MP JPEG exposure edits at preview size. This timing includes sidecar writes, rendering, JPEG encoding, histograms and preview storage. Compare it with the 80 ms target separately from measuring input handling and drawing a window on a release device.

### Full-size JPEG exports

The desktop JPEG encoder divides large RGB16 frames into horizontal bands after rendering. Up to eight workers encode the bands. The saved image uses JPEG restart markers and contains one set of metadata. If the encoder cannot use matching baseline JPEG tables across bands, it encodes the whole image in one pass. Export and preview use the same conversion from 16-bit to 8-bit samples.

The PR job measures the time from queue submission to completion of 100 full-size JPEG exports. Each input is a separate 6000 × 4000 file containing the same generated gradient. The recipe changes exposure and contrast, includes XMP and sRGB, and uses quality level four. The timer includes the child processes and disk writes. After timing, CI checks all dimensions and original digests, decodes the first and last outputs and checks the metadata. The `editor-memory/batch-export.json` report includes the available processor count. The 90-second limit applies on runners with eight or more available processors.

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

4. Run `nxcalib verify-suite DIRECTORY` to verify the four styles together. They must have one camera ID, one calibration version and the same set of original exposure hashes. Names and ordering may differ. The verifier checks shot parameters and coverage again and rebuilds the tone table, matrix and all 65³ lattice points from the paired files. A changed table fails verification even when it affects only colors absent from the samples. The command writes `suite-report.json` with a combined pass status. A failed run replaces an earlier pass.

On the workstation open **Edit → Custom and camera profiles** and enter the absolute path to one of the four JSON profiles in `color-profiles/`. Choose **Verify calibration set**. The workstation reads the paired TIFFs and shows the error measurements for each style. It leaves the files and reports untouched. **Import verified profile** checks the selected profile's digest again before copying it. The measurements describe the files you supplied. They cannot establish the provenance of an image or predict results for other cameras.

GitHub Actions verifies registered sets under `calibration/<camera>/` and uploads the residual reports. The workflow summary and prerelease notes show the worst measured error for registered profiles separately from the synthetic results. When the registry is empty, the notes state that camera accuracy is unverified. The synthetic CI set exercises all four mappings without a camera. Its numbers cannot certify a real camera style. Only cleared calibration material belongs in a repository. Never include a user's personal library, device secrets or provider credentials.

The release-mode CI fixture fits the four styles on the same nine synthetic exposures, including one 6860 × 6600 uncompressed RGB16 TIFF. The 60-second fit budget includes reading, hashing, fitting and writing all four profiles. Verification has separate timing in `calibration-fit.json`. The style throughput measurement uses five applications to a 2048 × 1080 RGB16 gradient and records the median per pixel. Neither timing includes display output.

## Credit on delivered copies

Enable Watermark on an export or print page. Enter a single line of text or the library-relative path of a transparent PNG (up to 4 megapixels and 12 MiB). Choose the width as a percentage of the image, position and opacity. Preview watermark uses the first selection. Print preview also includes the mark. Very tall marks scale down to fit 32% of image height.

Credits are off by default. The output recipe can contain your text or logo path. Supply the PNG separately on another device. Use a PNG for exact typography, complex scripts or text missing from installed fonts. The renderer composites the mark after developing the image and before output color conversion. Source pixels and sidecars stay unchanged.

## Offline locations

The desktop Map uses [Natural Earth land polygons](https://www.naturalearthdata.com/downloads/110m-physical-vectors/110m-land/) under its [public domain terms](https://www.naturalearthdata.com/about/terms-of-use/). The bundled coordinates are rounded to tenths of a degree. No tile or geocoding service receives library coordinates. Counts cover the current filter across pages. Choose a region to browse its coordinates, then a path to reveal the photo in the catalog. Photos with an unreadable sidecar stay off the map.

Location edits use signed integer microdegrees in the shared sidecar. The Info panel copies the first selected location into an in-memory clipboard cleared on library change. Removing location clears the sidecar coordinates and masks both original coordinates and heading. Use original location restores the embedded fields. Like other edits, these actions apply to linked files. Index version 4 refreshes the embedded fields once after migration.

An export with an override or removal skips the entire original EXIF block even when EXIF copying is enabled. Explicit XMP export can include the replacement coordinates. Removing a location does not scrub original files, cloud originals, old exports or history.

## Android shares and settings

Send an image or video from another Android app. Library lists the temporary copies and asks before importing them into Pictures/Shared. Incoming shares never trigger a camera transfer or register an arbitrary folder. On an active live view, open Library after shooting. Native Shell accepts at most 16 streams per share, 256 MiB per file and 512 MiB in total. Use the system Files picker for larger videos. Dismiss clears the review list. Temporary files remain subject to the system cache policy.

Settings can export and review a small JSON document with language, JPEG quality, capture count and interval, preview grid and reserved space. Choose Apply settings to write imported values to the library. Existing desktop preferences are preserved. These fields participate in encrypted settings sync. Device access, connection records, automatic downloads and credentials are outside this file.

## Camera transfer protection and records

The Android worker samples [battery capacity](https://developer.android.com/reference/android/os/BatteryManager) and [thermal status](https://developer.android.com/reference/android/os/PowerManager) before downloads and between chunks. Below 15% or at critical temperature it keeps the checkpoint and waits. Moderate and severe heat add pacing between chunks. Recovery resumes the transfer unless the user has paused it. Unknown sensor readings leave the normal policy in place.

Tasks shows the current hold reason and lets you clear or export the last 256 attempts for a connected camera. CSV includes UTC epoch seconds, object handle, object size, completed offset, elapsed milliseconds, retry index, result and any PTP error code. The completed offset includes resumed data. The log is stored locally with the device queue and removed when forgetting that camera.

Slow preview reads reduce thumbnail quality and cap live display copies at a 720-pixel long edge. The display reports read and processing times separately. This only reduces internal processing and display traffic. The camera still chooses the wire JPEG format. Validate end-to-end latency and thermal response on physical hardware.

## Voice memos

Select one photo and choose Record voice memo in the Android library. The private recorder requests microphone access on demand, captures mono PCM at 16 kHz for at most 60 seconds and discards an interrupted recording. Stop and confirm the destination to create a WAV in the photo directory. Moving a memo into local trash makes room for a new recording. Restore from Local trash when the destination is free.

Both clients find WAV files by folder and case-insensitive ASCII stem, including a camera's own WAV. Linked RAW and JPEG photos show the same memo. The WAV is a separate local file and is excluded from automatic media sync. When moving a photo to another directory or computer, move its WAV as well.

## Detail and repair

Start with a 100% preview to inspect isolated colored hot pixels, edge-preserving noise reduction, chroma moiré, skin smoothing and grain. Grain is repeatable at a given output size. Skin smoothing uses a warm-color heuristic. Use the local soften brush to limit it to the areas you paint. The heal brush interpolates neighboring samples across a stroke. For fine scratches choose a small radius. The repair radius is capped at 64 output pixels.

Dust correction takes a library-relative flat-field JPEG, TIFF or PNG of the same dimensions and orientation as the source before cropping. It identifies local dark spots against a bright surround. Supply this reference on each device that develops the photo. Camera-specific dust files and absolute paths are unsupported. Removal rates on physical sensors remain unmeasured.

The renderer processes sharpening and noise reduction in overlapping strips. Adjacent strips see the original pixels across their boundary. Decoding, geometry and color conversion still require full-frame buffers.

## External video on Android

Disconnect PTP and plug a video source into a USB host-capable phone. In **Remote**, allow camera access and choose **Find external cameras**. Built-in cameras are excluded. HD and Full HD limit the selected size to 1280 × 720 and 1920 × 1080 respectively on the direct path. A device can appear twice when both interfaces are available. Use only one at a time.

- **Start external video** opens the selected camera through [Android's camera provider](https://source.android.com/docs/core/camera/external-usb-cameras). This path uses [the latest available image](https://developer.android.com/reference/android/media/ImageReader#acquireLatestImage()) and converts its YUV planes to a JPEG.
- For direct capture select **Allow USB access**, approve the Android prompt for that device, then **Find external cameras** again. Select **Start direct USB video**. This path can operate without a Camera2 provider. The application uses [libusb on Android](https://github.com/libusb/libusb/blob/master/android/README) with a duplicate of the descriptor opened by Android. It claims only the selected VideoStreaming interface. If the interface is busy, close the other application or try the system camera entry. The app does not detach a kernel driver.

Direct capture negotiates MJPEG or YUY2 over bulk or isochronous endpoints. It selects the largest compatible advertised frame within the chosen limit and prefers MJPEG on ties. It rejects unexpected format or size changes, discards incomplete frames, and keeps one complete frame for display. Raw YUY2 conversion assumes limited-range BT.601. Devices requiring another pixel format, nonstandard probe lengths or different colorimetry may need the system provider. The native dependency is [libusb1-sys 0.7.0](https://crates.io/crates/libusb1-sys/0.7.0) with its bundled [libusb source and license](https://github.com/libusb/libusb).

Both paths share preview tools and still capture with PTP. No focus or recording command goes to a capture card. Stop preview before changing sources. Pausing the activity invalidates the direct capture session. Refresh after reconnecting or returning to the app.

The PR fixtures exercise descriptor selection, probe and commit, malformed replies, bandwidth limits, packet loss and recovery, color layout, libusb transfer allocation, grant removal and absent-device handling. Measure actual enumeration, negotiation, orientation, unplug behavior, frame loss, delay, power and thermal limits with each intended capture card and phone.

## Copying, moving and renaming groups

Select photos and open **Copy, move or rename** in either library. For a move or copy, enter the relative path of an existing indexed folder or leave it blank for the library root. Destination cloud settings apply to the new files, including uploads of unencrypted originals. Verified copies have independent bytes, history and album membership. Moves stay on one filesystem.

Choose **Rename** to keep the current folders. Combine literal text with `{date}`, `{camera}`, `{seq}` and `{stem}`. A sequence number identifies the entire group. A missing date or camera becomes `undated` or `unknown`. Review the paths, including linked media, WAV and NXS files, before confirmation. Manual album membership and undo history follow moves and renames. The operation requires a volume supporting hard links. All new names are reserved before the old names are removed. Interruption during cleanup may leave duplicates. Refresh before retrying.

The local action does not remove existing remote copies. Synced folders may receive a copy with the previous name. Review remote items before explicitly sending old entries to sync trash.

## Optical controls and lighting

Geometry uses horizontal and vertical perspective with an automatic inset. Fisheye correction appears when the EXIF lens model identifies a fisheye. Its projection assumes an equidistant lens. Use Detail for edge-local purple fringe suppression, a black-level estimate for veiling flare and bounded detail recovery for mild diffraction. These general corrections require visual review.

Under Light, HS lifts shadows according to pixel brightness. HQ also interpolates a low-resolution map of the surrounding light. The camera's Active D-Lighting response remains uncalibrated. Noise mode B attenuates smoothing at lower contrast than A. The camera setting uses an intermediate radius pending model-specific references.

## Pixel shift

Select exposures in capture order and open Tools → Pixel shift. The first developed frame provides the reference. Use auto alignment for small translations within seven pixels. For a known half-pixel sequence, select Half-pixel grid. Two shots use origin and diagonal. Four use origin, right, down and diagonal. Eight repeat that cycle. One produces an independent developed TIFF.

All frames must have identical developed dimensions. Choose a new library-relative TIFF name. The output is sRGB RGB16. At native resolution, aligned samples are averaged. At double dimensions, measured subpixel samples fill the grid. Missing or inconsistent samples fall back to the reference. The 100 MP output limit permits up to 25 MP per input at double size. Check moving edges, repeating patterns and shifts that include camera rotation. This works on developed RGB values and does not unpack proprietary multi-shot RAW containers.

## Bracketed stills

In **Remote**, refresh camera controls and select single-frame capture on the camera. A three-shot option appears only if the camera advertises the required [PTP operations, compensation property and capture events](https://github.com/gphoto/libgphoto2/blob/master/camlibs/ptp2/ptp.h). Each row gives the three native compensation values. Tap a row again to confirm. Keep the card inserted and leave the controls untouched.

The controller reads each setting back, waits for a new object and capture completion for the same transaction, and then requests the next frame. One command acknowledgement alone cannot advance the sequence. A camera that omits transaction IDs will time out after one shot. On interruption the controller attempts to restore the initial value. Check the camera manually if disconnected or if restoration fails. No vendor pixel-shift command is sent.

The Android app suppresses successful transfer alerts while a shooting sequence or acknowledged movie recording is active. Foreground-service progress and transfer failure actions remain available under the user's notification settings.

## Preview locations and monitor rendering

The workstation defaults to the library's private cache and an empty start screen. **Cache** lets you choose an existing local directory. Each library gets its own subdirectory. Switching an open library removes indexed previews from its previous cache. A database opened on another device cannot select or delete files from a previous device's cache. Cache locations and **Reopen last library at startup** stay on this device.

Both apps can measure and clear the 256 and 2048 pixel levels separately. The next view can recreate cleared entries. **Settings → Color management** sets output space, printer and monitor ICC paths relative to the library, and the default rendering intent. Save the settings to enable the monitor profile for thumbnails. If the profile is unavailable, the thumbnail worker reports a fallback to sRGB.

## HEIF interchange

With the [nxheif component](../tools/heif/README.md), **Export** offers `heif-hlg` and `heif-pq` for images up to 50 megapixels. Each creates a new 10-bit HEVC still with BT.2020 primaries and explicit NCLX signaling. The [BT.2100 transfer functions](https://www.itu.int/rec/R-REC-BT.2100) map the SDR working white to 75% HLG signal or 203 cd/m² in PQ. The copy omits original EXIF, XMP and ICC. A new transfer function cannot reconstruct clipped highlights.

Desktop import uses the primary image, decodes recognized color tags and compresses highlights to the bounded sRGB working space. Auxiliary gain maps, embedded HEIF ICC profiles, alternate images and HDR surface presentation are outside this path. Android keeps using the system decoder.

## Curves and agency metadata

**Edit → Curves** displays separate RGB, red, green and blue channels on a 0–255 grid. Tap to add a point or use **Add point** to subdivide the widest interval. Previous and Next select a point for fine adjustments. The curve stays in memory while dragging and commits once on release. The shared adjustment set keeps up to sixteen normalized pairs for each channel. Composite correction runs before individual channel correction. **Reset channel** clears just the visible curve.

Catalog schema 5 refreshes EXIF capture, metering, lens and rendering values on the next scan. Missing vendor tags remain absent. In **Info** choose a custom field order or return to the grouped defaults. Saving preferences stores that order with the other portable library settings.

The shared XMP writer follows the [IPTC photo metadata specification](https://www.iptc.org/std/photometadata/specification/IPTC-PhotoMetadata) for title, headline, keywords, description, creator, rights, creator contact details, sublocation, city, province, country, event and scene codes. Supply six-digit scene codes separated by commas. The editor stores these as a single extension string and emits one RDF bag entry per code. Unknown or duplicate contact fields and multiple description subjects are rejected to prevent losing unsupported data on save.

On either device, open **Creator contact details** to edit a work email, phone, website or mailing address. The editor stores all eight [XMP ContactInfo fields](https://developer.adobe.com/xmp/docs/xmp-namespaces/xmp-data-types/contact-info/) together. The creator's city, region and country are separate from the shooting location. Clearing GPS leaves contact data in place. Check the selected metadata before copying a template or including XMP in exported photographs.

## Linear RAW feasibility study

W5 is an offline experiment. Use representative, cleared captures of the same camera, crop, white balance and style. Align both RGB16 TIFFs to the unrotated RAW active area ahead of time. Matching dimensions alone cannot establish alignment. Reserve entire scenes and exposure brackets for evaluation. The runner can detect duplicate files by digest but cannot detect different captures of the same scene.

Create a separate `standard-ab.json` beside the other manifests. Include `version`, `camera` and `samples`. Each sample needs an encoded input, the original RAW, an encoded camera reference, a split and shooting parameters. Use at least nine training shots and a separate held-out set containing neutral patches and all three brightness zones.

```json
{"input":"08-input.tif","raw":"08.nef","target":"08-reference.tif","holdout":true,"parameters":{"iso":100,"wb":"daylight","aperture":5.6}}
```

1. Run `nxcalib freeze-linear DIRECTORY standard` once to bind each triple to its SHA-256 digests.
2. Use `nxcalib compare-linear DIRECTORY standard /absolute/path/to/nxlinear` with the trusted Linux helper built in the PR workflow. The corpus cannot supply an executable. Repeat for each style. The runner also checks any registered `*-ab.json` files.
3. Inspect `standard-ab-report.json`. A fits the encoded input against the encoded camera output. B develops each RAW with [LibRaw](https://www.libraw.org/docs/API-datastruct-eng.html), requests AHD, camera white balance and linear RGB16 with sRGB primaries, disables automatic brightening and fits against linearized targets. Both train the same 65-bin model and interpolate a 65³ cube. B applies the sRGB transfer curve after the style transform. Both score the same held-out pixels using A's neutral and brightness masks.

A negative `linearMinusEncodedFullRmse` favors the linear path. Inspect the per-capture errors and highlight clipping before drawing conclusions. Sub-0.5% error requires measurements on physical captures. The test chart supplies known input pixels and synthetic references. It exercises demosaicing, split integrity and scoring without reproducing a vendor's sensor corrections, denoising or tone decisions. This experiment leaves the installed converter and release gate unchanged.


## Log preview looks

Open **Remote** during live view and choose **N-Log** or **Log3G10**. Select a look, then use **Split LUT** to inspect the incoming image beside the result. Return to **Original** for an ordinary sRGB feed. Choose **Library LUT** to load a separate RGB cube file.

The five N-Log and eight Log3G10 options are original Z-nsh display transforms. They follow the [Nikon N-Log specification](https://download.nikonimglib.com/archive3/deHU500g8zYS03Crat379bMLUc33/N-Log_Specification_%28En%2901.pdf) and the [REDWideGamutRGB and Log3G10 white paper](https://docs.red.com/955-0187/PDF/915-0187%20Rev-C%20%20%20RED%20OPS%2C%20White%20Paper%20on%20REDWideGamutRGB%20and%20Log3G10.pdf). Each expects normalized full-range log RGB with the specified input primaries. Camera previews that already have a display transform, different range scaling or clipped channels cannot reproduce the original log signal.

Each 33³ table is generated on first use and cached in memory. The renderer converts to linear sRGB primaries, applies exposure, contrast and a highlight shoulder around 18% gray, limits chroma and encodes for an sRGB preview. Both sets include Natural, Soft, Contrast and ±1 EV alternatives. The RED set also includes Vivid, Muted and Monochrome. The look is visible in an explicitly saved preview copy. It has no effect on the camera, imported assets, sidecars or subsequent exports.


## Video frames

Open a movie with **View / Compare**. The timeline shows elapsed time to the millisecond. Click to seek and pause. Without an index the single-frame buttons use the entered rate. For variable frame rates choose a trusted absolute FFprobe path outside the library and select **Index video frames**. The application reads [FFprobe frame records](https://ffmpeg.org/ffprobe.html#Main-options) from the first video stream and normalizes them to the start of the container. Stepping then uses display order and shows a one-based frame number. The system decoder may approximate the displayed position.

Supply a trusted FFmpeg path to save a frame to a new PNG or copy a clip into a new MP4. Indexed frame export uses the original presentation time. Stream copy can start at an earlier keyframe. Indexing runs on the library worker, can be stopped and is limited to two million frames and 30 minutes. It rejects missing or non-increasing timestamps. Rebuild the index after a change in file size or modification time. The index stays in memory until another media file or library opens or the application closes.


## Recovering a queued edit on desktop

While an import or another library operation is running, a separate thread stages queued metadata changes, ratings, rotations, adjustments, pasted settings and resets in `.znsh/edit-inbox`. Each local draft holds relative paths, scope and changes in plain JSON. A waiting file operation also saves its reviewed naming plan. A waiting import can include absolute source and backup paths. It can include location and personal data. Protect the library directory and its backups. The sync service excludes this internal directory. The desktop retires drafts after the library worker responds or the user removes a waiting task. The normal sidecar journal takes over after the database transaction.

After an unexpected exit, open the library and choose **Review interrupted task**. Review the files and parameters in **Tasks**. The oldest available draft appears first. Use **Apply recovered edits** or **Discard draft** and confirm. Restore missing sources and rescan if necessary. The review checks the current file sizes, modification times and sidecar values again before applying a change. There is no automatic replay. Drafts can include changes saved just before the interruption. A crash before the independent writer finishes can still lose the last request. The application rechecks the original selection, target names and affected albums before offering **Confirm file changes** for an interrupted copy, move or rename. An interrupted file operation may have already created some files. Resolve conflicting names and verify the current files before starting a new operation. **Restore import form** fills in the previous source and rules. It never starts an import, authorizes replacement or unmounts a volume. Check that the intended card is connected. Undo and redo depend on current history and require a fresh request. Export jobs use the separate database queue.


## Android large images and EXIF

The library displays the same groups of camera, optics, exposure, rendering and location fields as the workstation. It shows the effective sidecar position and heading. Hiding GPS suppresses the embedded location in these panels. Sharing an original still exposes its original metadata.

For large JPEG, PNG, WebP and BMP images, Android requests an orientation-corrected sRGB preview. Compatible systems also decode HEIF. Android 9 and later use [ImageDecoder](https://developer.android.com/reference/android/graphics/ImageDecoder). The Android 8 fallback uses [BitmapFactory sampling](https://developer.android.com/reference/android/graphics/BitmapFactory.Options) and the [EXIF orientation](https://developer.android.com/reference/android/media/ExifInterface). The application rejects inputs above 100 megapixels. A single **Detail preview** fits a 3072-pixel long edge, comparisons fit 2048 pixels and thumbnails fit 256 pixels. A smaller memory budget, format limitations and power-of-two sampling can reduce these sizes further. The dimensions next to a preview describe its decoded pixels. The crop stays in original image coordinates. A narrow crop may have fewer available detail pixels.

For a JPEG copy, choose the original dimensions or a maximum long edge. Large mobile original-size exports are limited to 32 megapixels and may have lower device limits. Use a smaller output or export from the workstation. Very large TIFF files require the workstation. These limits apply to rendering. Sync and delivery still transfer the original file when requested.


### RAW copies on Android

The companion tries the system decoder for RAW files. A camera may supply an embedded JPEG or a DNG that the device can develop. [Skia's RAW implementation](https://github.com/google/skia/blob/main/src/codec/SkRawCodec.cpp) can select the embedded preview. Decoder availability varies by build and camera. Check the preview and dimensions before choosing the JPEG quality. Unsupported originals stay available for transfer. Use the desktop RAW helper for full development where supported.
If the system rejects a DNG, a bounded reader handles uncompressed classic TIFF strips, unsigned 8 or 16-bit RGB Bayer samples and a single D65 color matrix. It supports the primary directory or a raw SubIFD. It subtracts the black level, normalizes to white, interpolates missing channels from adjacent samples, uses AsShotNeutral and emits oriented sRGB. The reader keeps three source rows and one output row in addition to the bitmap. Packed samples, tiles, nontrivial crops, linearization tables and opcode lists require another decoder. This preview path does not establish calibrated camera accuracy.

CI uses the synthetic Bayer DNG from the linear calibration job without an embedded JPEG. The Java checks compare gray and color patches at full and quarter size and reject damaged files. The Android instrumentation sends the same file through the application bridge.

