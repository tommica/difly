//! Parse `path/to/file.rs:123` references from agent replies for in-app navigation.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub label: String,
}

/// Extract references that match files in the current diff session.
pub fn parse_refs(text: &str, session_paths: &[PathBuf]) -> Vec<FileRef> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for token in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',') {
        let token = token
            .trim_matches(|c: char| c.is_ascii_punctuation() && c != ':' && c != '.' && c != '/');
        if token.is_empty() {
            continue;
        }
        if let Some(reference) = parse_token(token, session_paths)
            && seen.insert(reference.label.clone())
        {
            out.push(reference);
        }
    }
    out
}

fn parse_token(token: &str, session_paths: &[PathBuf]) -> Option<FileRef> {
    let (path_part, line) = match token.rsplit_once(':') {
        Some((p, line)) if line.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (p, line.parse().ok())
        }
        _ => (token, None),
    };
    if path_part.contains("..") || path_part.starts_with('/') {
        return None;
    }
    let path = Path::new(path_part);
    let matched = session_paths
        .iter()
        .find(|p| p.as_path() == path || p.ends_with(path))?;
    Some(FileRef {
        path: matched.clone(),
        line,
        label: if let Some(line) = line {
            format!("{}:{line}", matched.display())
        } else {
            matched.display().to_string()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_line_refs_for_session_files() {
        let paths = vec![PathBuf::from("src/lib.rs"), PathBuf::from("README.md")];
        let text = "See src/lib.rs:42 and README.md for context; ignore other/file.rs:1";
        let refs = parse_refs(text, &paths);
        assert_eq!(refs.len(), 2);
        assert!(
            refs.iter()
                .any(|r| r.path.as_path() == Path::new("src/lib.rs") && r.line == Some(42))
        );
        assert!(
            refs.iter()
                .any(|r| r.path.as_path() == Path::new("README.md") && r.line.is_none())
        );
    }

    #[test]
    fn ignores_tokens_outside_diff() {
        let paths = vec![PathBuf::from("a.rs")];
        assert!(parse_refs("b.rs:10", &paths).is_empty());
    }
}
