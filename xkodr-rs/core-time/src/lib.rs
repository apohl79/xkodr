//! Current-time provider contracts and resolution.

use std::sync::Arc;

use anyhow::Result;
use chrono::DateTime;
use chrono::Utc;
use xkodr_protocol::ThreadId;

pub type TimeFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<DateTime<Utc>>> + Send + 'a>>;

/// Host integration boundary for reading the current time.
pub trait TimeProvider: Send + Sync {
    fn current_time(&self, thread_id: ThreadId) -> TimeFuture<'_>;
}

/// Provides the host system's UTC clock.
pub struct SystemTimeProvider;

impl TimeProvider for SystemTimeProvider {
    fn current_time(&self, _thread_id: ThreadId) -> TimeFuture<'_> {
        Box::pin(async { Ok(Utc::now()) })
    }
}

/// Resolves the host-supplied time provider, falling back to the system clock.
pub fn resolve_time_provider(
    external_provider: Option<Arc<dyn TimeProvider>>,
) -> Arc<dyn TimeProvider> {
    external_provider.unwrap_or_else(|| Arc::new(SystemTimeProvider))
}
