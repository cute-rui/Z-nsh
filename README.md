# Z-nsh

The Android camera companion and desktop imaging workstation share Rust library code and a [Native Shell](https://nsh.dev) interface. Use the same local library directory for the application and **Cloud sync**. Each device can have a different absolute path.

## Workstation

The PR builds include Windows x64, Linux x64 and macOS for Apple silicon. Keep the helpers together with the application. The macOS CI build uses ad hoc signatures for testing. Distribution requires a publisher identity and notarization.

Use **Folders → Browse…** or enter an existing folder by absolute path. [Opening files and pairing devices](docs/device-entry.md) covers Windows Explorer, COM automation and direct camera import. **Refresh** indexes changes made outside the app. Choose **Import → Find mounted cards** or enter a folder. The import plan accepts a verified backup volume, folder tokens `{date}`, `{camera}` and `{card}`, a filename template and an optional initial adjustment set. Originals with the same base name share one sequence number.

Matching content is skipped. A different file at the same path receives a suffix by default. **Skip** skips the entire group. **Replace** requires confirmation, a verified staged copy and an indexed original. It moves the previous original to local trash. Protection, conflicting sidecars and backup collisions prevent replacement. You can open the first imported folder or review uploads in groups of 32. Save a copy of the latest import report to a new JSON file.

Use **Pause indexing** and **Resume indexing** to browse while a [large library opens](docs/imaging.md#opening-large-folders). **Cache → Rebuild index** rereads metadata and refreshes previews on demand.

**Watch this folder** checks the selected directory every two seconds while idle and reindexes that directory after an entry change. Use **Refresh** for edits made in place, nested folders, or a full scan. In the grid, **Sequence** groups nearby exposures. Choose **Set as cover** to pin a representative exposure. The edit scope defaults to the selection. Switch to **Cover** or **Sequence** to edit the representative or the entire group.

**Cache → Prepare library previews** fills both preview sizes while you browse. The current page has priority. Stop preparation at any time. A later run reuses cached images within the configured limit. Unsupported files are counted as skipped.

**Multi-select** applies ratings, color labels, protection, adjustments or metadata to the selection. Same-directory RAW and JPEG pairs share one edit history. **View / Compare** shows up to four pictures. The viewer and batch exporter use the same RGB16 renderer. JPEG, TIFF, PNG, BMP and WebP support development. Desktop packages include the [nxraw process](crates/nx-raw/README.md) for supported RAW files. Other indexed formats may only have metadata. Continue browsing during batch export. Each desktop job sends its own settings snapshot to the bundled nxexport process. **Tasks** shows the destination, progress and throughput. Cancel a batch, resume queued files after restart, retry a failed file or save the failure list. Android renders on a background thread in the app.

**Edit → Curves** offers up to 16 movable points on each of the composite, red, green and blue curves. Use the input and output controls for single-step changes. Save the result under **Presets**. **Info** groups EXIF by camera, optics, exposure, rendering and location. Choose visible fields, arrange them and save the settings for this library.

**Tasks → Library tasks** shows the waiting and active catalog operations, plus the twelve most recent results for this session. Remove an operation before it starts. Catalog mutations run in order, alongside the independent export, preview and upload workers. Changes already in the sidecar journal and export jobs survive restart. Waiting metadata changes, adjustments, file operations and import forms have a [reviewable recovery draft](docs/imaging.md#recovering-a-queued-edit-on-desktop) after staging. Other waiting commands are session-only. Elapsed time and rates count processed items, including unchanged selections.

**Export → Batch recipes** saves adjustments and style from one photo with the filename template and output options. Choose selected photos or all matching files across pages, up to 10,000 at a time. Review the count, destination, metadata and first and last filenames before starting. The recipe replaces the adjustment and style settings on the exported copies. Each photo keeps its own orientation, crop and metadata. Recipes sync as presets. The destination directory stays on this device.

**Print** previews the first page and saves a PDF for the system print dialog. **Show** presents photos on the current page. **Video** uses system playback support. Use [FFprobe indexing](docs/imaging.md#video-frames) for variable-rate stepping. Frame and clip export require a trusted, locally installed FFmpeg executable. A stream copy may start at an earlier keyframe.

**Settings** controls the interface language, spacing and shortcut assignments. The language options are English, Chinese and Japanese. Some technical controls and error messages remain in English. Save settings to share preferences through the library. Avoid absolute paths in portable files. Choose **Info** for reusable metadata templates and CSV or TXT exports.

**Tools** lets you choose installed desktop programs by absolute path. Review the exact executable and file arguments before launch. **Original files** passes the original paths directly, so the other program may change those files. **TIFF copy** develops a new file before launch. Program paths are stored only when you select **Remember on this device**. Transfer and tethering launches enable folder monitoring.

The hidden `.znsh/` directory contains the local index, preview cache, job records and import report. Sidecars, presets and albums stay outside the cache. Keep the index if you need local undo history. See [imaging and calibration](docs/imaging.md) for file conventions.

## Camera companion

Choose a writable folder in **Settings**. On Android the initial location is the app's Library directory. **Nearby** can list BLE cameras, read device information, request a camera Wi-Fi network or resolve PTP services. Allow the requested permissions only for the features you use. For manual connection, enable network control on the camera, join its Wi-Fi and enter its IP address and PTP port in **Cameras**. Confirm the device on the camera when required.

Exchange local camera addresses in **Nearby** with a [camera QR code or NFC tag](docs/device-entry.md#android). Verify the suggested values before connecting.

For [USB video monitoring](docs/imaging.md#external-video-on-android), open **Remote → Find external cameras**. Use a system camera or grant access to an MJPEG or YUY2 USB capture device and choose **Start direct USB video**. Direct video also works on USB host phones without an external Camera2 provider.

For a wired session, attach a camera in PTP mode to a USB host-capable phone. Choose **Nearby → Refresh USB**, grant access to the selected camera, refresh and choose **Connect USB**. After reattaching a cable, select the device again if its USB address changed. The **Wi-Fi only** rule excludes USB transfers. Switch it off for automatic downloads over USB.

After connecting manually, **Auto-connect on Wi-Fi** can remember one camera for this device and library. It attempts the saved address when Wi-Fi becomes available while the app is running. Only enable it on trusted networks. **Settings → Automatic downloads** saves a rule per camera. Enabling a rule inspects existing files as well as newly added files. The date range uses the camera's local calendar. A minimum rating requires a readable MTP rating. **Pause** halts transfers. Turning a rule off stops new matches and keeps the existing queue.

**Remote** exposes standard controls reported by the connected camera. On Nikon cameras that advertise the matching operations, **Start live view** displays the camera JPEG stream. A compatible frame header also enables touch focus. The grid affects the display only. Downloads wait until the view closes. The recording timer measures elapsed time since acknowledgement. If the connection drops while recording, check the camera before continuing. Only the preview can restart automatically.

For a sequence of two or more photos, **Keep shooting in background** on Android 8+ starts a [connected-device foreground service](https://developer.android.com/develop/background-work/services/fgs/service-types#connected-device). This opt-in mode requires notifications. A timed CPU wake lock renews while the camera controller is active and drawing power. Use **Stop** in the camera notification or the app to stop future triggers. A command already on its way to the camera can still take a photo. A lost connection, shutter error, task removal or process exit ends the sequence. It never resumes automatically. Device power policies can still affect timing. The battery settings button opens system controls without requesting an exemption.

To apply a preset to several bodies, choose **Remote → Apply to saved cameras**. Select up to eight registered cameras of the same model with known serial numbers. Other bodies must be reachable over Wi-Fi. Stop shooting and recording first. Review the controls, serial numbers and endpoints before confirming. The app checks each device and reports verified changes separately. Stopping takes effect between cameras. Previously completed bodies retain their changes.

Under **Remote**, save the current controls to a preset for the connected make and model. These files are portable under `presets/camera/`. Applying a preset checks supported values before the first write. Check the camera if a partial write cannot be restored. **Sync camera clock** copies local time and preserves the camera's time zone format. The connection report omits the network address and serial number. Missed heartbeat counts measure unanswered PTP probes.

Live view includes [five N-Log and eight Log3G10 display looks](docs/imaging.md#log-preview-looks), a luminance histogram, 95% zebra stripes, false color, focus peaking and an optional library-relative RGB `.cube` lookup table. **Split LUT** shows the original left half beside the transformed right half. Freeze a frame to save its JPEG in **Monitor**. Display effects never change a camera setting. Choose **Add LUT to edits** separately in **Library** to use the same RGB transform for exports.

**Card** lists camera objects. Use **Tasks** for pause, resume and retries, then open **Library** to edit or rate downloads. A verified copy is published only after its saved chunks match their receipts. The receipt verifies local integrity and cannot attest to the original on the card. The companion does not implement a manufacturer-specific authentication exchange. Use the camera's own pairing procedure for models that require one.

**Library → Choose photos** opens the system picker. **Files or SD card** opens the system document selector. Choose up to 250 files with distinct names. Confirm the count and destination to copy them to **Pictures/Imported**. Cancel to discard staged copies. The app requires free space for staging and import. Synced folders keep their configured upload policy. Compatible Android devices can preview HEIF and export JPEG copies. System-decoded images use sRGB and the original remains unchanged.

Switch between **Card**, **Library** and **Cloud** to browse the connected camera, local index or last synchronized media list. The cloud list is available when both panels point to the same library. Search or filter online-only media, then download an original or locate its name locally. On the current card page, one RAW and one JPEG with the same stem, storage ID and parent folder share a tile. Select both, just the JPEG, or an individual filename. Choose [Group entire card](docs/device-entry.md#matching-files-on-a-camera-card) to match pairs split across pages. Ambiguous matches remain separate. Card protection and permanent deletion operate on a single selected file.

Camera files go under `Pictures/Z-nsh/<camera>/<date>` inside the selected library. Dates that cannot be read use `Undated`. In **Library**, select images to adjust geometry, apply an automatic correction or a preset, rank comparable frames by sharpness, preview metadata templates or export JPEG copies. Use **View / Compare → Full screen** on a single image to pinch, pan, double-tap, display EXIF or swipe between photos on this page. The app stores the default library in private app storage. Back up any originals you need to keep before uninstalling.

The **Location** section in the library requests a single reading. Review the coordinates and accuracy before saving to the selected sidecars. **Remove sidecar location** leaves any GPS embedded in the original file intact.

The PR workflow assembles the radio library with `apps/companion/android/prepare.py` before packaging. It uses JDK 17, Maven and Android SDK platform 35 or newer. The [camera store](docs/device-entry.md#android-camera-state) uses Room 2.6.1. Maven resolves the runtime and annotation processor separately from Google Maven and Maven Central. The generated AAR is excluded from version control.

## Appearance and navigation

In **Settings**, choose a light, dark or system theme. **High contrast** takes priority over custom accents and hides optional icons. **Load appearance pack** reads local JSON and shows the changes before applying them. Try [the Indigo sample](examples/indigo.json). Use **Remove pack** to restore the bundled text and colors.

A version 1 pack can specify a name, the Sea, Indigo or Amber accent, partial translations for English, 中文 and 日本語 and local icons. Choose **Merge changes** to keep the existing accent, icons and translations for any keys absent from the new pack, or **Replace pack** to start from the built-in defaults. The combined pack must fit the same limit. Only [listed navigation, editing and photographic terms](apps/sync-panel/Resources.ts) can change. A pack cannot change permission, credential or deletion prompts. Map individual labels under `icons` to base64 PNG data without a URL prefix. Use square 8-bit RGB or RGBA icons from 16 through 128 pixels, up to 32 KiB encoded per icon and 512 KiB for the pack. The pack stays on the current device.

In desktop views, use a touchpad pinch or Control plus wheel to magnify around the pointer. Two-finger scrolling pans the image. The comparison views share the same motion. Active brush and point tools reserve the pointer for placing marks.

On Android 8 and later, open the indexed library and go to **Settings → Before uninstalling → Keep media outside this app**. Download any online-only items first. Review the count and size, then select a trusted destination with the system folder picker. Copies include embedded location data. The app reads the copies back and checks their SHA-256 digests. Hidden folders, trash, sidecars, presets and connection details are excluded. Back up the recovery key separately. Check the completion count before clearing app storage or uninstalling. Interrupted copies may leave a partial folder.

## Protect and restore files

In **Library** on Android or **Edit** on desktop, select one original and choose **Move to local trash**. Confirm its path. Protection applies to both members of a shared pair. The other original and shared sidecar remain in place. **Local trash** restores the verified file to its original path when free. A local move keeps the bytes in the library and does not send a remote deletion. Offline media policies may download another copy. Use **Cloud sync → Move to trash** to propagate a recoverable deletion across devices.

If a device misses the entire cloud trash window, the next sync keeps its remaining managed originals and sidecars in **Local trash**. Offline changes also appear as conflict copies. Folders with original sync disabled keep their files in place. On re-enabling, the app checks their last known content before publishing anything. Restoring a local copy is deliberate and can upload that file again. A newer file at the destination blocks restoration.

**Card** shows protection and deletion controls only when the connected camera reports support. Select one file. Check the displayed name before confirming permanent deletion. A lost response requires a manual card refresh.

## Deliver originals

In either library select files, then open **Tasks → Upload originals**. Review the host and file list before starting. This is a separate delivery queue. It sends the original bytes with any embedded EXIF and GPS over the current network. A presigned PUT can replace the object named by the URL. Use a fresh URL for each object. Enter the exact signed content type if applicable.

A multipart POST endpoint must accept a field named `file` and honor `Idempotency-Key` across retries. Choose a [tus 1.0 collection](https://tus.io/protocols/resumable-upload) with Creation support for resumable uploads. Resource URLs must be same-origin. A network failure, HTTP 408, 429 or 5xx schedules up to four retries. Ordinary PUT and form transfers restart from byte zero. A tus retry checks the remote length and offset before sending more data.

When syncing originals to S3, select a downloaded, synced original and use **Review link**. Confirm the duration and the extra upload. This stores an independent plaintext copy including embedded EXIF and GPS under the managed `znsh/shares/` prefix. Anyone with the [presigned GET URL](https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html) can retrieve the copy until expiry, credential expiry or revocation. Select the displayed URL to copy it. It hides after one minute. **Show link** keeps the existing deadline. **Revoke link** removes the sharing copy. It cannot recall files already downloaded.

Manage and revoke links on the device that created them before disconnecting. Receipts live in its encrypted local state. Expired copies are cleaned up on later syncs with that S3 location. Configure bucket lifecycle cleanup for abandoned copies, incomplete multipart uploads and previous versions as appropriate. Storage and data transfer charges may apply.

Use [Cloud delivery](docs/cloud-delivery.md) for cooperating services that sign individual parts, accept upload receipts and return a finished photo or video page.

For a provider with public OAuth clients, enter the HTTPS upload URL first. Choose **Use OAuth account**, enter the issuer, client ID and scopes, and check the displayed destination before opening the system browser. The provider must expose [authorization server metadata](https://www.rfc-editor.org/rfc/rfc8414) or OpenID configuration. Desktop supports [PKCE](https://www.rfc-editor.org/rfc/rfc7636) with a [loopback redirect](https://www.rfc-editor.org/rfc/rfc8252) at `http://127.0.0.1:<ephemeral-port>/callback`. Both apps support the [device grant](https://www.rfc-editor.org/rfc/rfc8628). Only approve codes you requested.

A single upload account per app is bound to the reviewed HTTPS origin. Tokens stay in the system keyring. A provider-issued refresh token can renew expiring access before a transfer. Sign out clears the local account. Stop active uploads first, since requests already in flight can still finish. For remote revocation, use the provider's account controls.

HTTPS, SFTP and explicit FTPS delivery accept an optional proxy address such as `http://proxy.example:3128` or `socks5://127.0.0.1:1080`. Use a host name or IPv4 address and port without credentials. The proxy can see destination names, ports and traffic volume. Verify the SFTP fingerprint again after a route change. FTPS uses the proxy for both control and passive data connections. The proxy must allow the server’s passive port range. A rejected tunnel stops the upload. Private sync and login flows have independent networking settings.

For HTTPS delivery or explicit FTPS you can require an exact certificate fingerprint in addition to [rustls certificate verification](https://docs.rs/rustls/latest/rustls/client/struct.WebPkiServerVerifier.html). Request the SHA-256 digest of the server's DER leaf certificate from its administrator and enter 64 hexadecimal digits. A second fingerprint separated by a comma allows planned rotation. A renewed certificate with a different digest needs a matching entry before upload.

For **SFTP**, enter the server as `sftp://host:22`, read its fingerprint and confirm the SHA-256 value with the server owner. The first upload pins the key to this server and port in the system keyring. A changed key blocks subsequent uploads. For **Explicit FTPS**, enter `ftps://host:21`. Both the control and passive data connections require TLS. Plain FTP credentials are unsupported.

Both file services accept a relative destination folder. Use `{name}` for the source stem, and supply values for `{camera}` and `{date}` when using those placeholders. Uploads use unique names by default. Only enable **Replace matching names** when the receiving directory permits overwrites. Replacing an existing SFTP file requires the server's POSIX rename extension.

**Save upload limits** remembers the number of workers and the per-transfer or shared rate for this library. Speed changes affect running transfers. A lower concurrency takes effect as active transfers finish. Pause or cancel stops the next read. A request already accepted by the server can still complete. Cancel does not delete a remote file. After a restart, review interrupted jobs and resume them individually. Signed URLs and custom headers remain in the system keyring until completion or cancellation. Replace expired credentials by cancelling the task and starting a new upload.

## Connect a private library

1. Open **Cloud sync**. **Check system keyring** writes a temporary random value, reads it back and checks removal without using your account. Choose **Connect storage**. Select a dedicated local library folder. Enter the HTTPS URL of a private Git repository, a username and a repository-scoped access token with read and write access. Reserve an unused branch such as `znsh-sync`.
2. Leave original storage off, or configure a private S3 bucket or WebDAV folder. Use the same endpoint, bucket and prefix on every device. S3 accepts both path and virtual-host addressing.
3. On the first device, generate a recovery key. Save it privately before creating the library. On another device, enter the key, read a QR image or scan the code on Android, then connect to the existing branch. Credentials stay in the system keyring. Unlock Secret Service on Linux before connecting.
4. Edit a relative photo path in the library panel. Same-directory RAW and JPEG pairs share one XMP sidecar, including across devices that chose different ASCII capitalization for the same stem. If a directory has two matching sidecars, resolve the ambiguity before syncing. Labels are integers from 0 through 9. The sync worker also picks up [adjustment sets](docs/imaging.md#portable-adjustment-sets) in `.nxa` files and JSON documents under `albums/`, `settings/` and `presets/`.
5. Choose **On demand** or **Always offline** for each folder that should upload originals. Leaving the folder blank applies the choice to the whole library. New devices receive catalog entries first and can download individual files. Android starts media transfers on Wi-Fi.

Use [**Portable versions**](docs/imaging.md#editing-and-recovery) to save multiple named edits and restore them on a device with the same originals.

The Git branch has room for up to 100,000 encrypted records and a 128 MiB expanded snapshot, including the encrypted directory and Git object data. Whichever limit is reached first applies. Retained deletion markers count. Original media bytes stay outside Git. Sync checks the complete snapshot before updating the branch. If you approach the limit, start a separate library with its own branch for additional work.

**Library and trash** searches all synced paths. Use **Cloud only**, **Conflicts**, **Cloud trash** or **Deferred transfers** to narrow the list. Incoming edits refresh the local catalog even when no originals were downloaded.

**Privacy** — Git receives age-encrypted records. Originals and videos retain their original bytes, including location metadata. Restrict access to media storage. Do not put passwords, local filesystem paths or access tokens in portable settings. A lost key cannot be reconstructed from Git.

## Updates

**Settings → Signed updates** checks a distributor-configured feed. Builds without an embedded publisher key and endpoint show an unavailable message. Camera firmware is download-only. See [preparing signed updates](docs/updates.md) for build options and verification.

## Data and diagnostics

Open **Privacy** to review the versioned notice. Local diagnostics start disabled. **Errors** records failures and **Activity** includes successful operations. The report holds up to 256 events in memory. It includes OS, architecture, operation categories, timestamps, elapsed time and completion status. A Rust worker panic can leave a timestamp for the next launch. Operating-system crashes and forced termination may leave no timestamp. **Clear report** or **Off** removes the diagnostic history. Acknowledgement can be withdrawn independently of the cloud connection.

Select **Refresh** to inspect a report before saving. Choose a new JSON path on desktop or use the document picker on Android. The complete event list is only sent after you confirm the preview and destination. Library files, the catalog and saved camera settings remain separate from diagnostics.

Reporting requires a publisher-provided HTTPS endpoint in the build variable `ZNSH_DIAGNOSTIC_URL`. The default build has none. A receiving service accepts a JSON POST, returns a 2xx status and must avoid redirects. It can observe the network address. The client sends no account credentials. The separate **Send interruption summaries on restart** switch is off by default and tied to the displayed endpoint. It can send the schema, OS, architecture and interruption timestamp on the next launch. A failed delivery can retry on a later launch. Switching diagnostics off clears that choice.

On Android 11 or later, enable diagnostics and choose **Count crashes and ANRs** to start a local count. Refresh after a subsequent launch. Android [process exit records](https://developer.android.com/reference/android/app/ApplicationExitInfo) can identify Java crashes, native crashes and unresponsive processes terminated by the system. Unknown or missing exits are shown separately and excluded from the rates. The running process is excluded. These counts do not measure all foreground sessions or recovered hangs.

Only a reviewed full report can include the four totals. Automatic restart summaries exclude them. The local marker contains a process ID, start and opt-in times for matching. Turning counting off, withdrawing acknowledgement or disabling diagnostics removes the marker and counts. Clearing the report starts a fresh interval when counting remains enabled.

## Recovery and verification

Choose **Disconnect storage → Remove saved credentials** after backing up the recovery key. This removes the local keyring entry, including the recovery secret. The originals, local library, media objects and repository are preserved. Revoke provider tokens separately at their issuers when needed.

Sync runs while the app is open. **Pause** stops new work and interrupts original transfers between reads. A blocked socket may have to time out. **Resume** uses the saved progress. Android checks Wi-Fi on each foreground poll and defers originals if the network changes. The check does not bind sockets to a network. Downloads you selected are remembered on this device, including across restarts, as long as the cloud object is unchanged. Switching a folder off cancels pending requests in that folder.

**Sync now** retries interrupted work. S3 keeps acknowledged parts of a multipart upload. WebDAV replaces the incomplete staging file before publishing it with MOVE. An interrupted download resumes from its saved offset when the server supports ranges. If the bytes arrived before the application stopped, the next download checks their length and SHA-256 against the encrypted record and can install them without another transfer. A different file created at the destination is preserved. **Remove local copy** checks the remote bytes before eviction. **Move to trash** propagates an explicit deletion. Restore from the trash or confirm permanent cleanup after 30 days. Git retains encrypted history. Concurrent field edits merge when possible and conflicting versions remain available as separate entries.

See the [product specs](spec/README.md), [delivery map](docs/implementation-status.md) and [review guidelines](docs/agent-guidelines.md). The [PR workflow](.github/workflows/ci.yml) builds the workspace and Android extension and exercises Rust, isolated storage fixtures and both application UIs. Release publishing stays restricted to main.
