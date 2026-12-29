use std::path::Path;

pub(crate) fn program_available(program: &str) -> bool {
    if program.contains('/') || program.contains('\\') {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path)
        .any(|dir| dir.join(program).is_file() || dir.join(format!("{program}.exe")).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_program_with_exe_suffix_on_path() {
        if !cfg!(windows) {
            return;
        }
        assert!(program_available("cmd"));
    }
}
