//! Agent drawer coverage for the native UI harness (`ui-tests` feature).
use super::*;
use std::{cell::Cell, fs, io::Write, time::Duration};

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
         print('**Short answer** belongs at the top.\\n')\n\
         print('See `code.rs:1` and (code.rs:2) for refs.\\n')\n\
         print('\\n'.join(f'Filler line {{i}}' for i in range(36)))\n"
    )
    .unwrap();
    drop(file);

    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.settings.agent = difly::settings::AgentSettings {
                    command: difly::agent::test_sync::mock_interpreter_command(&script),
                    ..difly::settings::AgentSettings::default()
                };
                this.agent_open = true;
                this.agent_send_prompt("drawer smoke".into(), window, cx);
            });
        })
        .unwrap();

    for _ in 0..80 {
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

    let scroll_after_wheel = Cell::new(px(0.));

    for _ in 0..30 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, _, cx| {
                let this = view.read(cx);
                !this.agent_running
                    && this.agent_turns.len() == 1
                    && this.agent_turns[0].reply.contains("Drawer top marker")
                    && this.agent_transcript_at_top()
            })
            .unwrap();
        if ready {
            break;
        }
    }

    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| {
                assert!(!this.agent_running, "agent turn should finish");
                assert_eq!(this.agent_turns.len(), 1);
                assert!(
                    this.agent_turns[0].reply.contains("Drawer top marker"),
                    "unexpected reply: {}",
                    this.agent_turns[0].reply
                );
                assert!(
                    this.agent_transcript_at_top(),
                    "transcript should open at the top of the turn, scroll_y={}",
                    this.agent_reply_scroll_y()
                );
                if let Ok(path) = std::env::var("AGENT_DRAWER_SCREENSHOT") {
                    let _ = std::process::Command::new("scrot")
                        .arg(path.as_str())
                        .status();
                }

                let before_wheel = this.agent_reply_scroll_y();
                let mut offset = this.agent_reply_scroll.offset();
                offset.y -= px(80.);
                this.agent_reply_scroll.set_offset(offset);
                cx.notify();
                let after_wheel = this.agent_reply_scroll_y();
                assert!(
                    after_wheel < before_wheel,
                    "wheel-style scroll should move the transcript (before={before_wheel}, after={after_wheel})"
                );
                scroll_after_wheel.set(after_wheel);

                this.agent_jump_ref(std::path::Path::new("code.rs"), Some(2), window, cx);
                assert_eq!(this.session.active, Some(0));

                this.agent_send_prompt("second turn".into(), window, cx);
            });
        })
        .unwrap();

    for _ in 0..80 {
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

    let wheeled = scroll_after_wheel.get();
    for _ in 0..30 {
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let ready = handle
            .update(cx, |_, _, cx| {
                let this = view.read(cx);
                this.agent_turns.len() == 2
                    && !this.agent_running
                    && this.agent_reply_scroll_y() < wheeled
            })
            .unwrap();
        if ready {
            break;
        }
    }

    handle
        .update(cx, |_, _, cx| {
            view.update(cx, |this, cx| {
                assert_eq!(this.agent_turns.len(), 2);
                let scroll_y = this.agent_reply_scroll_y();
                assert!(
                    scroll_y < wheeled,
                    "second turn should scroll to its start, not keep the manual wheel position (wheeled={wheeled}, now={scroll_y})"
                );
                let max = this.agent_reply_scroll.max_offset().y;
                if max < px(0.) {
                    assert!(
                        (scroll_y - max).abs() > px(28.),
                        "second turn should not leave the transcript pinned to the bottom"
                    );
                }
                cx.notify();
            });
        })
        .unwrap();
}
