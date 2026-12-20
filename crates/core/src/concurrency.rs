//! Adjustable per-process pools. Resizing never cancels existing work or replaces a pool.
use anyhow::Result;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Debug)]
struct State {
    limit: usize,
    active: usize,
}

#[derive(Debug)]
pub struct ConcurrencyPool {
    state: Mutex<State>,
    changed: Notify,
}

impl ConcurrencyPool {
    pub fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(State {
                limit: limit.max(1),
                active: 0,
            }),
            changed: Notify::new(),
        }
    }
    pub fn limit(&self) -> usize {
        self.state.lock().unwrap().limit
    }
    pub fn resize(&self, limit: usize) {
        self.state.lock().unwrap().limit = limit.max(1);
        self.changed.notify_waiters();
    }
    pub async fn wait_limit_change(&self, previous: usize) {
        loop {
            let changed = self.changed.notified();
            if self.limit() != previous {
                return;
            }
            changed.await;
        }
    }
    pub async fn acquire_owned(self: Arc<Self>) -> Result<PoolPermit> {
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.state.lock().unwrap();
                if state.active < state.limit {
                    state.active += 1;
                    return Ok(PoolPermit(self.clone()));
                }
            }
            changed.await;
        }
    }
}

#[derive(Debug)]
pub struct PoolPermit(Arc<ConcurrencyPool>);
impl Drop for PoolPermit {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().active -= 1;
        self.0.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[tokio::test]
    async fn resize_and_cancellation_preserve_capacity() -> Result<()> {
        let pool = Arc::new(ConcurrencyPool::new(2));
        let one = pool.clone().acquire_owned().await?;
        let two = pool.clone().acquire_owned().await?;
        pool.resize(1);
        drop(one);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), pool.clone().acquire_owned())
                .await
                .is_err()
        );
        drop(two);
        let one = pool.clone().acquire_owned().await?;
        pool.resize(2);
        let two =
            tokio::time::timeout(Duration::from_secs(1), pool.clone().acquire_owned()).await??;
        drop((one, two));
        assert_eq!(pool.state.lock().unwrap().active, 0);
        Ok(())
    }
    #[tokio::test]
    async fn separate_pools_do_not_block_each_other() -> Result<()> {
        let api = Arc::new(ConcurrencyPool::new(1));
        let tts = Arc::new(ConcurrencyPool::new(1));
        let _api = api.acquire_owned().await?;
        let _tts = tts.acquire_owned().await?;
        Ok(())
    }
}
