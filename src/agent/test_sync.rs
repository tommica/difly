//! Serializes subprocess-based agent tests that race when run in parallel.
use std::path::Path;

#[cfg(test)]
pub(crate) fn subprocess_test_lock() -> std::sync::MutexGuard<'static, ()> {
    use std::sync::{LazyLock, Mutex};
    static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// argv prefix + script path for cross-platform Python mock agents in tests.
#[cfg(test)]
pub(crate) fn mock_interpreter_command(script: &Path) -> Vec<String> {
    let script = script.to_string_lossy().into_owned();
    let candidates: &[&[&str]] = if cfg!(windows) {
        &[&["py", "-3"], &["python"], &["python3"]]
    } else {
        &[&["python3"], &["python"]]
    };
    for parts in candidates {
        if program_available(parts[0]) {
            return parts
                .iter()
                .map(|part| (*part).to_string())
                .chain([script])
                .collect();
        }
    }
    panic!("no Python interpreter found for agent mock tests");
}

#[cfg(test)]
fn program_available(program: &str) -> bool {
    if program.contains('/') || program.contains('\\') {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file() || candidate.with_extension("exe").is_file()
    })
}
