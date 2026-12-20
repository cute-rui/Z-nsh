# nxraw

The standalone helper accepts an input RAW path and a new TIFF path. The workstation only looks for it alongside its own executable. It develops supported RAW files using rawler's default pipeline and writes RGB16 TIFF with the source orientation. The parent process applies sidecar adjustments to that intermediate and removes the temporary directory.

This executable uses [rawler 0.8.0](https://crates.io/crates/rawler/0.8.0), licensed under [LGPL 2.1](COPYING.LESSER). The helper source is in this directory, and [the exact unmodified rawler source](https://crates.io/api/v1/crates/rawler/0.8.0/download) is also bundled with the desktop packages. Versions are pinned in the workspace Cargo.lock. The helper can be rebuilt independently with a modified rawler dependency and replaced next to the workstation executable.

A generated linear DNG checks RGB16 output, orientation, exclusive creation and original preservation on the PR runner. This fixture does not certify individual proprietary camera formats.
