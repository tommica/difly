//! Assembles read-only diff and merge-conflict context for agent prompts.
use crate::{
    git::{File, Repo},
    model,
    session::Session,
};
use anyhow::{Context, Result};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContextScope {
    Hunk,
    File,
    WholeDiff,
}

pub fn conflict_mode(session: &Session) -> bool {
    session.repo.merge()
        || session.files.iter().any(|f| f.conflict)
        || session
            .file()
            .is_some_and(|f| !model::conflicts(&f.text()).is_empty())
}

const READ_ONLY_PREAMBLE: &str = "\
You are a read-only diff review assistant embedded in Difly (a Git commit editor).

Hard rules:
- Do NOT modify files, stage changes, run commits, or execute mutating shell/git commands.
- Answer from the diff context only; if evidence is missing, say so plainly.
- Prefer comprehension and evidence over generic praise. Cite exact `path/to/file:line` \
references and hunk numbers so the user can verify every claim in the diff.
- Keep answers short: lead with a one-sentence summary, then a few bullet points.
";

pub fn build_context(
    session: &mut Session,
    scope: ContextScope,
    hunk_index: Option<usize>,
    blast: Option<&crate::blast_radius::BlastRadiusReport>,
) -> Result<String> {
    let conflict = conflict_mode(session);
    let mut out = String::new();
    out.push_str(READ_ONLY_PREAMBLE);
    writeln!(out, "\nScope: {:?}", scope)?;
    if conflict {
        out.push_str("\nMode: merge conflict review\n");
        append_merge_context(&session.repo, &mut out)?;
    }
    match scope {
        ContextScope::Hunk => append_hunk(session, hunk_index, &mut out)?,
        ContextScope::File => append_active_file(session, &mut out)?,
        ContextScope::WholeDiff => append_whole_diff(session, &mut out)?,
    }
    if let Some(report) = blast {
        let _ = crate::blast_radius::append_blast_context(&mut out, report);
    }
    Ok(out)
}

fn append_merge_context(repo: &Repo, out: &mut String) -> Result<()> {
    if repo.merge() {
        writeln!(out, "\n## Repository merge state")?;
        writeln!(out, "MERGE_HEAD is present; this is an in-progress merge.")?;
        if let Ok(merge_head) = repo.git(&["rev-parse", "MERGE_HEAD"]) {
            writeln!(
                out,
                "MERGE_HEAD: {}",
                String::from_utf8_lossy(&merge_head).trim()
            )?;
        }
        if let Ok(msg) = repo.git(&["log", "-1", "--format=%s", "MERGE_HEAD"]) {
            writeln!(
                out,
                "Incoming branch tip: {}",
                String::from_utf8_lossy(&msg).trim()
            )?;
        }
    }
    let merge_log = repo.merge_commits()?;
    if !merge_log.is_empty() {
        writeln!(
            out,
            "\n## Recent commits from both sides (`git log --merge`)"
        )?;
        for commit in merge_log.iter().take(12) {
            writeln!(
                out,
                "- {} {}",
                &commit.oid[..8.min(commit.oid.len())],
                commit.subject()
            )?;
        }
    }
    Ok(())
}

fn append_hunk(session: &mut Session, hunk_index: Option<usize>, out: &mut String) -> Result<()> {
    let file_ix = session.active.context("No active file")?;
    append_file_header(session, file_ix, out)?;
    let file = &mut session.files[file_ix];
    session.repo.load_file(file)?;
    let hunk_ix = hunk_index
        .or(session.cursor)
        .filter(|&i| file.hunks.get(i).is_some())
        .unwrap_or(0);
    let hunk = file
        .hunks
        .get(hunk_ix)
        .with_context(|| format!("Hunk {hunk_ix} unavailable"))?;
    writeln!(out, "\n### Focused hunk #{hunk_ix}")?;
    describe_inclusion(file, out)?;
    writeln!(out, "Old lines {}..{}", hunk.old.start + 1, hunk.old.end)?;
    writeln!(out, "New lines {}..{}", hunk.new.start + 1, hunk.new.end)?;
    writeln!(out, "Included for commit: {}", hunk.selected)?;
    if !hunk.removed.is_empty() {
        writeln!(out, "\nRemoved:\n```")?;
        out.push_str(hunk.removed.trim_end());
        out.push_str("\n```\n");
    }
    if !hunk.added.is_empty() {
        writeln!(out, "\nAdded:\n```")?;
        out.push_str(hunk.added.trim_end());
        out.push_str("\n```\n");
    }
    if file.conflict || !model::conflicts(&file.text()).is_empty() {
        append_conflict_stages(&session.repo, file, out)?;
    }
    Ok(())
}

fn append_active_file(session: &mut Session, out: &mut String) -> Result<()> {
    let file_ix = session.active.context("No active file")?;
    append_file_at(session, file_ix, out)
}

fn append_file_at(session: &mut Session, file_ix: usize, out: &mut String) -> Result<()> {
    append_file_header(session, file_ix, out)?;
    let file = &mut session.files[file_ix];
    session.repo.load_file(file)?;
    describe_inclusion(file, out)?;
    writeln!(out, "\n### Unified diff (working tree)")?;
    let patch = similar::TextDiff::from_lines(&file.old_text(), &file.text())
        .unified_diff()
        .header(
            &format!("a/{}", file.path.display()),
            &format!("b/{}", file.path.display()),
        )
        .to_string();
    writeln!(out, "```diff\n{patch}```")?;
    if file.conflict || !model::conflicts(&file.text()).is_empty() {
        append_conflict_stages(&session.repo, file, out)?;
    }
    Ok(())
}

fn append_whole_diff(session: &mut Session, out: &mut String) -> Result<()> {
    writeln!(out, "\n## All changed files in this session")?;
    for (i, snapshot) in session.files.iter().enumerate() {
        let mut file = snapshot.clone();
        if let Err(e) = session.repo.load_preview(&mut file) {
            writeln!(out, "\n### {} (load failed: {e})", file.path.display())?;
            continue;
        }
        if file.binary {
            writeln!(
                out,
                "\n### {} [binary, +{} −{} bytes]",
                file.path.display(),
                file.sizes().1,
                file.sizes().0
            )?;
            continue;
        }
        writeln!(out, "\n### {}", file.path.display())?;
        describe_inclusion(&file, out)?;
        let patch = similar::TextDiff::from_lines(&file.old_text(), &file.text())
            .unified_diff()
            .header(
                &format!("a/{}", file.path.display()),
                &format!("b/{}", file.path.display()),
            )
            .to_string();
        if patch.lines().count() <= 2 {
            writeln!(out, "(no textual diff hunks)")?;
        } else {
            writeln!(out, "```diff\n{patch}```")?;
        }
        if i == session.active.unwrap_or(i)
            && (file.conflict || !model::conflicts(&file.text()).is_empty())
        {
            append_conflict_stages(&session.repo, &file, out)?;
        }
    }
    Ok(())
}

fn append_file_header(session: &Session, file_ix: usize, out: &mut String) -> Result<()> {
    let file = session.files.get(file_ix).context("Unknown file")?;
    writeln!(out, "\n## File: {}", file.path.display())?;
    writeln!(
        out,
        "Tracked: {}  Conflict flag: {}",
        file.tracked, file.conflict
    )?;
    Ok(())
}

fn describe_inclusion(file: &File, out: &mut String) -> Result<()> {
    let selected: Vec<_> = file
        .hunks
        .iter()
        .enumerate()
        .filter(|(_, h)| h.selected)
        .map(|(i, _)| i)
        .collect();
    let excluded: Vec<_> = file
        .hunks
        .iter()
        .enumerate()
        .filter(|(_, h)| !h.selected)
        .map(|(i, _)| i)
        .collect();
    if file.hunks.is_empty() {
        writeln!(out, "File included for commit: {}", file.included())?;
    } else {
        writeln!(
            out,
            "Hunks included for commit: {:?}; excluded: {:?}",
            selected, excluded
        )?;
    }
    Ok(())
}

fn append_conflict_stages(repo: &Repo, file: &File, out: &mut String) -> Result<()> {
    writeln!(out, "\n### Merge conflict stages")?;
    for (label, stage) in [("base", 1_u8), ("ours", 2), ("theirs", 3)] {
        if let Ok(text) = repo.conflict_stage(&file.path, stage) {
            writeln!(out, "\n#### {label}\n```\n{text}```")?;
        }
    }
    let markers = model::conflicts(&file.text());
    if !markers.is_empty() {
        writeln!(
            out,
            "\nUnresolved conflict markers in working tree: {}",
            markers.len()
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Repo;
    use std::process::Command;

    fn init_repo(dir: &std::path::Path) -> Repo {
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

    #[test]
    fn context_includes_hunk_and_inclusion_state() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "add", "a.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "commit", "-m", "init"])
            .output()
            .unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        let mut session = Session::open(dir.path()).unwrap();
        session.activate(0).unwrap();
        session.files[0].hunks[0].selected = false;
        let ctx = build_context(&mut session, ContextScope::Hunk, Some(0), None).unwrap();
        assert!(ctx.contains("read-only"));
        assert!(ctx.contains("excluded"));
        assert!(ctx.contains("two"));
    }

    #[test]
    fn whole_diff_lists_multiple_files() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "add", "."])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "commit", "-m", "init"])
            .output()
            .unwrap();
        std::fs::write(dir.path().join("a.txt"), "a2\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b2\n").unwrap();
        let mut session = Session::open(dir.path()).unwrap();
        let ctx = build_context(&mut session, ContextScope::WholeDiff, None, None).unwrap();
        assert!(ctx.contains("a.txt"));
        assert!(ctx.contains("b.txt"));
    }

    #[test]
    fn blast_radius_context_is_appended() {
        use crate::blast_radius::{BlastRadiusReport, CallerRef};
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "add", "a.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "commit", "-m", "init"])
            .output()
            .unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        let mut session = Session::open(dir.path()).unwrap();
        let mut report = BlastRadiusReport::default();
        report.callers.push(CallerRef {
            path: "src/x.rs".into(),
            line: 9,
            symbol: "fn".into(),
            preview: "fn()".into(),
        });
        report.caller_count_total = 1;
        let ctx =
            build_context(&mut session, ContextScope::WholeDiff, None, Some(&report)).unwrap();
        assert!(ctx.contains("Local static blast radius"));
        assert!(ctx.contains("src/x.rs:9"));
    }

    #[test]
    fn merge_mode_mentions_merge_head() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("f.txt"), "base\n").unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "add", "f.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "commit", "-m", "base"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "checkout", "-b", "side"])
            .output()
            .unwrap();
        std::fs::write(dir.path().join("f.txt"), "ours\n").unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "commit", "-am", "ours"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "checkout", "main"])
            .output()
            .unwrap();
        std::fs::write(dir.path().join("f.txt"), "theirs\n").unwrap();
        Command::new("git")
            .args([
                "-C",
                dir.path().to_str().unwrap(),
                "commit",
                "-am",
                "theirs",
            ])
            .output()
            .unwrap();
        let merge = Command::new("git")
            .args(["-C", dir.path().to_str().unwrap(), "merge", "side"])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "expected conflicting merge");
        let mut session = Session::open(dir.path()).unwrap();
        assert!(conflict_mode(&session));
        session.activate(0).unwrap();
        let ctx = build_context(&mut session, ContextScope::File, None, None).unwrap();
        assert!(ctx.contains("merge conflict"));
        assert!(ctx.contains("MERGE_HEAD"));
    }

    #[test]
    #[ignore = "run scripts/create-demo.sh first; logs demo-files build_context_ms"]
    fn demo_repo_build_context_ms() {
        use crate::session::Session;
        use std::time::Instant;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("demo-files");
        if !root.is_dir() {
            eprintln!("skip: demo-files missing (run scripts/create-demo.sh)");
            return;
        }
        let mut session = Session::open(&root).unwrap();
        let start = Instant::now();
        build_context(&mut session, ContextScope::WholeDiff, None, None).unwrap();
        eprintln!(
            "demo-files build_context_ms={}",
            start.elapsed().as_millis()
        );
    }
}
