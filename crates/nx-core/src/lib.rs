pub mod diagnostics;
mod xmp;
pub use xmp::{iptc_keys, sidecar_bytes, sidecar_value};
mod reserve;
mod sidecar;
mod upload;

pub use reserve::{escape_arg, redact_secrets, write_leaves_reserve};
pub use sidecar::{
    decode_value as decode_sidecar, guard as guard_document, prefer_newer, read_sidecar,
    write_sidecar, SidecarError, SidecarWinner,
};
pub use upload::{
    classify_http, plan_parts, AttemptAction, Handle, Lane, Part, PutResult, TransferLimits,
    UploadJob, UploadQueue, UploadTarget,
};
