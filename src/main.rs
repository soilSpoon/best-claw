fn collect_args() -> Vec<String> {
    std::env::args().collect()
}

async fn run_from_args(args: Vec<String>) -> i32 {
    best_claw::app::run(args).await
}

#[tokio::main]
async fn main() {
    let args = collect_args();
    let exit_code = run_from_args(args).await;
    std::process::exit(exit_code);
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::PathBuf,
        sync::{Mutex, OnceLock},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{collect_args, run_from_args};

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "best-claw-main-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn with_temp_home<T>(name: &str, f: impl FnOnce() -> T) -> T {
        let lock = match ENV_LOCK.get_or_init(|| Mutex::new(())).lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        let result = f();
        match previous {
            Some(value) => unsafe {
                std::env::set_var("HOME", value);
            },
            None => unsafe {
                std::env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(home);
        drop(lock);
        result
    }

    #[test]
    fn collect_args_returns_non_empty_vector() {
        let args = collect_args();
        assert!(!args.is_empty());
    }

    #[test]
    fn run_from_args_default_args_returns_zero() {
        with_temp_home("run-from-args-default", || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run_from_args(vec!["best-claw".to_string()]));
            assert_eq!(code, 0);
        });
    }

    #[test]
    fn run_from_args_pairing_approve_missing_code_returns_two() {
        with_temp_home("run-from-args-pairing-approve-missing", || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run_from_args(vec![
                "best-claw".to_string(),
                "pairing".to_string(),
                "approve".to_string(),
            ]));
            assert_eq!(code, 2);
        });
    }

    #[test]
    fn run_from_args_unknown_command_returns_two() {
        with_temp_home("run-from-args", || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run_from_args(vec![
                "best-claw".to_string(),
                "unknown-subcommand".to_string(),
            ]));
            assert_eq!(code, 2);
        });
    }

    #[test]
    fn run_from_args_config_check_without_files_returns_two() {
        with_temp_home("run-from-args-config-check-missing", || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run_from_args(vec![
                "best-claw".to_string(),
                "config".to_string(),
                "check".to_string(),
            ]));
            assert_eq!(code, 2);
        });
    }

    #[test]
    fn run_from_args_pairing_list_without_files_returns_two() {
        with_temp_home("run-from-args-pairing-list-missing", || {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run_from_args(vec![
                "best-claw".to_string(),
                "pairing".to_string(),
                "list".to_string(),
            ]));
            assert_eq!(code, 2);
        });
    }
}
