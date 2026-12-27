//! Serializes subprocess-based agent tests that race when run in parallel.
#[cfg(test)]
pub(crate) fn subprocess_test_lock() -> std::sync::MutexGuard<'static, ()> {
    use std::sync::{LazyLock, Mutex};
    static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
