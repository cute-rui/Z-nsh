# Cloud delivery adapter v1

Choose **Cloud delivery** in Uploads to send selected originals, including video, to a cooperating service. This adapter is separate from automatic Git and media synchronization. Set the control URL and the storage origin supplied by the service owner, then review both hosts, the selected paths and visibility. Private is the default. One upload ID identifies one file. The same title and description apply to all files in a batch.

## Provider contract

The control URL accepts HTTPS POST with JSON. Authentication and custom headers only go to that URL. Both the control endpoint and the storage origin must use HTTPS in production. Neither may redirect. The optional proxy serves both destinations. If storage is on a separate host it uses normal certificate checks independently of optional control-server fingerprints.

Every request includes `schema` equal to 1, `action`, `upload` (32 random hexadecimal characters), `bytes`, `sha256` (lowercase hexadecimal) and a `detail` object. All successful control calls must return a 2xx JSON response under 32 KiB with the same `upload`. The server must scope upload IDs to the authorized account, bind each ID to its initial byte count and digest and make repeated requests idempotent. Reject attempts to overwrite an unrelated original or to raise visibility above the account's permissions.

| Action | Detail | Additional response fields |
| --- | --- | --- |
| `sign` | `part`, `parts`, `length`, `filename`, `mime` | Same `part` and one temporary `url` for a PUT at the approved storage origin |
| `commit` | `part`, `length`, `etag` | Same `part` and `stored: true` after verifying and recording the receipt |
| `complete` | `parts`, `title`, `description`, `visibility` | `completed: true` and the verified digest in `sha256`. Optional `page` is a stable page URL on the control origin |

Parts start at one and carry 8 MiB each except the last. The client streams each PUT with a Content-Length. No control authorization or custom headers are added to that request. Storage must return an ETag. The client passes this value through unchanged. A lost acknowledgement can repeat the latest part. The service should return the same committed result when retried. Expire uncommitted uploads on the server, including cancelled jobs.

Allowed visibility values are `private`, `unlisted` and `public`. Keep the page URL free of bearer credentials, query parameters and fragments. The queue retains the page in local task history. Use authorization on the page itself for private content.

A provider that only supports a proprietary upload API requires a compatible gateway. The PR fixture implements this contract on loopback, interrupts the second part, reopens the queue, and verifies the bytes and final private-page receipt.

## Local copies

A completed task records the upload time, the source digest and any returned page. Check the remote copy independently before using **Review local copy**. Confirmation moves only that file into the library's local trash. The catalog rejects protected files and originals whose current digest differs from the upload receipt. A partner photograph and its shared sidecar stay in place. Previous jobs without a digest cannot use this shortcut. An offline sync policy may download a local copy again.

**Clear task** removes the local upload record. It has no effect on the original or the remote delivery.

## Upload bandwidth

Under **Upload originals**, choose 1–4 simultaneous transfers, then **Per transfer** or **Entire queue**. Enter a limit in KiB/s and choose **Save upload limits**. A zero rate removes the cap. With two uploads and a 256 KiB/s cap, **Per transfer** permits up to 512 KiB/s of payload in total. **Entire queue** allows both transfers together up to 256 KiB/s. An individual job can use the whole shared budget when other jobs are idle.

The cap meters outgoing file payloads across the upload adapters, excluding protocol overhead and separate private library sync. Changing the rate affects the next read on active streams. Lowering the worker count lets active requests finish. The device saves the settings in the library's private `.znsh/upload-limits-v1.json`. Uploads interrupted by a restart open paused.

