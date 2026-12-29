//! Turn agent replies into safe, link-enhanced Markdown for the drawer.
use std::path::{Path, PathBuf};

pub const DIFLY_REF_SCHEME: &str = "difly-ref:";

/// Linkify `path:line` references that belong to the diff session.
///
/// Bare references become `[label](difly-ref:path:line)`. References wrapped in
/// backticks become linked code spans so navigation still works inside `` `...` ``.
pub fn linkify_file_refs(text: &str, session_paths: &[PathBuf]) -> String {
    if text.is_empty() || session_paths.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with('`') {
            let start = i;
            i += 1;
            let inner_start = i;
            while i < text.len() && !text[i..].starts_with('`') {
                i += text[i..].chars().next().map_or(1, |c| c.len_utf8());
            }
            let inner_end = i;
            if i < text.len() {
                i += 1;
            }
            let inner = &text[inner_start..inner_end];
            if let Some((path, line)) = match_ref_token(inner, session_paths) {
                let url = ref_url(&path, line);
                let label = ref_label(&path, line);
                out.push_str("[`");
                out.push_str(&label);
                out.push_str("`](");
                out.push_str(&url);
                out.push(')');
            } else {
                out.push_str(&text[start..i]);
            }
            continue;
        }
        if let Some((token, len)) = scan_bare_ref(&text[i..], session_paths) {
            let (path, line) = token;
            let url = ref_url(&path, line);
            let label = ref_label(&path, line);
            out.push('[');
            out.push_str(&label);
            out.push_str("](");
            out.push_str(&url);
            out.push(')');
            i += len;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn ref_url(path: &Path, line: Option<u32>) -> String {
    match line {
        Some(line) => format!("{DIFLY_REF_SCHEME}{}:{}", path.display(), line),
        None => format!("{DIFLY_REF_SCHEME}{}", path.display()),
    }
}

fn ref_label(path: &Path, line: Option<u32>) -> String {
    match line {
        Some(line) => format!("{}:{line}", path.display()),
        None => path.display().to_string(),
    }
}

fn scan_bare_ref(tail: &str, session_paths: &[PathBuf]) -> Option<((PathBuf, Option<u32>), usize)> {
    let mut end = 0;
    for (ix, ch) in tail.char_indices() {
        if ch.is_whitespace() || matches!(ch, '(' | ')' | ',' | ';' | '[' | ']') {
            break;
        }
        end = ix + ch.len_utf8();
    }
    if end == 0 {
        return None;
    }
    let token = &tail[..end];
    let matched = match_ref_token(token, session_paths)?;
    Some((matched, end))
}

fn match_ref_token(token: &str, session_paths: &[PathBuf]) -> Option<(PathBuf, Option<u32>)> {
    let trimmed =
        token.trim_matches(|c: char| c.is_ascii_punctuation() && c != ':' && c != '.' && c != '/');
    if trimmed.is_empty() {
        return None;
    }
    let (path_part, line) = match trimmed.rsplit_once(':') {
        Some((p, line)) if line.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (p, line.parse().ok())
        }
        _ => (trimmed, None),
    };
    if path_part.contains("..") || path_part.starts_with('/') {
        return None;
    }
    let path = std::path::Path::new(path_part);
    let matched = session_paths
        .iter()
        .find(|p| p.as_path() == path || p.ends_with(path))?
        .clone();
    Some((matched, line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn linkifies_bare_and_backtick_refs() {
        let paths = vec![PathBuf::from("foo/program.js")];
        let text = "See foo/program.js:2 and `foo/program.js:3` in prose.";
        let md = linkify_file_refs(text, &paths);
        assert!(md.contains("[foo/program.js:2](difly-ref:foo/program.js:2)"));
        assert!(md.contains("[`foo/program.js:3`](difly-ref:foo/program.js:3)"));
    }

    #[test]
    fn leaves_unknown_paths_alone() {
        let paths = vec![PathBuf::from("a.rs")];
        let text = "other/file.rs:1";
        assert_eq!(linkify_file_refs(text, &paths), text);
    }
}
