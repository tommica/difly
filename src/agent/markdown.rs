//! Turn agent replies into safe, link-enhanced Markdown for the drawer.
use std::path::{Path, PathBuf};

pub const DIFLY_REF_SCHEME: &str = "difly-ref:";

/// Linkify `path:line` references that belong to the diff session.
///
/// Fenced code blocks, existing links, and `http(s)` URLs are left unchanged.
/// Inline `` `...` `` refs become Markdown links (styled as links in the drawer).
pub fn linkify_file_refs(text: &str, session_paths: &[PathBuf]) -> String {
    if text.is_empty() || session_paths.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ix) = rest.find("```") {
        out.push_str(&linkify_prose(&rest[..ix], session_paths));
        rest = &rest[ix..];
        let fence_end = rest[3..]
            .find("```")
            .map(|end| end + 3 + 3)
            .unwrap_or(rest.len());
        out.push_str(&rest[..fence_end]);
        rest = &rest[fence_end..];
    }
    out.push_str(&linkify_prose(rest, session_paths));
    out
}

fn linkify_prose(segment: &str, session_paths: &[PathBuf]) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut i = 0;
    while i < segment.len() {
        if segment[i..].starts_with('`') {
            let start = i;
            i += 1;
            let inner_start = i;
            while i < segment.len() && !segment[i..].starts_with('`') {
                i += segment[i..].chars().next().map_or(1, |c| c.len_utf8());
            }
            let inner_end = i;
            if i < segment.len() {
                i += 1;
            }
            let inner = segment[inner_start..inner_end].trim();
            if let Some((path, line)) = match_ref_token(inner, session_paths) {
                push_ref_link(&mut out, &path, line);
            } else {
                out.push_str(&segment[start..i]);
            }
            continue;
        }
        if let Some(skip) = skip_existing_link(&segment[i..]) {
            out.push_str(&segment[i..i + skip]);
            i += skip;
            continue;
        }
        if segment[i..].starts_with("http://") || segment[i..].starts_with("https://") {
            let end = url_token_end(&segment[i..]);
            out.push_str(&segment[i..i + end]);
            i += end;
            continue;
        }
        if let Some((token, len)) = scan_bare_ref(&segment[i..], session_paths) {
            let (path, line) = token;
            push_ref_link(&mut out, &path, line);
            i += len;
            continue;
        }
        let ch = segment[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn push_ref_link(out: &mut String, path: &Path, line: Option<u32>) {
    let url = ref_url(path, line);
    let label = ref_label(path, line);
    out.push('[');
    out.push_str(&label);
    out.push_str("](");
    out.push_str(&url);
    out.push(')');
}

fn skip_existing_link(tail: &str) -> Option<usize> {
    if !tail.starts_with('[') {
        return None;
    }
    let close = tail.find("](")?;
    let url_start = close + 2;
    let url_end = tail[url_start..].find(')')? + url_start;
    Some(url_end + 1)
}

fn url_token_end(tail: &str) -> usize {
    tail.char_indices()
        .find(|(_, ch)| ch.is_whitespace() || matches!(ch, ')' | ']' | '"' | '\''))
        .map(|(ix, _)| ix)
        .unwrap_or(tail.len())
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
    fn linkifies_bare_backtick_and_parenthesized_refs() {
        let paths = vec![PathBuf::from("foo/program.js")];
        let text = "See foo/program.js:2, (`foo/program.js:3`), and `foo/program.js:4`.";
        let md = linkify_file_refs(text, &paths);
        assert!(md.contains("[foo/program.js:2](difly-ref:foo/program.js:2)"));
        assert!(md.contains("([foo/program.js:3](difly-ref:foo/program.js:3))"));
        assert!(md.contains("[foo/program.js:4](difly-ref:foo/program.js:4)"));
    }

    #[test]
    fn skips_fenced_blocks_and_existing_http_links() {
        let paths = vec![PathBuf::from("src/a.rs")];
        let text =
            "https://example.com/a.rs:1\n```\nsrc/a.rs:9\n```\n[src/a.rs:2](difly-ref:src/a.rs:2)";
        let md = linkify_file_refs(text, &paths);
        assert!(md.contains("https://example.com/a.rs:1"));
        assert!(md.contains("```\nsrc/a.rs:9\n```"));
        assert!(md.contains("[src/a.rs:2](difly-ref:src/a.rs:2)"));
        assert!(!md.contains("difly-ref:src/a.rs:9"));
    }

    #[test]
    fn leaves_unknown_paths_alone() {
        let paths = vec![PathBuf::from("a.rs")];
        let text = "other/file.rs:1";
        assert_eq!(linkify_file_refs(text, &paths), text);
    }
}
