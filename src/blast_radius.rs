//! Deterministic local blast-radius analysis from the current diff (no LLM, no network).
use crate::git::{File, Repo};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_SCAN_FILES: usize = 8_000;
const MAX_FILE_BYTES: usize = 512_000;
const MAX_SYMBOLS: usize = 128;
const MAX_DISPLAY_CALLERS: usize = 48;
const HIGH_FAN_IN: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallerRef {
    pub path: PathBuf,
    pub line: u32,
    pub symbol: String,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskSignal {
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub struct BlastRadiusReport {
    pub callers: Vec<CallerRef>,
    pub callers_by_changed_file: HashMap<PathBuf, Vec<CallerRef>>,
    pub caller_count_total: usize,
    pub module_span_count: usize,
    pub risk_signals: Vec<RiskSignal>,
    pub symbols: Vec<String>,
    pub changed_paths: Vec<PathBuf>,
    pub scan_truncated: bool,
}

impl BlastRadiusReport {
    pub fn callers_for_changed_file(&self, path: &Path) -> usize {
        self.callers_by_changed_file
            .get(path)
            .map(|v| v.len())
            .unwrap_or(0)
    }

    pub fn header_pill(&self) -> String {
        let modules = self.module_span_count;
        let callers = self.caller_count_total;
        let mut text = format!("Blast radius: {callers} callers · {modules} modules");
        if self
            .risk_signals
            .iter()
            .any(|s| s.label == "No test files modified")
        {
            text.push_str(" · no tests");
        }
        text
    }

    pub fn top_callers(&self, limit: usize) -> &[CallerRef] {
        let end = limit.min(self.callers.len());
        &self.callers[..end]
    }
}

pub fn analyze(repo: &Repo, files: &[File]) -> BlastRadiusReport {
    let mut report = BlastRadiusReport::default();
    let changed: Vec<PathBuf> = files
        .iter()
        .filter(|f| !f.binary)
        .map(|f| f.path.clone())
        .collect();
    report.changed_paths = changed.clone();
    if changed.is_empty() {
        return report;
    }

    let mut symbol_defs: Vec<(String, PathBuf)> = Vec::new();
    let mut modules: BTreeSet<String> = BTreeSet::new();
    for file in files {
        if file.binary {
            continue;
        }
        modules.insert(module_key(&file.path));
        let mut snapshot = file.clone();
        if repo.load_preview(&mut snapshot).is_err() {
            continue;
        }
        let mut seen_symbol = HashSet::new();
        for hunk in &snapshot.hunks {
            for line in hunk
                .added
                .lines()
                .chain(hunk.removed.lines())
                .map(str::trim)
            {
                for symbol in symbols_from_line(line) {
                    if symbol.len() < 2 || symbol == "self" || symbol == "Self" {
                        continue;
                    }
                    let key = (symbol.clone(), file.path.clone());
                    if seen_symbol.insert(key) {
                        symbol_defs.push((symbol, file.path.clone()));
                    }
                }
            }
        }
        if symbol_defs.len() >= MAX_SYMBOLS {
            break;
        }
    }
    symbol_defs.truncate(MAX_SYMBOLS);
    report.symbols = symbol_defs
        .iter()
        .map(|(s, _)| s.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let Ok(tracked) = repo.list_tracked_files() else {
        return report;
    };
    let changed_set: HashSet<_> = changed.iter().collect();
    let mut scan_count = 0usize;
    let mut seen_refs = HashSet::new();

    for path in tracked {
        if scan_count >= MAX_SCAN_FILES {
            report.scan_truncated = true;
            break;
        }
        if should_skip_scan_path(&path) {
            continue;
        }
        if changed_set.contains(&path) {
            continue;
        }
        let full = repo.root.join(&path);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() as usize > MAX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        scan_count += 1;
        modules.insert(module_key(&path));

        for (symbol, origin) in &symbol_defs {
            for (line_no, line) in text.lines().enumerate() {
                let line_no = line_no as u32 + 1;
                if !line_references_symbol(line, symbol) {
                    continue;
                }
                if is_definition_line(line, symbol) {
                    continue;
                }
                let key = (path.clone(), line_no, symbol.clone());
                if !seen_refs.insert(key) {
                    continue;
                }
                let preview = trim_preview(line);
                let caller = CallerRef {
                    path: path.clone(),
                    line: line_no,
                    symbol: symbol.clone(),
                    preview,
                };
                report.caller_count_total += 1;
                if report.callers.len() < MAX_DISPLAY_CALLERS {
                    report.callers.push(caller.clone());
                }
                report
                    .callers_by_changed_file
                    .entry(origin.clone())
                    .or_default()
                    .push(caller);
            }
        }
    }

    for path in &changed {
        modules.insert(module_key(path));
    }
    report.module_span_count = modules.len();
    report.risk_signals = risk_signals(files, &report, &changed);
    report
}

fn module_key(path: &Path) -> String {
    path.parent()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".into())
}

fn should_skip_scan_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.starts_with(".git/")
        || s.contains("/.git/")
        || s.starts_with("target/")
        || s.contains("/target/")
        || s.starts_with("node_modules/")
        || s.contains("/node_modules/")
    {
        return true;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    matches!(
        name,
        "Cargo.lock"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "Gemfile.lock"
            | "poetry.lock"
    )
}

fn is_test_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.contains("/tests/")
        || s.contains("/test/")
        || s.starts_with("tests/")
        || s.starts_with("test/")
    {
        return true;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    stem.ends_with("_test") || stem.ends_with("_tests") || stem.starts_with("test_")
}

fn is_sensitive_path(path: &Path) -> Option<&'static str> {
    let s = path.to_string_lossy();
    if s.contains(".github/workflows/") {
        return Some("CI workflow");
    }
    if s.contains("/migrations/") || s.contains("migration") {
        return Some("Database migration");
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match name {
        "Cargo.toml" | "package.json" | "go.mod" => return Some("Build manifest"),
        _ => {}
    }
    if s.contains("/auth") || name.contains("secret") || name.contains("credential") {
        return Some("Auth / config");
    }
    None
}

fn risk_signals(
    _files: &[File],
    report: &BlastRadiusReport,
    changed: &[PathBuf],
) -> Vec<RiskSignal> {
    let mut signals = Vec::new();
    let non_test_changed: Vec<_> = changed.iter().filter(|p| !is_test_path(p)).collect();
    if !non_test_changed.is_empty() && !changed.iter().any(|p| is_test_path(p)) {
        signals.push(RiskSignal {
            label: "No test files modified".into(),
        });
    }
    for path in changed {
        if let Some(label) = is_sensitive_path(path) {
            signals.push(RiskSignal {
                label: format!("Sensitive path: {label} ({})", path.display()),
            });
        }
    }
    for path in changed {
        let count = report.callers_for_changed_file(path);
        if count >= HIGH_FAN_IN {
            signals.push(RiskSignal {
                label: format!("Shared surface: {} has {count} caller refs", path.display()),
            });
        }
    }
    if report.caller_count_total >= HIGH_FAN_IN * 2 {
        signals.push(RiskSignal {
            label: format!(
                "Wide fan-in: {0} cross-file caller refs",
                report.caller_count_total
            ),
        });
    }
    if report.scan_truncated {
        signals.push(RiskSignal {
            label: "Scan capped (large repo)".into(),
        });
    }
    signals
}

fn trim_preview(line: &str) -> String {
    let t = line.trim();
    if t.len() <= 96 {
        t.to_string()
    } else {
        format!("{}…", &t[..93])
    }
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn take_ident(s: &str) -> Option<String> {
    let s = s.trim_start();
    let mut chars = s.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() && first != '_' {
        return None;
    }
    let mut ident = String::new();
    ident.push(first);
    for c in chars {
        if c.is_ascii_alphanumeric() || c == '_' {
            ident.push(c);
        } else {
            break;
        }
    }
    if ident.is_empty() { None } else { Some(ident) }
}

fn symbols_from_line(line: &str) -> Vec<String> {
    let line = line.trim();
    let prefixes = [
        "pub async fn ",
        "async fn ",
        "pub unsafe fn ",
        "unsafe fn ",
        "pub fn ",
        "fn ",
        "pub struct ",
        "struct ",
        "pub enum ",
        "enum ",
        "pub trait ",
        "trait ",
        "pub type ",
        "type ",
        "impl ",
        "export async function ",
        "export function ",
        "export class ",
        "export const ",
        "export ",
        "function ",
        "class ",
        "def ",
        "const ",
        "let ",
    ];
    for prefix in prefixes {
        if let Some(rest) = line.strip_prefix(prefix)
            && let Some(id) = take_ident(rest)
        {
            return vec![id];
        }
    }
    vec![]
}

fn is_definition_line(line: &str, symbol: &str) -> bool {
    symbols_from_line(line).iter().any(|s| s == symbol)
}

fn line_references_symbol(line: &str, symbol: &str) -> bool {
    let bytes = line.as_bytes();
    let sym = symbol.as_bytes();
    if sym.is_empty() || sym.len() > bytes.len() {
        return false;
    }
    let mut i = 0;
    while i + sym.len() <= bytes.len() {
        if &bytes[i..i + sym.len()] == sym {
            let before_ok = i == 0 || !is_ident_char(bytes[i - 1]);
            let after_ok = i + sym.len() >= bytes.len() || !is_ident_char(bytes[i + sym.len()]);
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

pub fn append_blast_context(out: &mut String, report: &BlastRadiusReport) -> std::fmt::Result {
    use std::fmt::Write;
    writeln!(out, "\n## Local static blast radius (deterministic scan)")?;
    writeln!(
        out,
        "Callers: {} across {} modules; symbols touched: {:?}",
        report.caller_count_total, report.module_span_count, report.symbols
    )?;
    if !report.risk_signals.is_empty() {
        writeln!(out, "Risk signals:")?;
        for signal in &report.risk_signals {
            writeln!(out, "- {}", signal.label)?;
        }
    }
    writeln!(
        out,
        "\nTop caller sites (use for semantic blast-radius review):"
    )?;
    for caller in report.top_callers(24) {
        writeln!(
            out,
            "- {}:{} `{}` — {}",
            caller.path.display(),
            caller.line,
            caller.symbol,
            caller.preview
        )?;
    }
    if report.caller_count_total > 24 {
        writeln!(
            out,
            "(+{} more caller refs not listed)",
            report.caller_count_total - 24
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Repo;
    use std::process::Command;

    fn init_repo(dir: &Path) -> Repo {
        Command::new("git")
            .args(["init", dir.to_str().unwrap()])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "config", "user.email", "a@b.c"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "config", "user.name", "t"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "branch", "-M", "main"])
            .output()
            .unwrap();
        Repo::open(dir).unwrap()
    }

    fn commit_all(repo: &Path, msg: &str) {
        Command::new("git")
            .args(["-C", repo.to_str().unwrap(), "add", "."])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", repo.to_str().unwrap(), "commit", "-m", msg])
            .output()
            .unwrap();
    }

    #[test]
    fn extracts_rust_symbols_from_lines() {
        assert_eq!(
            symbols_from_line("pub fn helper() {"),
            vec!["helper".to_string()]
        );
        assert_eq!(
            symbols_from_line("struct Widget {"),
            vec!["Widget".to_string()]
        );
    }

    #[test]
    fn detects_cross_file_callers() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn target() {}\npub fn caller() { target(); }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/use.rs"),
            "use crate::target;\npub fn run() { target(); }\n",
        )
        .unwrap();
        commit_all(dir.path(), "init");
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn target() { 1 }\npub fn caller() { target(); }\n",
        )
        .unwrap();
        let repo = Repo::open(dir.path()).unwrap();
        let files = repo.scan().unwrap();
        let report = analyze(&repo, &files);
        assert!(report.caller_count_total >= 1);
        assert!(
            report
                .callers
                .iter()
                .any(|c| c.path == Path::new("src/use.rs"))
        );
    }

    #[test]
    fn module_span_counts_directories() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::create_dir_all(dir.path().join("src/a")).unwrap();
        std::fs::create_dir_all(dir.path().join("src/b")).unwrap();
        std::fs::write(dir.path().join("src/a/x.rs"), "fn a() {}\n").unwrap();
        std::fs::write(dir.path().join("src/b/y.rs"), "fn b() {}\n").unwrap();
        commit_all(dir.path(), "init");
        std::fs::write(dir.path().join("src/a/x.rs"), "fn a() { 1 }\n").unwrap();
        let repo = Repo::open(dir.path()).unwrap();
        let files = repo.scan().unwrap();
        let report = analyze(&repo, &files);
        assert!(report.module_span_count >= 2);
    }

    #[test]
    fn no_tests_signal_when_source_changes_without_tests() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("lib.rs"), "fn work() {}\n").unwrap();
        commit_all(dir.path(), "init");
        std::fs::write(dir.path().join("lib.rs"), "fn work() { 1 }\n").unwrap();
        let repo = Repo::open(dir.path()).unwrap();
        let files = repo.scan().unwrap();
        let report = analyze(&repo, &files);
        assert!(
            report
                .risk_signals
                .iter()
                .any(|s| s.label == "No test files modified")
        );
    }

    #[test]
    fn sensitive_cargo_toml_flagged() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "fn x() {}\n").unwrap();
        commit_all(dir.path(), "init");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname=\"x\"\nversion=\"0.2\"\n",
        )
        .unwrap();
        let repo = Repo::open(dir.path()).unwrap();
        let files = repo.scan().unwrap();
        let report = analyze(&repo, &files);
        assert!(
            report
                .risk_signals
                .iter()
                .any(|s| s.label.contains("Build manifest"))
        );
    }

    #[test]
    fn skips_binary_and_lockfiles() {
        assert!(should_skip_scan_path(Path::new("Cargo.lock")));
        assert!(should_skip_scan_path(Path::new("target/debug/foo")));
    }

    #[test]
    fn context_append_lists_callers() {
        let mut report = BlastRadiusReport {
            caller_count_total: 1,
            module_span_count: 2,
            symbols: vec!["foo".into()],
            ..Default::default()
        };
        report.callers.push(CallerRef {
            path: "src/a.rs".into(),
            line: 3,
            symbol: "foo".into(),
            preview: "foo();".into(),
        });
        let mut out = String::new();
        append_blast_context(&mut out, &report).unwrap();
        assert!(out.contains("src/a.rs:3"));
        assert!(out.contains("deterministic"));
    }
}
