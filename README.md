# Z-nsh

The Android camera companion and desktop imaging workstation share Rust library code and a [Native Shell](https://nsh.dev) interface. Use the same local library directory for the application and **Cloud sync**. Each device can have a different absolute path.

## Workstation

Open an existing folder by absolute path. **Refresh** indexes changes made outside the app. Choose **Import** for a mounted card, an optional backup volume, date or camera folders and a filename template. Originals with the same base name share one sequence number. Matching content is skipped and name collisions receive a suffix.

**Multi-select** applies ratings, color labels, protection, adjustments or metadata to the selection. Same-directory RAW and JPEG pairs share one edit history. **View / Compare** shows up to four pictures. The viewer and batch exporter use the same RGB16 renderer. JPEG, TIFF, PNG, BMP and WebP support development. Desktop packages include the [nxraw process](crates/nx-raw/README.md) for supported RAW files. Other indexed formats may only have metadata. Use **Tasks** to retry an export or save a failure list.

The hidden `.znsh/` directory contains the local index, preview cache, job records and import report. Sidecars, presets and albums stay outside the cache. Keep the index if you need local undo history. See [imaging and calibration](docs/imaging.md) for file conventions.

## Camera companion

Choose a writable folder in **Settings**. On Android the initial location is the app's Library directory. **Nearby** can list BLE cameras, read device information, request a camera Wi-Fi network or resolve PTP services. Allow the requested permissions only for the features you use. For manual connection, enable network control on the camera, join its Wi-Fi and enter its IP address and PTP port in **Cameras**. Confirm the device on the camera when required.

**Remote** exposes standard controls reported by the connected camera. **Card** lists camera objects. Use **Tasks** for pause, resume and retries, then open **Library** to edit or rate downloads. A verified copy is published only after its saved chunks match their receipts. The receipt verifies local integrity and cannot attest to the original on the card. The companion does not implement a manufacturer-specific authentication exchange. Use the camera's own pairing procedure for models that require one.

The PR workflow assembles the radio library with `apps/companion/android/prepare.py` before packaging. It uses JDK 17 and Android SDK platform 35 or newer. The generated AAR is excluded from version control.

## Connect a private library

1. Open **Cloud sync → Connect storage**. Select a dedicated local library folder. Enter the HTTPS URL of a private Git repository, a username and a repository-scoped access token with read and write access. Reserve an unused branch such as `znsh-sync`.
2. Leave original storage off, or configure a private S3 bucket or WebDAV folder. Use the same endpoint, bucket and prefix on every device. S3 accepts both path and virtual-host addressing.
3. On the first device, generate a recovery key. Save it privately before creating the library. On another device, enter the key or select its QR image, then connect to the existing branch. Credentials stay in the system keyring. Unlock Secret Service on Linux before connecting.
4. Edit a relative photo path in the library panel. Same-directory RAW and JPEG pairs share one XMP sidecar. Labels are integers from 0 through 9. The sync worker also picks up `.nxa` presets and JSON documents under `albums/`, `settings/` and `presets/`.
5. Choose **On demand** or **Always offline** for each folder that should upload originals. Leaving the folder blank applies the choice to the whole library. New devices receive catalog entries first and can download individual files. Android starts media transfers on Wi-Fi.

**Privacy** — Git receives age-encrypted records. Originals and videos retain their original bytes, including location metadata. Restrict access to media storage. Do not put passwords, local filesystem paths or access tokens in portable settings. A lost key cannot be reconstructed from Git.

## Recovery and verification

Sync runs while the app is open. **Sync now** retries interrupted work. **Remove local copy** checks the remote bytes before eviction. **Move to trash** propagates an explicit deletion. Restore from the trash or confirm permanent cleanup after 30 days. Git retains encrypted history. Concurrent field edits merge when possible and conflicting versions remain available as separate entries.

See the [product specs](spec/README.md), [delivery map](docs/implementation-status.md) and [review guidelines](docs/agent-guidelines.md). The [PR workflow](.github/workflows/ci.yml) builds the workspace and Android extension and exercises Rust, isolated storage fixtures and both application UIs. Release publishing stays restricted to main.
