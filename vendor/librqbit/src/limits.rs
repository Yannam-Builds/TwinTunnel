use arc_swap::ArcSwapOption;
use governor::DefaultDirectRateLimiter as RateLimiter;
use governor::Quota;
use librqbit_core::constants::CHUNK_SIZE;
use serde::Deserialize;
use serde::Serialize;
use std::num::NonZeroU32;
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Default, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitsConfig {
    pub upload_bps: Option<NonZeroU32>,
    pub download_bps: Option<NonZeroU32>,
}

struct Limit {
    limiter: ArcSwapOption<RateLimiter>,
    current_bps: std::sync::atomic::AtomicU32,
    changed: Notify,
}

impl Limit {
    fn new_inner(bps: Option<NonZeroU32>) -> Option<Arc<RateLimiter>> {
        let bps = bps?;
        // A rate below one chunk per second still has to admit a whole chunk.
        let burst = bps.max(NonZeroU32::new(CHUNK_SIZE as u32).unwrap());
        Some(Arc::new(RateLimiter::direct(Quota::per_second(bps).allow_burst(burst))))
    }

    fn new(bps: Option<NonZeroU32>) -> Self {
        use std::sync::atomic::AtomicU32;
        Self {
            limiter: ArcSwapOption::new(Self::new_inner(bps)),
            current_bps: AtomicU32::new(bps.map(|v| v.get()).unwrap_or(0)),
            changed: Notify::new(),
        }
    }

    async fn acquire(&self, size: NonZeroU32) -> crate::Result<()> {
        loop {
            let changed = self.changed.notified();
            let Some(limiter) = self.limiter.load_full() else { return Ok(()) };
            tokio::select! {
                biased;
                _ = changed => continue,
                result = limiter.until_n_ready(size) => {
                    result?;
                    return Ok(());
                }
            }
        }
    }

    fn set(&self, limit: Option<NonZeroU32>) {
        use std::sync::atomic::Ordering;
        let new = Self::new_inner(limit);
        self.limiter.swap(new);
        self.current_bps
            .store(limit.map(|v| v.get()).unwrap_or(0), Ordering::Relaxed);
        self.changed.notify_waiters();
    }

    fn get(&self) -> Option<NonZeroU32> {
        use std::sync::atomic::Ordering;
        NonZeroU32::new(self.current_bps.load(Ordering::Relaxed))
    }
}

pub struct Limits {
    down: Limit,
    up: Limit,
}

impl Limits {
    pub fn new(config: LimitsConfig) -> Self {
        Self {
            down: Limit::new(config.download_bps),
            up: Limit::new(config.upload_bps),
        }
    }

    pub async fn prepare_for_upload(&self, len: NonZeroU32) -> crate::Result<()> {
        self.up.acquire(len).await
    }

    pub async fn prepare_for_download(&self, len: NonZeroU32) -> crate::Result<()> {
        self.down.acquire(len).await
    }

    pub fn set_upload_bps(&self, bps: Option<NonZeroU32>) {
        self.up.set(bps);
    }

    pub fn set_download_bps(&self, bps: Option<NonZeroU32>) {
        self.down.set(bps);
    }

    pub fn get_upload_bps(&self) -> Option<NonZeroU32> {
        self.up.get()
    }

    pub fn get_download_bps(&self) -> Option<NonZeroU32> {
        self.down.get()
    }

    pub fn get_config(&self) -> LimitsConfig {
        LimitsConfig {
            upload_bps: self.get_upload_bps(),
            download_bps: self.get_download_bps(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_low_upload_limit_allows_a_full_chunk() {
        let limits = Limits::new(LimitsConfig { upload_bps: NonZeroU32::new(1024), download_bps: None });
        let chunk = NonZeroU32::new(CHUNK_SIZE as u32).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), limits.prepare_for_upload(chunk)).await.unwrap().unwrap();
        let next = limits.prepare_for_upload(chunk);
        tokio::pin!(next);
        assert!(futures::poll!(next.as_mut()).is_pending());
        limits.set_upload_bps(None);
        tokio::time::timeout(std::time::Duration::from_secs(1), next).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_low_download_limit_allows_a_chunk_and_wakes_on_change() {
        let limits = Limits::new(LimitsConfig { download_bps: NonZeroU32::new(1024), upload_bps: None });
        let chunk = NonZeroU32::new(CHUNK_SIZE as u32).unwrap();
        limits.prepare_for_download(chunk).await.unwrap();
        let next = limits.prepare_for_download(chunk);
        tokio::pin!(next);
        assert!(futures::poll!(next.as_mut()).is_pending());
        limits.set_download_bps(None);
        tokio::time::timeout(std::time::Duration::from_secs(1), next).await.unwrap().unwrap();
    }
}
