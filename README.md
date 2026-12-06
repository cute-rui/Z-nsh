# Z-nsh

Z-nsh is two products on one data model.

The Android camera companion captures and transfers photos. The desktop imaging workstation reviews and edits them. Native Shell ([nsh](https://nsh.dev)) is the UI. The backend is pure Rust.

[`crates/nx-contract`](crates/nx-contract) is the shared v1 model. The product specs are in [`spec/`](spec/).

`cargo test -p nx-contract` checks the model.
