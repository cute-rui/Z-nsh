//! Mock discovery, pairing, and PTP session.

mod discovery;
mod failure;
mod pairing;
mod session;

pub use discovery::{Advertisement, CameraId, Device, Discovery};
pub use failure::{LinkFailure, Radio};
pub use pairing::{PairError, Paired, Pairing, PairingStore};
pub use session::{PtpSession, SessionConfig, RECONNECT_LIMIT};
