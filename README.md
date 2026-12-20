# Z-nsh

The Android camera companion and desktop imaging workstation share Rust library code and a [Native Shell](https://nsh.dev) interface. The camera and preview home screens are prototypes. **Cloud sync** works on the filesystem library you select.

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
