//! Agent drawer coverage for the native UI harness (`ui-tests` feature).
use super::agent_drawer_harness::{
    assert_transcript_overflows, assert_turn_at_viewport_top, click_inline_markdown_link,
    click_ref_chip, click_tree_file, render, scroll_markdown_down, select_reply_excerpt_and_copy,
    send_via_prompt_input,
};
use super::*;
use std::{fs, io::Write, time::Duration};

pub async fn run(
    handle: gpui_kit::AnyWindowHandle,
    view: Entity<DiffApp>,
    temp: &tempfile::TempDir,
    cx: &mut gpui_kit::AsyncApp,
) {
    let script = temp.path().join("mock_agent_drawer.py");
    let mut file = fs::File::create(&script).unwrap();
    writeln!(
        file,
        "import sys\n\
         sys.stdin.read()\n\
         print('### Drawer top marker\\n')\n\
         print('Inline open code.rs:1 midline.\\n')\n\
         print('See `code.rs:1` and (code.rs:2) for refs.\\n')\n\
         print('### Second section\\n')\n\
         print('\\n'.join(f'Filler line {{i}}' for i in range(80)))\n\
         print('\\n## Brief follow-up\\n')\n"
    )
    .unwrap();
    drop(file);

    fs::write(temp.path().join("notes.txt"), "drawer test notes\n").unwrap();

    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.refresh_from_disk(window, cx);
                let notes_index = this
                    .session
                    .files
                    .iter()
                    .position(|f| f.path.file_name().is_some_and(|n| n == "notes.txt"))
                    .expect("notes.txt in session after refresh");
                this.activate(notes_index, window, cx);
                this.settings.agent = difly::settings::AgentSettings {
                    command: difly::agent::test_sync::mock_interpreter_command(&script),
                    ..difly::settings::AgentSettings::default()
                };
                this.agent_open = true;
                cx.notify();
            });
            render(window, cx);
        })
        .unwrap();

    wait_for_drawer_probes(&handle, &view, cx).await;

    handle
        .update(cx, |_, window, cx| {
            send_via_prompt_input(window, &view, cx, "drawer smoke");
        })
        .unwrap();

    wait_until_agent_done(&handle, &view, cx).await;
    wait_until_first_turn_ready(&handle, &view, cx).await;

    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, _cx| {
                assert!(!this.agent_running, "agent turn should finish");
                assert_eq!(this.agent_turns.len(), 1);
                assert!(
                    this.agent_turns[0].reply.contains("Drawer top marker"),
                    "unexpected reply: {}",
                    this.agent_turns[0].reply
                );
            });
            assert_transcript_overflows(&view, cx);
            assert_turn_at_viewport_top(&view, cx, 0);
            if let Ok(path) = std::env::var("AGENT_DRAWER_SCREENSHOT") {
                let _ = std::process::Command::new("scrot")
                    .arg(path.as_str())
                    .status();
            }

            let other_file_index = view
                .read(cx)
                .session
                .files
                .iter()
                .position(|f| f.path.file_name().is_some_and(|n| n == "notes.txt"))
                .expect("notes.txt in session");
            let code_file_index = view
                .read(cx)
                .session
                .files
                .iter()
                .position(|f| f.path.file_name().is_some_and(|n| n == "code.rs"))
                .expect("code.rs in session");
            assert_ne!(
                view.read(cx).session.active,
                Some(code_file_index),
                "precondition: opened on notes.txt, not code.rs"
            );
            click_tree_file(window, &view, cx, &format!("file:{other_file_index}"));
            render(window, cx);
            assert_eq!(
                view.read(cx).session.active,
                Some(other_file_index),
                "file tree click should switch the active file"
            );

            click_inline_markdown_link(window, &view, cx, 0, code_file_index);
            render(window, cx);
            assert_eq!(
                view.read(cx).session.active,
                Some(code_file_index),
                "inline markdown link should jump to code.rs"
            );

            click_tree_file(window, &view, cx, &format!("file:{other_file_index}"));
            render(window, cx);
            click_ref_chip(window, &view, cx, 1);
            render(window, cx);
            assert_eq!(
                view.read(cx).session.active,
                Some(code_file_index),
                "ref chip should jump back to code.rs:2"
            );

            let copied = select_reply_excerpt_and_copy(window, &view, cx, 0);
            let reply = &view.read(cx).agent_turns[0].reply;
            assert!(
                reply.contains(copied.trim())
                    || copied
                        .split_whitespace()
                        .filter(|w| w.len() > 3)
                        .any(|w| reply.contains(w)),
                "selection/copy should capture part of the visible reply (copied={copied:?})"
            );

            let before_wheel = view.read(cx).agent_reply_scroll_y();
            scroll_markdown_down(window, &view, cx);
            let after_wheel = view.read(cx).agent_reply_scroll_y();
            assert!(
                after_wheel < before_wheel,
                "wheel scroll should move the transcript (before={before_wheel}, after={after_wheel})"
            );

            send_via_prompt_input(window, &view, cx, "second turn");
        })
        .unwrap();

    wait_until_agent_done(&handle, &view, cx).await;
    wait_until_second_turn_ready(&handle, &view, cx).await;
    wait_until_turn_top_aligned(&handle, &view, cx, 1).await;

    handle
        .update(cx, |_, _window, cx| {
            view.update(cx, |this, _cx| {
                assert_eq!(this.agent_turns.len(), 2);
                assert!(!this.agent_running);
            });
            assert_turn_at_viewport_top(&view, cx, 1);
        })
        .unwrap();

    assert_ui_responsive_during_slow_agent_turn(&handle, &view, temp, cx).await;
}

/// Regression: a silent agent used to block the GPUI executor via `rx.recv()`.
async fn assert_ui_responsive_during_slow_agent_turn(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    temp: &tempfile::TempDir,
    cx: &mut gpui_kit::AsyncApp,
) {
    let script = temp.path().join("mock_agent_slow.py");
    let mut file = fs::File::create(&script).unwrap();
    writeln!(
        file,
        "import sys, time\n\
         sys.stdin.read()\n\
         print('slow agent started\\n', flush=True)\n\
         time.sleep(2.5)\n\
         print('slow agent done\\n', flush=True)\n"
    )
    .unwrap();
    drop(file);

    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.refresh_from_disk(window, cx);
                this.settings.agent = difly::settings::AgentSettings {
                    command: difly::agent::test_sync::mock_interpreter_command(&script),
                    ..difly::settings::AgentSettings::default()
                };
                this.agent_open = true;
                cx.notify();
            });
            render(window, cx);
        })
        .unwrap();

    wait_for_drawer_probes(handle, view, cx).await;
    wait_for_tree_probes(handle, view, cx).await;

    handle
        .update(cx, |_, window, cx| {
            send_via_prompt_input(window, view, cx, "slow agent check");
            let target = view.update(cx, |this, cx| {
                assert!(
                    this.agent_running,
                    "expected running=true immediately after send (status={:?})",
                    this.agent_status
                );
                assert!(
                    this.session.files.len() >= 2,
                    "expected at least two changed files"
                );
                let active = this.session.active.unwrap_or(0);
                let target = if active == 0 { 1 } else { 0 };
                this.activate(target, window, cx);
                assert_eq!(this.session.active, Some(target));
                assert!(
                    this.agent_running,
                    "file switch should not block the in-flight agent turn"
                );
                target
            });
            click_tree_file(window, view, cx, &format!("file:{target}"));
            render(window, cx);
            assert_eq!(
                view.read(cx).session.active,
                Some(target),
                "file tree clicks should work during an in-flight agent turn"
            );
            assert!(
                view.read(cx).agent_running,
                "agent turn should still be running after UI interaction"
            );
        })
        .unwrap();

    wait_until_agent_done(handle, view, cx).await;

    handle
        .update(cx, |_, _, cx| {
            let reply = &view.read(cx).agent_turns.last().expect("turn").reply;
            assert!(
                reply.contains("slow agent started") && reply.contains("slow agent done"),
                "slow mock should eventually stream output (reply={reply:?})"
            );
        })
        .unwrap();
}

async fn wait_for_tree_probes(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
) {
    for _ in 0..60 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, window, cx| {
                render(window, cx);
                view.read(cx).agent_ui_probe.tree_files.len() >= 2
            })
            .unwrap();
        if ready {
            return;
        }
    }
    panic!("file tree layout probes never populated");
}

async fn wait_for_drawer_probes(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
) {
    for _ in 0..60 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, window, cx| {
                render(window, cx);
                let probe = &view.read(cx).agent_ui_probe;
                probe.prompt.is_some() && probe.send.is_some() && probe.scroll.is_some()
            })
            .unwrap();
        if ready {
            return;
        }
    }
    panic!("agent drawer layout probes never populated");
}

async fn wait_until_agent_done(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
) {
    for _ in 0..100 {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let done = handle
            .update(cx, |_, _, cx| !view.read(cx).agent_running)
            .unwrap();
        if done {
            break;
        }
    }
}

async fn wait_until_first_turn_ready(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
) {
    for _ in 0..80 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, window, cx| {
                render(window, cx);
                let this = view.read(cx);
                !this.agent_running
                    && this.agent_turns.len() == 1
                    && this.agent_turns[0].reply.contains("Drawer top marker")
                    && this.agent_ui_probe.scroll.is_some()
                    && this.agent_turns[0].reply.contains("Filler line 79")
            })
            .unwrap();
        if ready {
            return;
        }
    }
    panic!("first agent turn did not lay out with overflowing transcript content");
}

async fn wait_until_second_turn_ready(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
) {
    for _ in 0..80 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, window, cx| {
                render(window, cx);
                let this = view.read(cx);
                this.agent_turns.len() == 2 && !this.agent_running
            })
            .unwrap();
        if ready {
            return;
        }
    }
    panic!("second agent turn did not finish");
}

async fn wait_until_turn_top_aligned(
    handle: &gpui_kit::AnyWindowHandle,
    view: &Entity<DiffApp>,
    cx: &mut gpui_kit::AsyncApp,
    turn_index: usize,
) {
    for _ in 0..160 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let aligned = handle
            .update(cx, |_, window, cx| {
                render(window, cx);
                let this = view.read(cx);
                let Some(scroll_top) = this.agent_ui_probe.scroll.map(|b| b.origin.y) else {
                    return false;
                };
                this.agent_turn_top_aligned(turn_index, scroll_top)
            })
            .unwrap();
        if aligned {
            return;
        }
    }
    handle
        .update(cx, |_, window, cx| {
            render(window, cx);
            let this = view.read(cx);
            let scroll_top = this.agent_ui_probe.scroll.map(|b| b.origin.y);
            let turn = this.agent_reply_scroll.bounds_for_item(turn_index);
            let offset = this.agent_reply_scroll_y();
            eprintln!(
                "turn {turn_index} alignment debug: scroll_top={scroll_top:?} turn_bounds={turn:?} offset={offset}"
            );
        })
        .ok();
    panic!("turn {turn_index} did not align to the scroll viewport top");
}
