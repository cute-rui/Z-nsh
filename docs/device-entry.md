# Opening libraries and connecting devices

## Desktop

From **Folders**, choose **Browse…**. The first page uses your home directory. **Up** navigates to its parent. Choose **Open this directory** to create or reopen the index in the selected folder. Hidden entries and symbolic links are omitted. An absolute path also works.

A local process can start the installed application with `--znsh-open` followed by one directory or up to 48 supported files in a single directory. The workstation indexes that directory and selects the matching files. **Show entire folder** clears this filter. A second launch asks before switching an open library. Only use this option on trusted writable folders. It can create a local catalog and caches.

### Windows installation

Keep `Install-Workstation.cmd` beside `workstation-setup.exe` and run `Install-Workstation.cmd /s`. A quoted destination is an optional second argument. The per-user Windows x64 installer also accepts the [Inno Setup unattended switches](https://jrsoftware.org/ishelp/topic_setupcmdline.htm). For a new installation without integrations, run this command from a terminal and wait for the installer to finish.

```powershell
Start-Process .\workstation-setup.exe -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /TASKS=""' -Wait
```

Set `/DIR="C:\Users\Alex\Imaging workstation"` to choose a location. All optional tasks are unchecked on first install. The zip distribution leaves the registry alone.

- `explorer` adds a directory and an image context menu. Default handlers are unchanged.
- `thumbnails` registers a [stream-based thumbnail provider](https://learn.microsoft.com/en-us/windows/win32/shell/building-thumbnail-providers) for NEF, NRW and NEFX if the extension or its file type has no existing handler. Explorer keeps process isolation enabled. The provider asks Windows Imaging Component for a thumbnail or preview, then falls back to scaling a decodable frame. The installed WIC codecs determine which camera files are readable. The provider has no path to the photo library or the user's edits.
- `automation` registers an [out-of-process COM server](https://learn.microsoft.com/en-us/dotnet/api/system.runtime.interopservices.registrationservices.registertypeforcomclients?view=netframework-4.8.1) for the current Windows user. An existing third-party `NxView.Application` registration prevents installation of this task.

To enable all three from an unattended installer, include `/TASKS="explorer,automation,thumbnails"`. Close any automation clients before uninstalling. The server exits after the last object is released and an idle interval. The uninstaller removes the owned registrations and shortcuts. It preserves photo directories, library databases and unrelated files in the install folder.

A local Windows PowerShell client can use either of the following calls. Check that these paths exist before trying them.

```powershell
$studio = New-Object -ComObject NxView.Application
$studio.OpenFolder('C:\Photos\Trip')
$studio.SelectItems(@('C:\Photos\Trip\Bay.NEF', 'C:\Photos\Trip\Bay.jpg'))
```

### Other imaging tools

Under **Tools**, choose a role and **Find installed programs**. The workstation looks for recognized native filenames in standard installation directories. Name matching does not prove publisher identity. Select a suggestion or enter a trusted absolute path and review the arguments and executable hash. Transfer and tethering enable the existing folder watcher. The download links open the manufacturer's pages for [NX Studio](https://downloadcenter.nikonimglib.com/en/download/sw/279.html), [NX Tether](https://downloadcenter.nikonimglib.com/en/download/sw/278.html) and [Wireless Transmitter Utility](https://downloadcenter.nikonimglib.com/en/download/sw/277.html). Configure the camera in the vendor application. Proprietary profile import requires a compatible format.

### Camera import

Choose **Import → Import from a Wi-Fi camera**. Enable PTP/IP on a trusted network. **Find on Wi-Fi** browses `_ptp._tcp.local.` for six seconds. Select a service to fill the form, or enter the address on the camera and the PTP port. Check these values before pressing **Connect camera**. Discovery results are unauthenticated hints. PTP/IP traffic can expose the transferred photographs to others on the network.

A page covers up to 24 object handles. The card count includes folder handles, which are omitted from selection. Select files and verify the selected byte total and free space reserve. **Download selection** saves originals in `Pictures/Z-nsh` and refreshes the catalog when the queue drains. Closing the panel leaves transfers running. Reconnecting a saved device can resume interrupted work. **Forget** removes the saved connection and its local queue. The private desktop registry uses `.znsh-camera-desktop`. Only the mobile registry uses `.znsh-camera`.

To apply a naming template or verify a simultaneous second backup, use the mounted card import path. Direct camera transfers leave the card unchanged.

## Android

A saved Wi-Fi camera can display **Camera QR code**. From **Nearby**, choose **Scan camera QR** and point the rear camera at the code. **Read NFC tag** uses Android's [foreground reader mode](https://developer.android.com/reference/android/nfc/NfcAdapter#enableReaderMode(android.app.Activity,%20android.nfc.NfcAdapter.ReaderCallback,%20int,%20android.os.Bundle)) to read one NDEF MIME record of type `application/vnd.znsh.camera+json`. The same UTF-8 payload works in a QR code.

```json
{"znshCamera":1,"address":"192.168.1.2:15740","name":"Studio camera"}
```

The payload is limited to 512 bytes with a private or link-local IPv4 address. Extra fields, passwords, hostnames and public addresses are rejected. Check the camera's displayed address, tap **Use camera address**, then connect from **Cameras**. This is a Z-nsh address exchange. Manufacturer NFC messages and authenticated BLE provisioning need compatible protocol documentation.

In **Cloud sync → Connect storage**, **Scan recovery key** uses a separate reader. The rear camera runs only during the scan. Frames are decoded in memory. The result is delivered once to the current setup form. **Read QR image** and manual entry are also available. Keep the recovery image private.

### Matching files on a camera card

**Card** reads 24 handles at a time. Quick browsing only joins RAW and JPEG files on the visible page. Choose **Group entire card** to look for siblings on other pages. This reads object metadata for up to 50,000 handles on the primary camera. Finish capture and pause active downloads first. **Stop** cancels between objects. A grouped page contains up to 24 groups. You can select both members, the JPEG alone or a single file.

A pair needs a unique RAW and JPEG of the same stem on the same storage in the same camera directory. Folder handles with an unknown parent and ambiguous groups stay separate. The index only lives for the session. Opening a grouped page checks the handle list and rereads visible file identities. **Refresh card** returns to quick browsing. Rebuild the groups after a card change.

## Discovery and permissions

[Bluetooth discovery](https://developer.android.com/develop/connectivity/bluetooth/bt-permissions) requests Nearby devices on Android 12 and later. [Nearby Wi-Fi](https://developer.android.com/develop/connectivity/wifi/wifi-permissions) uses its dedicated permission from Android 13. Earlier versions may require location for discovery. Choose **Only this time** when Android offers it. Neither discovery API derives the user's location. Android can filter some BLE beacons with this declaration. The separate phone location action reads a single fix and requires confirmation before writing sidecars. Denying discovery leaves address entry and local library browsing available.

The built-in app language also applies to QR and NFC instructions, transfer progress, retry buttons, camera disconnection alerts and update notices. Notification channels keep the same identifiers as you switch languages, preserving system choices about alerts. Android supplies the language for system dialogs and permission prompts.

## Android camera state

The [Room database](https://developer.android.com/training/data-storage/room) lives in the app's private database directory with Android backup disabled. It stores registered cameras, legacy shooting presets, remote assets, transfer order and state, bounded transfer events and the queue checkpoint. The library location scopes the registry. A library and camera pair scope each queue. Credentials stay outside these tables. The shared native catalog still owns local file metadata, edits and exports. Uploads keep their own resumable journal.

On first access, the worker imports the matching legacy JSON record, commits it, then reads it back and compares the typed record before removing the old file. Each camera queue migrates when that camera connects. A failure leaves the file available for a retry. Forgetting a camera removes the Room queue in the same transaction as the registry change. The app serializes DB access on worker threads and never enables destructive migrations. [Schema migration](https://developer.android.com/training/data-storage/room/migrating-db-versions) between versions 1 and 2 changes only the task lookup index. Database downgrades do not recreate legacy JSON for an old APK. Back up the original library and camera configuration before installing a development build.

The instrumentation fixture uses disposable scopes to exercise independent queues, a failed write after a delete, migration in both directions, large receipt sets and removal. Its APK is built separately from the companion.


## Local service and output plug-ins

Under **Tools**, select one image and enter the absolute path to a trusted `.nxsvc` or `.nxout` manifest outside the photo library. An output plug-in also needs a new absolute destination ending in the declared extension. **Review plug-in** prepares a rendered sRGB RGB16 TIFF copy without EXIF or XMP. Check the executable, version, fingerprint, selected file and output. Choose **Run plug-in** to authorize one invocation. Use **Cancel** to release the prepared copy.

This is a private version 1 protocol. Plug-ins run with the user's OS permissions. They can read files, write files and contact network services. Process isolation protects the application against a child crash. It does not sandbox the program. Verify the executable digest with the publisher through an independent channel. The manifest's digest only checks that the chosen program matches that manifest.

The manifest contains UTF-8 JSON. The executable is a native file in the same directory. Program names use ASCII letters, digits, periods, underscores and hyphens. On Windows use the actual filename including `.exe`. Replace the example digest with the lower-case hexadecimal SHA-256 of that build. The manifest and program are checked again before launch. Updating either requires a new review. Program paths and approvals do not enter synchronized settings.

```json
{"schema":1,"name":"Grayscale","version":"1.0","executable":"nx-image-plugin","sha256":"<digest>","format":"png"}
```

The [example worker](../crates/nx-studio/examples/nx-image-plugin.rs) supports both roles. It reads the rendered TIFF from standard input. A plug-in receives one fixed argument. The host clears inherited environment variables except SystemRoot on Windows. No library path or original filename is passed to the worker.

- An `.nxout` worker receives `--znsh-output-v1` and writes a PNG, JPEG or TIFF to standard output. Set the manifest format to `png`, `jpg` or `tif`. The host verifies the format and decodes the staged image before publishing it without overwriting an existing file. The limits are 768 MiB and 100 megapixels.
- An `.nxsvc` worker uses format `receipt`, receives `--znsh-service-v1` and writes a JSON object within 4096 bytes. Set `schema` to 1, `image` to the SHA-256 of the input TIFF in lower-case hexadecimal and `message` to a short single line for the user.

The worker must exit successfully within ten minutes. A cancelled or failed worker has no output published by the host. A service may already have performed external actions. Verify its status before retrying.

