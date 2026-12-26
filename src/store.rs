use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};

use crate::domain::analysis::History;
use crate::domain::range::Window;
use crate::domain::reading::Reading;

#[derive(Debug, thiserror::Error)]
#[error("the readings database could not answer: {0}")]
pub struct StoreError(#[source] pub Box<dyn std::error::Error + Send + Sync>);

/// Where readings come from. Implementations only ever read.
#[async_trait]
pub trait ReadingStore: Send + Sync {
    /// The newest plausible reading taken at or before `instant`.
    async fn latest_at(&self, instant: Timestamp) -> Result<Option<Reading>, StoreError>;

    /// Everything from the start of the previous period to the end of the current one, in
    /// buckets of `step`.
    async fn history(&self, window: Window, step: SignedDuration) -> Result<History, StoreError>;

    async fn ping(&self) -> Result<(), StoreError>;
}
