//! Boxcar's transfer engine. See `README.md` for the protocol and the API.
//!
//! The engine does no networking or cryptography: it runs over any
//! `AsyncRead + AsyncWrite` stream the caller has already secured.

mod job;
mod names;
mod progress;
mod recv;
mod send;
mod session;
mod store;
mod wire;

pub use job::{FileInfo, FileStatus, Job, JobError, JobSnapshot, Manifest, NewFile};
pub use names::{check_path, portable_name, NameError, MAX_DEPTH, MAX_NAME_BYTES};
pub use progress::Progress;
pub use session::{Config, Direction, Disconnect, Event, Refusal, Session, SessionHandle, Summary};
pub use store::{PartFile, PartId, Sink, Source, SourceFile, StdStore};

/// Largest single file the engine will offer or accept.
pub const MAX_FILE_BYTES: u64 = 1 << 42; // 4 TiB
/// Largest number of files in one transfer.
pub const MAX_FILES: usize = 200_000;
/// Largest number of bytes of names in one transfer.
pub const MAX_NAMES_BYTES: usize = 32 << 20;
