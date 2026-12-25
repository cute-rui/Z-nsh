# Signed updates

The **Settings → Signed updates** panel stays disabled until a distributor supplies both a catalog URL and the matching public key when building the apps. It never reads these settings from a library or a downloaded configuration. The application and camera use separate entries.

## Prepare a catalog

Keep the Ed25519 signing key offline. Use the final platform-signed installers, archives or manufacturer-authorized firmware images. Place an input array beside the artifacts. For example, a test fixture for an imaginary camera could contain the following entry.

```json
[
  {
    "platform": "firmware",
    "product": "Fixture",
    "version": "1.10",
    "build": 10,
    "notes": "Example for an isolated test",
    "url": "https://example.org/fixture.bin",
    "file": "fixture.bin"
  }
]
```

For `android`, `windows`, `macos` and `linux` use the exact application ID and integer build value in the packaged application's `nsh.json`. Supply a single APK, a Windows installer, a macOS ZIP containing the signed app or a Linux tar.gz archive for the target channel. Maintain a separate feed per CPU architecture. For `firmware` use the exact model string reported by the camera and a dotted numeric version. Unrecognized versions cannot be ordered safely.

Use Python with the `cryptography` package and an existing Ed25519 PEM key. The tool writes a new file and prints the public key in base64. Keep the private key and input files outside the repository and PR workflows.

```sh
python3 tools/sign-release.py entries.json --key /offline/publisher.pem --output signed.json --days 14
```

The catalog contains SHA-256 digests, sizes and an expiration time. The signature covers the raw JSON bytes prefixed by `Z-nsh release catalog v1` and a newline. Publish the signed envelope and artifacts on a trusted HTTPS server. Use direct URLs without redirects, credentials or query strings. Enable byte ranges to resume interrupted transfers.

## Package and distribute

Set `ZNSH_UPDATE_PUBLIC_KEY` to the public key and `ZNSH_UPDATE_FEED` to the HTTPS location of the signed envelope in the build environment. The app checks the embedded product ID, platform and build before offering an update. Select **Download and verify** to stage the file in the private `signed-updates` folder. The client checks the final digest before publishing a staged file. Desktop installation remains manual.

Only direct-distribution Android builds intended to request installation should set `ZNSH_ANDROID_SIDELOAD=1` during **both** AAR preparation and APK packaging. The default manifest omits installation access. On Android 9 or later the optional installer checks the SHA-256 digest before opening permission settings, validates the package ID, exact higher version code and [current signing certificates](https://developer.android.com/reference/android/content/pm/SigningInfo.html), verifies the bytes copied to the session and requests [user action](https://developer.android.com/reference/android/content/pm/PackageInstaller.SessionParams). Signing key rotation requires a separately reviewed migration.

The Android 15 emulator exercises the installed app's package checks using tiny, disposable APKs. One carries a higher build and the same CI certificate. The other cases cover a mismatching digest, version, package or signing identity and a non-increasing build. The check stops before requesting installation. No sample is installed. The manifest audit also runs on the APK produced from the ARM64 App Bundle by [bundletool](https://github.com/google/bundletool/releases/tag/1.18.3) and on the direct ARM64 distribution APK before upload. Production signing, end-user confirmation and data retention across upgrades still need a release trial.

A firmware download does not authorize a write to the camera. Follow the manufacturer's model-specific instructions. The current release workflow has no manufacturer flashing protocol, delta generation, forced upgrade or remote rollback. Use the PR fixtures only for validation. Before a real rollout, test an upgrade from a signed previous build on each target platform and verify operator recovery.

## Staged application updates

An application entry may include a signed rollout policy.

```json
"rollout": {"channel": "stable", "regions": ["JP", "DE"], "percent": 25, "minimum_build": 7}
```

Set the build variables `ZNSH_UPDATE_CHANNEL` and `ZNSH_UPDATE_REGION` for a distribution. Defaults are `stable` and an unspecified region. Region is a distributor setting with two uppercase letters. An empty region array matches every region. Entries without a rollout policy remain generally available. A persistent random number from 0 through 99 determines eligibility locally. The number, region and channel are never included in the request.

Only configured builds check at startup. A valid signed catalog can require an update for installations below the highest minimum of all applicable offers. The minimum must be at or below the offered build. During that startup gate, only checking, downloading and the configured installation path are available. On a network failure the app re-verifies the last catalog for that endpoint and key. Without a valid, unexpired policy the library remains accessible. A manual check requires a new response.

To withdraw an offer, issue a new signed catalog removing it or setting its percentage to zero. This stops new offers. Installed applications keep their existing build. Use a higher build number for a corrective release.

## Android feature rollout and notices

For a configured Android build, the publisher can add `--features flags.json` to the offline signing command. For example, this policy enables new parallel transfers for 40 percent of the stable channel and temporarily hides new bracket sequences.

```json
{"product":"org.example.camera","channel":"stable","parallel_download":40,"exposure_bracket":0}
```

Use the exact installed product identifier. Values range from 0 through 100 and reuse the device's local rollout group. Changes leave in-progress transfers and captures alone. Absent, expired and unrelated rules use the built-in controls. The optional field requires a client that understands this catalog revision. Keep older distributions with strict readers on their original feed.

While the configured process runs, a separate worker checks the signed feed every 210 seconds. Set `ZNSH_UPDATE_EVENTS` at build time to receive publisher hints from an HTTPS event stream. A server can hold the response for up to 60 seconds. Return HTTP 200 with `text/event-stream`, an optional heartbeat comment and a single `data: refresh` line followed by a blank line. End an idle response cleanly before the timeout. The worker bounds the response at 8 KiB, limits reconnect frequency and keeps polling on disconnect. The hint can only request a fresh signature check. It cannot supply a version, link, installation instruction or notification text.

Settings shows per-process counts for hints, refresh attempts and transport or verification errors. A newer eligible application build can post one system notice per build after notification permission is granted. Camera connection loss uses its own channel, including a warning when recording status becomes unknown. Both deep links open the relevant section. Provider delivery after the process exits still needs a push service integration. Test delivery latency, standby restrictions and notification controls on target devices.

## Differential downloads

For a release with a known previous installer or APK, add `"base":"previous.apk"` beside `"file":"next.apk"` in an application entry before signing. The signing tool reads both local files. It compares 64 KiB blocks. In APKs and other ZIPs, it restarts the comparison at the beginning and end of each stored or compressed payload. Local header padding can change when an earlier file moves. Identical payloads then remain eligible for reuse. The signed manifest carries the previous size, SHA-256 and at most 1,024 matching byte ranges. Local filenames stay on the signing machine. When no range of at least 32 KiB matches, omit the base field and publish a full download. Firmware always uses full downloads.

Publish the complete new artifact at an HTTPS URL supporting byte range requests. Clients can reuse an exact previously downloaded package still in the private update directory. Android can also use the installed base APK when its digest matches. Split APKs, store changes and re-signing can prevent a match. A missing or mismatched base falls back to the complete artifact. A server that ignores ranges also triggers a full transfer. Pausing leaves a partial output for the next request. The final file undergoes the same length and SHA-256 verification and platform checks as a full download.

The signing tool reports potential reuse. The application reports bytes actually copied from the previous package. Packaging layout, compression and signing make the savings specific to each build pair. Keep the signed envelope within one MiB and use a separate compatible feed for older clients.

On Android the update client reads the installed package name and build number from PackageManager. The PR workflow builds two complete x86_64 APKs differing only in the configured build number. A temporary signing key authenticates the release catalog. A loopback server accepts requests only for the byte ranges missing from the first APK. The release client must reuse at least 60% of the second APK and reproduce every byte. The emulator installs the result over the first version through ADB and reopens a library of 1,000 generated images. The `android-launch` artifact includes byte counts in `android-upgrade.json`. Changes to application code, native libraries or resources require their own measurements. The production installer confirmation flow and publisher credentials remain separate acceptance work.

## Windows installation on exit

This mode is opt-in for packaged, per-user Windows installations. Build with the signed feed settings above and set `ZNSH_WINDOWS_SIGNER_SHA256` to the 64 hexadecimal digits of the SHA-256 fingerprint of the publisher's signing certificate. Use Authenticode-signed Inno installers for both the installed build and its replacement. The catalog must contain one distinct matching installer for the currently installed product, platform and build. If these conditions cannot be met, offer download and manual installation only.

After downloading a new installer, choose **Download rollback package** to stage the signed current installer. Review both sizes. Choose **Install on exit** only after checking other open work. The desktop worker rechecks the manifest hashes. A separate Windows PowerShell process verifies the [Authenticode signatures](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.security/get-authenticodesignature?view=powershell-5.1) and publisher certificates of both files and holds read locks. It waits up to 15 minutes for the workstation to exit voluntarily and abandons an expired offer. The [unattended setup switches](https://jrsoftware.org/ishelp/topic_setupcmdline.htm) disable restarts and closing other applications.

If setup returns a failure code, the helper attempts to reinstall the verified current build. An application crash after successful installation does not initiate rollback. The helper cannot guarantee restoration after a power loss, disk failure or incompatible data migration. Use deployment-specific upgrade tests and retain a library backup. CI exercises rejection of unsigned files and a simulated installer exit sequence. Production certificates and a signed upgrade trial are still required.

## Regional report destinations

The publisher can set `ZNSH_DIAGNOSTIC_REGIONS` at build time to a JSON array of pairs. For example, `[["DE","https://de.example/report"],["JP","https://jp.example/report"]]` creates two choices in **Privacy → Local diagnostics**. Region codes are distinct two-letter uppercase strings. URLs must use HTTPS without embedded credentials, queries or fragments. The native client validates the selected code and the exact destination shown for confirmation.

A configured regional list takes precedence over `ZNSH_DIAGNOSTIC_URL`. A missing choice, unknown region or malformed list disables delivery. Changing regions clears any prior automatic submission preference. This selection stays on the device. Verify the receiving service's processing and storage location with the operator before deployment.

Release feeds and event URLs belong to the distribution. Configure their hosts alongside `ZNSH_UPDATE_REGION`. Private Git, media storage and upload endpoints remain separate choices controlled by the user.

