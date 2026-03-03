pub mod core;
mod domain;
pub mod extensions;
pub mod host;
pub mod kernel;
pub mod runtime;
pub mod gateway;
pub mod tui;

#[cfg(test)]
pub mod test_support {
    use std::sync::{Mutex, MutexGuard, OnceLock};

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    pub fn env_lock() -> MutexGuard<'static, ()> {
        match ENV_LOCK.get_or_init(|| Mutex::new(())).lock() {
            Ok(value) => value,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{self, AssertUnwindSafe};

    #[test]
    fn env_lock_recovers_after_poison() {
        {
            let guard = super::test_support::env_lock();
            drop(guard);
        }

        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = super::test_support::env_lock();
            panic!("poison env lock");
        }));
        assert!(result.is_err());

        let guard = super::test_support::env_lock();
        drop(guard);
    }
}
