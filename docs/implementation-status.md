# Delivery map

The original [companion](../spec/01-app-android.md) and [workstation](../spec/02-desktop.md) specifications define 114 and 150 requirements. The [private sync contract](../spec/05-cloud-sync.md) adds twelve shared requirements. IDs are scoped to the product.

## Evidence and outstanding work

| Area | Current implementation | Remaining acceptance work |
|---|---|---|
| Desktop A1–A10, I1–I2, I4–I5, J1–J2, V1 | [Progressive opening, pause, resume and index rebuild](imaging.md#opening-large-folders), relative SQLite index, EXIF, search, favorites, albums, two preview sizes, grouped XMP edits, selective paste, durable history, [local restore and named portable versions](imaging.md#editing-and-recovery), [optional 900 ms batching](https://github.com/cute-rui/Z-nsh/actions/runs/50636192469/job/156245863055) with a durable journal and recovered copies, local sequence covers and single-folder monitoring. [Catalog and parser tests](https://github.com/cute-rui/Z-nsh/actions/runs/50611680262) | Real large libraries, edits in place, vendor metadata coverage, cross-device timing on large originals |
| Desktop B1–B9, K1–K7, Q1–Q5, T2, T5 | [Mounted source discovery and collision tests](https://github.com/cute-rui/Z-nsh/actions/runs/50625444645/job/156212232729), paired names, verified backup, collision policies, presets and exportable reports. [Portable batch recipes across result pages](https://github.com/cute-rui/Z-nsh/actions/runs/50625043857/job/156211017090), durable export, estimates, [a desktop child process](https://github.com/cute-rui/Z-nsh/actions/runs/50623584519/job/156206463589), cancellation and retry. [Import and export tests](https://github.com/cute-rui/Z-nsh/actions/runs/50611680262) | Physical PTP/IP cameras, device ejection, physical card removal and import failure trials, HEIF interoperability on target OS and editors, batch throughput, other task types and process resource limits |
| Desktop C1–C10, J4, D0–D7, E, F, G, H1–H6, T1, T3 | Desktop viewer, filmstrip, display selection, offline map, sidecar location editing, [linked comparison and before/after](https://github.com/cute-rui/Z-nsh/actions/runs/50628131768/job/156220604533), grouped luminance and RGB histograms, 16-bit corrections, [gray point, undo and approximate white balance](https://github.com/cute-rui/Z-nsh/actions/runs/50623584519/job/156206463589), RGB and monochrome controls, HS and HQ adaptive lighting, projective correction, EXIF-gated fisheye projection, purple fringe and flare reduction, bounded detail recovery, reviewable paired red-eye proposals, locally painted repairs, [strip-based sharpening and noise reduction](https://github.com/cute-rui/Z-nsh/actions/runs/50630519580/job/156228024026), [100 MP RGB16 Linux export at 1.205 GB peak RSS](https://github.com/cute-rui/Z-nsh/actions/runs/50631338855/job/156230606018), grain, dust references, half-pixel RGB16 fusion with motion rejection, ICC paths and cube layers. [Image round trips](https://github.com/cute-rui/Z-nsh/actions/runs/50610226312) | Multiple physical displays, physical pixel-shift sequences, RAW and HDR references, measured display accuracy, camera ADL matching, per-lens calibration and hardware-specific corrections, 100 MP window composition, compressed camera RAWs and whole-frame sensor layouts, real fabric, skin, dust and star fields, brush quality, portrait detection accuracy and performance |
| Desktop D, L1–L5, M1–M4, N1–N3, App F7 | [Banded development and native preview checks](imaging.md#large-raw-files-on-desktop), isolated [RAW decoder and synthetic DNG](https://github.com/cute-rui/Z-nsh/actions/runs/50614158313), PDF contact sheets, [text and PNG credits on copies](https://github.com/cute-rui/Z-nsh/actions/runs/50627262170/job/156217883718), first-page preview, system player, [variable-rate frame indexing and extraction](https://github.com/cute-rui/Z-nsh/actions/runs/50655641071/job/156306831461), opt-in FFmpeg, [timed full-screen page slideshow](https://github.com/cute-rui/Z-nsh/actions/runs/50632156875/job/156233188543) with four transition choices, two original instrumental loops and local audio. [Presentation checks](https://github.com/cute-rui/Z-nsh/actions/runs/50614700936) | Physical printer targets and paper-white measurements, 4K performance, platform decoder seek accuracy and color, transition smoothness and physical audio devices |
| Desktop J3, J5–J7, P2, R1–R5, U1–U5 | [Catalog, preferences and templates](https://github.com/cute-rui/Z-nsh/actions/runs/50616217926/job/156183530974) and [desktop UI](https://github.com/cute-rui/Z-nsh/actions/runs/50616217926/job/156183530895) cover burst selection, importable settings, metadata tables, customizable keyboard bindings and switching language, adaptive colors, stronger contrast and focus indicators | UI automation with a screen reader, hardware input, translation review on all platforms, remaining labels and messages, benchmark thresholds |
| Desktop L6, M5, P1–P7, V2, V5 | [Private service and output plug-ins](device-entry.md#local-service-and-output-plug-ins), explicit program selection, argument review, fingerprint recheck, optional TIFF copy, opt-in local path storage, [optional Explorer menu, thumbnails and local COM server](device-entry.md) | Installed WIC camera support, vendor detection on physical systems, device configuration exchange, profile import and actual vendor tool compatibility |
| Desktop S1–S2, S4–S5, T4, T6, App L1–L4, N1–N6 | [Apple silicon packaging and installed export](https://github.com/cute-rui/Z-nsh/actions/runs/50624219938/job/156208443626), [Linux package and repeat export](https://github.com/cute-rui/Z-nsh/actions/runs/50626197434/job/156214565080), [Windows custom install and uninstall](https://github.com/cute-rui/Z-nsh/actions/runs/50616217926/job/156183531011), versioned usage and privacy notice, local diagnostics with bounded events, reviewed export and optional submission, opt-in panic time summaries and allowlisted workflow events | Mac distribution signing, cross-version upgrade and rollback trials, approved license text, OS crash dumps, production reporting service and signed update distribution |
| App I1–I2, J1–J4, L5, M1–M4, P3, Desktop S3, V3 | [Signed catalog](updates.md) with [offline signing and client verification](https://github.com/cute-rui/Z-nsh/actions/runs/50621444504/job/156199796257), expiration, model and build checks, partial file resume, SHA-256 integrity, optional system confirmation for Android APKs, [signed feature rollout and publisher notices](updates.md#android-feature-rollout-and-notices) | Delivery after process exit, production publisher identity, signed upgrade trials, firmware handoff, desktop installation, rollback and production package reuse ratios |
| Desktop W1–W5 | [Matched four-style exposure sets and read-only desktop verification](imaging.md#calibration-evidence), TIFF sampling, fitting, complete LUT replay, hash checks, threshold tests and [synthetic precision reports](https://github.com/cute-rui/Z-nsh/actions/runs/50609985350) | Register actual camera corpora, validate independent reference outputs and freeze release profiles |
| App A1–A8, B1–B7, C1–C12, I4–I6 | [Z-nsh QR and NFC address import](device-entry.md#android), Android BLE scan, Device Information reads, Wi-Fi request, mDNS, permissioned USB host sessions, [parallel transfer sessions for saved Wi-Fi cameras](https://github.com/cute-rui/Z-nsh/actions/runs/50632978745/job/156235815034), standard capability queries, model-bound controls, rollback, heartbeat summaries, screen-off preview throttling, capture and capability-gated Nikon preview, touch AF and movie requests, [direct USB video with MJPEG and YUY2](imaging.md#external-video-on-android), [external Camera2 and PTP frame sources](https://github.com/cute-rui/Z-nsh/actions/runs/50631551090/job/156231254220), preview histogram, peaking, false color, zebras and split LUT. [PTP/IP loopback and property readback](https://github.com/cute-rui/Z-nsh/actions/runs/50612187879) | Vendor pixel shift, manufacturer authentication and configuration exchange, manufacturer NFC tags, external capture cards, physical USB transport and detach tests, BLE control, physical preview latency and AF accuracy, physical log signal range, overlay timing, authoritative recording state, additional vendors and physical pairing trials |
| App D1–D9, E1–E8, F1–F7, G1–G6, J, K, O1–O5 | [Android photo picker](https://developer.android.com/training/data-storage/shared/photopicker), [selected files via SAF](https://developer.android.com/training/data-storage/shared/documents-files), [system HEIF decode](https://developer.android.com/reference/android/graphics/ImageDecoder), camera card, protection readback, individually confirmed camera deletion, [local trash and verified restore](https://github.com/cute-rui/Z-nsh/actions/runs/50624714695/job/156209987353), [Android share review and portable settings](https://github.com/cute-rui/Z-nsh/actions/runs/50629116419/job/156223651779), shared local library, [reviewed group rename](https://github.com/cute-rui/Z-nsh/actions/runs/50631848363/job/156232194459), queued downloads, checkpoint hashes, foreground service, [power protection, bounded CSV records and adaptive previews](https://github.com/cute-rui/Z-nsh/actions/runs/50629505213/job/156224860352), space reserve, rule-based imports, JPEG copies, metadata templates, local [voice recording](https://developer.android.com/reference/android/media/AudioRecord) and same-stem WAV playback, [one-time phone location](https://developer.android.com/reference/android/location/LocationManager) and camera clock readback. [Android 15 launch, share import, picker cancellation and enlarged text](https://github.com/cute-rui/Z-nsh/actions/runs/50630323391/job/156227419402) [Resume and collision tests](https://github.com/cute-rui/Z-nsh/actions/runs/50612187879) | Android device and background tests, SD providers, large shared videos, HEIF color and memory trials, physical rating encodings, deep link behavior on device, focus ranking accuracy, migration of production installations and simultaneous physical camera transfers and Wi-Fi roaming |
| App H1–H10, P1, P4, Desktop O1–O6 | [Shared original upload queue and interrupted tus transfers](https://github.com/cute-rui/Z-nsh/actions/runs/50620276564/job/156196135694), [SFTP pin checks and explicit FTPS transfers](https://github.com/cute-rui/Z-nsh/actions/runs/50620702063/job/156197465034), [presigned PUT](https://docs.aws.amazon.com/AmazonS3/latest/userguide/PresignedUrlUploadObject.html), multipart form POST, resumable tus creation and offsets, [HTTP CONNECT, SOCKS5 and TLS certificate checks](https://github.com/cute-rui/Z-nsh/actions/runs/50632978745/job/156235815034), [device-managed temporary S3 links](https://github.com/cute-rui/Z-nsh/actions/runs/50634482193/job/156240542783), [signed-part delivery adapter](cloud-delivery.md) with [interrupted part recovery](https://github.com/cute-rui/Z-nsh/actions/runs/50635562853/job/156243894179), [browser PKCE, device authorization and expiring token refresh](https://github.com/cute-rui/Z-nsh/actions/runs/50635191428/job/156242730392), keyring, digest-checked local trash after confirmation, priority, cancellation, per-transfer rate and concurrency settings | Provider client registration, live photo and video provider adapters, provider-specific interoperability, service pin provisioning, external provider link revocation, physical rate and background trials |
| Shared X1–X6 | Shared panel, HTTPS Git, S3, WebDAV, [Linux keyring restart and QR import](https://github.com/cute-rui/Z-nsh/actions/runs/50626649378/job/156215973608), recovery key and disconnect. [Two-device loopback Git, S3 and WebDAV](https://github.com/cute-rui/Z-nsh/actions/runs/50613782116) | Verify OS keyring prompts, signed packages and live providers with disposable accounts |
| Shared X7–X12 | [Review and apply synced adjustment sets](imaging.md#portable-adjustment-sets), three-way merge, late trash recovery, folder policies, online-only media, pause and resume during transfer, searchable pages, metadata-only refresh and in-app polling | Real accounts, mobile network handoff and provider-specific failure trials |

[Direct camera import on a loopback server, camera code validation and third-party XMP readback](https://github.com/cute-rui/Z-nsh/actions/runs/50642433325/job/156265417125) cover selected PTP objects, original bytes and metadata interchange. [Discovery filtering](https://github.com/cute-rui/Z-nsh/actions/runs/50642433325/job/156265416821) limits suggestions to local PTP services.

The [Windows installation fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50640451164/job/156259233326) checks opt-in registration, local COM dispatch, upgrade and cleanup. The [release policy tests](https://github.com/cute-rui/Z-nsh/actions/runs/50640768588/job/156260254180) cover a signed minimum build, feature rollout boundaries and isolated refresh messages. Desktop import browses [local PTP services](https://docs.rs/mdns-sd/0.23.1/mdns_sd/) on request. Choosing a record fills the address field before connection.

The [cache and rendering tests](https://github.com/cute-rui/Z-nsh/actions/runs/50637987308/job/156251459709) cover a preview location change during background work. The [diagnostics fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50638316299/job/156252495847) checks startup summary fields and redirect refusal.

The [camera transaction tests](https://github.com/cute-rui/Z-nsh/actions/runs/50637447784/job/156249806039) exercise three-shot brackets, stale completion events, cancellation and compensation restoration. The same job covers all four built-in neutral ramps, profile collision handling and local cleanup against upload digests.

The [Android USB host](https://developer.android.com/develop/connectivity/usb/host) bridge filters still-image interfaces and limits [bulk transfer blocks](https://developer.android.com/reference/android/hardware/usb/UsbDeviceConnection) to 16 KiB. The [vendor operation tests](https://github.com/cute-rui/Z-nsh/actions/runs/50618770698/job/156191400127) exercise simulated camera replies. Card write and Nikon operation IDs follow the [PTP operation definitions](https://github.com/gphoto/libgphoto2/blob/master/camlibs/ptp2/ptp.h). Touch mapping checks the geometry of a [recognized live view header](https://github.com/deas/dslrdashboard/blob/master/DslrDashboard/src/com/dslr/dashboard/PtpLiveViewObject.java). Rating rules use [MTP object properties](https://github.com/libmtp/libmtp/blob/master/src/ptp.h) with [Windows rating ranges](https://learn.microsoft.com/en-us/windows/win32/properties/props-system-rating). Test those conventions on the target camera before relying on them.

The catalog worker prioritizes visible thumbnails over optional two-size preview preparation. The [catalog-scale job](https://github.com/cute-rui/Z-nsh/actions/runs/50623979427/job/156207686944) records debug timings on the CI runner for 10,000 small generated JPEG files and 90,000 extra metadata rows for search. In this run the 32 × 24 JPEG workload completed in 68.97 seconds. Reading 48 cached thumbnails at reopen took 37 ms. Search took 196 ms. Use physical 24 MP photos and a display to measure full-resolution editing and UI targets.

The [Android 15 emulator](https://github.com/cute-rui/Z-nsh/actions/runs/50634081898/job/156239255614) reported 516 ms cold and 34 ms hot. Its [ARM64 bundle](https://github.com/cute-rui/Z-nsh/actions/runs/50634081898/job/156239255590) was 47,499,668 bytes with a disposable signing key. The [first Linux window capture](https://github.com/cute-rui/Z-nsh/actions/runs/50634081898/job/156239255857) exposed a 390-point default window. The [corrected launch](https://github.com/cute-rui/Z-nsh/actions/runs/50637268970/job/156249249464) produced a 1280 × 800 image at 1× and a 2560 × 1600 image at 2×. The first window appeared in 1,514 ms.

App Q1 uses [Perfetto startup and frame timing](https://perfetto.dev/docs/analysis/stdlib-docs#android-startup-time_to_display) on the Android 15 emulator. The `android-launch` report preserves Android's launch state and wait time separately. A wait time with unknown launch state cannot establish hot startup latency. CI requires a measured cold and hot launch with a drawn frame. The 2.5 s cold and 800 ms hot targets still require a midrange phone.

Both home screens now operate on selected libraries. Android camera actions require a connection. Automatic connection and download rules are opt-in. GitHub Actions creates temporary images and a loopback camera with no physical hardware. A successful build does not establish camera compatibility or the product performance targets.

Areas without implementation evidence above remain open, including external integrations, production update distribution, device firmware installation, physical USB capture trials on phones without an external Camera2 provider and provider-specific account flows. The review groups below retain the complete scope.

Android N6 offers a one-time [system folder grant](https://developer.android.com/training/data-storage/shared/documents-files) for media retention before the user clears private storage. It skips hidden state, symbolic links and settings, caps the plan at 100,000 files and verifies every copy by reading it back. An interrupted copy never triggers uninstall. Verify the target document provider, app-data removal and key revocation on a device.

The [Windows launch and upgrade trial](https://github.com/cute-rui/Z-nsh/actions/runs/50641366459/job/156262078589) recorded a first window in 350 ms. The [thumbnail and updater checks](https://github.com/cute-rui/Z-nsh/actions/runs/50646145829/job/156277102525) exercise COM activation, corrupt input, scaling, third-party ownership after upgrade, uninstall and simulated rollback. Use a physical system to verify Explorer policy and OEM RAW codecs.

The [linear RAW experiment](imaging.md#linear-raw-feasibility-study) with [synthetic Bayer targets](https://github.com/cute-rui/Z-nsh/actions/runs/50645654100/job/156275544336) recorded 1.5313% full RMSE and 36.30 dB PSNR, below the quality target. The encoded fixture is an identity mapping. Neither path establishes camera accuracy. Keep the release gate and default converter unchanged pending physical measurements.

The [single-camera throughput fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50646145829/job/156277102319) transferred 64 MiB in 0.589 seconds (113.95 MB/s) including the transfer queue, disk synchronization, journal and hash verification. The transport used Linux loopback. Q4 still requires a Wi-Fi 5 camera. [Android media-retention planning](https://github.com/cute-rui/Z-nsh/actions/runs/50645262181/job/156274311101) and [application launch](https://github.com/cute-rui/Z-nsh/actions/runs/50645262181/job/156274311367) use disposable data.

The [stalled PTP/IP preview](https://github.com/cute-rui/Z-nsh/actions/runs/50646873898/job/156279361636) delivered a small JPEG to the controller in 2.07 ms and replaced a stalled connection in 1.006 seconds. These timings exclude camera exposure, real radio congestion and screen presentation. The same runner measured 40.99 MB/s in a repeat transfer. For Android Q2, CI samples [frame timing and process memory](https://developer.android.com/tools/dumpsys) during four scroll gestures on the first page of a 1,000-item library. An [Android 15 run](https://github.com/cute-rui/Z-nsh/actions/runs/50646392482/job/156277853198) reached 57.97 rendered fps with peak sampled PSS of 66.13 MiB before responsive grid sizing. Q6 counts opt-in Android process exits. Fleet session and ANR rates still require launch data.

[Copying, moving and renaming groups](imaging.md#copying-moving-and-renaming-groups) uses the studio worker on both products. The [group operation tests](https://github.com/cute-rui/Z-nsh/actions/runs/50647786082/job/156282203186) cover an interrupted group, independent copy, album membership and undo following a move.

The [two-column gallery and media retention checks](https://github.com/cute-rui/Z-nsh/actions/runs/50648658952/job/156284941768) reported 58.98 rendered fps, 68.16 MiB peak sampled PSS, 580 ms cold start and 35 ms hot resume in the Android 15 emulator. The same job checked opt-in process-exit accounting. The [palette and translation checks](https://github.com/cute-rui/Z-nsh/actions/runs/50651924612/job/156295192016) cover static control labels and selected text and background combinations in eight themes. The minimum measured contrast ratio was 5.14 to 1.

The [720p synthetic JPEG fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50650981675/job/156292250118) measured median full-frame look application in 6.40 ms and JPEG-to-UI preparation in 20.48 ms, down from [42.83 ms and 56.63 ms](https://github.com/cute-rui/Z-nsh/actions/runs/50650206236/job/156289822416). [Interpolation checks](https://github.com/cute-rui/Z-nsh/actions/runs/50650981675/job/156292249427) compare the 8-bit monitor path with the 16-bit reference. These Linux timings exclude network transit, display and real camera buffering.

[File delivery tests](https://github.com/cute-rui/Z-nsh/actions/runs/50651270471/job/156293141052) exercise SFTP and explicit FTPS directly and via HTTP CONNECT and SOCKS5. They count SSH discovery and transfer connections, check the FTPS passive channel, reject a changed SSH key and compare original bytes with the uploaded files.

The [encrypted sync fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50653219236/job/156299259499) used 1,000 tiny media objects and one sidecar, two directories and in-memory transports. The debug build wrote eight batches of upload identifiers before their transfers. Importing metadata on a second device took 6.51 seconds. Reopening the client with an unchanged checkout took 352 ms and one new rating took 357 ms. An independent case checks reuse of the same object names across an interrupted batch. The cache only accepts the previously verified ciphertext for the matching record ID after authenticating the vault header.

The [camera session fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50653460956/job/156300017219) verifies group preset review, an ISO change on a second body, rejection of a repeated confirmation and exclusive access during a parallel transfer. These are PTP/IP simulations. Model-specific manufacturer controls and the 95% success criterion on physical bodies are outstanding.

The [Android 15 instrumentation job](https://github.com/cute-rui/Z-nsh/actions/runs/50652612368/job/156297348206) verified Room rollback and reopen with 32,000 receipts, the installed interval service type, the notification stop action, and navigation bounds on the nine-button layout. The run used a synthetic queue and no physical shutter. The [desktop batch fixture](https://github.com/cute-rui/Z-nsh/actions/runs/50654241044/job/156302414143) pasted 100 adjustments in 71 ms and exported 10,000 selected rows in 142 ms while preserving input order. Its 10,000 JPEG index and two preview sizes took 49.87 seconds.

The [camera card check](https://github.com/cute-rui/Z-nsh/actions/runs/50655950870/job/156307792760) exercises an optional session index, siblings separated by a page boundary, stale handles and directory changes. Quick browsing is still page-local. The [Android 15 run](https://github.com/cute-rui/Z-nsh/actions/runs/50653893876/job/156301473374) includes the Cloud entry. It uses a temporary library.

[Desktop task tracking](https://github.com/cute-rui/Z-nsh/actions/runs/50654699532/job/156303854279) covers waiting, running and completed catalog operations alongside upload and export workers. The desktop [edit inbox](imaging.md#recovering-a-queued-edit-on-desktop) offers review after an interruption while the catalog worker is busy. A separate test process exits while another write holds the database. Recovery rechecks the current source and sidecar. Copies, moves and renames require a fresh review of the original plan. Imports restore only the form. Undo and redo require a new request.

The [upload bandwidth test](https://github.com/cute-rui/Z-nsh/actions/runs/50657008159/job/156311094691) measured two simultaneous payloads at 254.48 KiB/s with individual limits and 255.02 KiB/s with a shared limit. Both cases target 256 KiB/s combined. The fixture restarts the queue to verify the saved limits. It excludes wireless congestion, carrier overhead and the separate sync worker. The same run passed the forced-exit edit recovery test.

The [100 MP Bayer DNG baseline](https://github.com/cute-rui/Z-nsh/actions/runs/50675718929/job/156369686112) used 1.235 GB peak sampled resident memory across the catalog and RAW helper. Before reusing the [prepared working image](imaging.md#large-raw-files-on-desktop), the initial 2048-pixel preview took 8.61 s, editing took 7.86 s and cached reopen took 8 ms. Inspecting the full image took 28.68 s. These measurements use synthetic uncompressed strips on Linux.

The [catalog and provider run](https://github.com/cute-rui/Z-nsh/actions/runs/50662348677/job/156327747790) covers version restore across restart, batch rejection on a missing saved version, RAW and JPEG history after rename and a concurrent file appearing at a download destination. It transfers a 34,603,131-byte video through authenticated WebDAV and S3, reopens the receiving library with a partial file, verifies offline availability and installs a complete checkpoint after the remote copy becomes unavailable. These are local services on the CI runner. The first large transfer [exposed an S3 response incompatibility](https://github.com/cute-rui/Z-nsh/actions/runs/50661490951/job/156325080941).

The [offline recovery and live transfer run](https://github.com/cute-rui/Z-nsh/actions/runs/50669086087/job/156348762808) reopened a disconnected library after the 30-day cloud trash period. It checked local recovery, concurrent edits, excluded originals and invalidated deletion requests. A private keyring session rejected two mismatched vaults and kept the previous connection. In that same session one on-demand video transfer stopped twice, once on user pause and once on simulated Wi-Fi loss. Both HTTP range requests resumed at the saved length. The fixture compares the installed file with its source. The bandwidth fixture measured 255.12 and 251.56 KiB/s combined over two 1 MiB uploads for a target of 256 KiB/s, including connection setup and persistence.

The [Git and media provider checks](https://github.com/cute-rui/Z-nsh/actions/runs/50669930137/job/156351443885) compared every byte of a 4,296,016,032-byte object on each authenticated loopback service. WebDAV staged and moved the object. S3 used multipart upload. Both resumed a sparse local file from byte 4,294,967,333. The resumed file matched the source without rewriting the sparse prefix. The Git check includes cumulative snapshot limits for fresh devices. ExifTool independently read all eight IPTC creator contact fields. The catalog test checks contact-only records in the IPTC filter before and after scanning.

The [profile load measurement](https://github.com/cute-rui/Z-nsh/actions/runs/50662348677/job/156327748274) recorded a median of 20.46 ms across five uncached decodes on a Linux release runner, with 1,650,430 bytes allocated for the transform and its tables. The default 65³ grid and optional 33³ grid use the same preview and export pipeline. The [synthetic Android DNG check](https://github.com/cute-rui/Z-nsh/actions/runs/50660837005/job/156323004742) exercises read bounds, gray levels and channel ordering without a device. The camera reference requirement still applies.

[Incremental appearance packs](../README.md) preserve unmodified translations, icon overrides and accent settings. Only [allowlisted labels and photographic terms](../apps/sync-panel/Resources.ts) can be changed by an unsigned pack. Permission, credential and removal prompts stay bundled.

## Review groups

Read each row as a suggested vertical slice. Combine related rows when one implementation serves them. Each slice includes the data contract, both applicable user entry points, bounded branch tests and evidence from CI. The group numbers organize the backlog and carry no completion claim.

| Product | Priority | Group | Requirements |
|---|---|---|---|
| Shared | P0 | 1 | X1, X2, X5, X6 |
| Shared | P0 | 2 | X3, X4 |
| Shared | P0 | 3 | X7, X8, X9 |
| Shared | P0 | 4 | X10, X11, X12 |
| Desktop | P0 | 1 | D0, I1, I2, V1 |
| Desktop | P0 | 2 | D1, D2, D3, D4 |
| Desktop | P0 | 3 | K1, K2, K3, K4, K5 |
| Desktop | P0 | 4 | W1, W2, W3 |
| Desktop | P0 | 5 | E3, E4, E8 |
| Desktop | P0 | 6 | A1, A2, A3, A7, R1 |
| Desktop | P0 | 7 | A5, A9, A10 |
| Desktop | P0 | 8 | B1, B2 |
| Desktop | P0 | 9 | C1, C2, C6 |
| Desktop | P0 | 10 | Q1, Q3, Q5 |
| Desktop | P0 | 11 | K6, K7 |
| Desktop | P0 | 12 | I4, I5, T5 |
| Desktop | P0 | 13 | E1, E2 |
| Desktop | P0 | 14 | F1, F2 |
| Desktop | P0 | 15 | G1, G2 |
| Desktop | P0 | 16 | G5, G6, G7 |
| Desktop | P0 | 17 | J1, J2 |
| Desktop | P0 | 18 | C9, E9, R3 |
| Desktop | P0 | 19 | L1, L2 |
| Desktop | P0 | 20 | M1 |
| Desktop | P0 | 21 | T1, T2, T3, T4 |
| Desktop | P0 | 22 | C10, U1, U3, U4 |
| Desktop | P0 | 23 | U2, S4 |
| Desktop | P0 | 24 | S1, S2, V2, V3 |
| Desktop | P1 | 1 | A4, A6, A8 |
| Desktop | P1 | 2 | B3, B4, B5, B6, B8 |
| Desktop | P1 | 3 | C3, C4, C5, C8, R2 |
| Desktop | P1 | 4 | D5, D6 |
| Desktop | P1 | 5 | E5, E6, E7, E10 |
| Desktop | P1 | 6 | F3, F6 |
| Desktop | P1 | 7 | G3, G4, G8 |
| Desktop | P1 | 8 | H1, H2, H3, H4, U5 |
| Desktop | P1 | 9 | I3, Q2 |
| Desktop | P1 | 10 | J3, J4, J5, J7, R4 |
| Desktop | P1 | 11 | L3, L4, W4 |
| Desktop | P1 | 12 | M2, M3, N1 |
| Desktop | P1 | 13 | O1, O2, O6, V4 |
| Desktop | P1 | 14 | P1, P2, P5, P6, V5 |
| Desktop | P1 | 15 | S3, S5, T6 |
| Desktop | P2 | 1 | B7, B9 |
| Desktop | P2 | 2 | C7, J6 |
| Desktop | P2 | 3 | D7, W5 |
| Desktop | P2 | 4 | F4, F5, H5 |
| Desktop | P2 | 5 | H6, I6 |
| Desktop | P2 | 6 | L5, L6, Q4 |
| Desktop | P2 | 7 | M4, M5 |
| Desktop | P2 | 8 | N2, N3 |
| Desktop | P2 | 9 | O3, O4, O5 |
| Desktop | P2 | 10 | P3, P4, P7 |
| Desktop | P2 | 11 | R5 |
| App | P0 | 1 | K1, K2, K3 |
| App | P0 | 2 | N1, N2, P4, P5 |
| App | P0 | 3 | A1, A2, I6 |
| App | P0 | 4 | A3, A4, A7, A8, P2 |
| App | P0 | 5 | B1, B2, B3 |
| App | P0 | 6 | C1, Q3 |
| App | P0 | 7 | C2, C3, C4, C5, C6 |
| App | P0 | 8 | D1, D2, D3, F1, Q2 |
| App | P0 | 9 | D4, D5 |
| App | P0 | 10 | G1 |
| App | P0 | 11 | E1, E2, E3, J1, J2 |
| App | P0 | 12 | E4, E5, E7, H5, H6 |
| App | P0 | 13 | H1, H3, P1 |
| App | P0 | 14 | H2 |
| App | P0 | 15 | L1, L3, P6, Q6 |
| App | P0 | 16 | I2, M1, P3 |
| App | P0 | 17 | O1, O2, Q1 |
| App | P1 | 1 | A5, A6, B4 |
| App | P1 | 2 | B5, B6, B7, Q4 |
| App | P1 | 3 | C7, C8, C10 |
| App | P1 | 4 | D6, D7, D9, K4 |
| App | P1 | 5 | E6, E8, H7 |
| App | P1 | 6 | F2, F3, F4, F5, F7 |
| App | P1 | 7 | G2, G5 |
| App | P1 | 8 | H4, H8, H10 |
| App | P1 | 9 | I1, I3, I4, I5 |
| App | P1 | 10 | J3, M3 |
| App | P1 | 11 | L2, L4, N3, N4, N5 |
| App | P1 | 12 | O3, O4, O5, Q5 |
| App | P2 | 1 | C9, C11, C12 |
| App | P2 | 2 | D8, G4 |
| App | P2 | 3 | F6, G3, G6 |
| App | P2 | 4 | H9 |
| App | P2 | 5 | J4, L5 |
| App | P2 | 6 | K5, N6 |
| App | P2 | 7 | M2, M4 |
