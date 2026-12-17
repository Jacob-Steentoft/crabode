//! The error type of the runtime.

use crabode_client::{CallError, CloseReason};

use crate::cache::CacheError;
use crate::call::ServiceError;
use crate::store::StoreError;

/// Why something in the runtime failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Home Assistant did not accept the `subscribe_entities` command, or it could not be
    /// sent.
    #[error("could not subscribe to the entity states: {0}")]
    Subscribe(#[source] CallError),
    /// The connection ended before the first snapshot of the states arrived.
    #[error("the connection ended before the entity states arrived: {0}")]
    Closed(#[source] CloseReason),
    /// The first snapshot of the states could not be read.
    #[error("the first snapshot of the entity states is malformed: {0}")]
    Snapshot(#[source] CacheError),
    /// A service call failed. The [`ServiceError`] says which, and whether Home Assistant
    /// may have carried it out.
    #[error(transparent)]
    Call(#[from] ServiceError),
    /// The persistent store could not be read or written.
    #[error(transparent)]
    Store(#[from] StoreError),
}
