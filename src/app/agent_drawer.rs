//! Read-only diff agent bottom drawer (CLI or ACP backend).
use super::*;
#[cfg(feature = "ui-tests")]
use std::collections::HashMap;

pub(crate) fn track_probe<F>(probe_view: Entity<DiffApp>, write: F) -> impl IntoElement
where
    F: Fn(&mut DiffApp, Bounds<Pixels>) + Clone + 'static,
{
    #[cfg(feature = "ui-tests")]
    {
        canvas(
            move |bounds, window, cx| {
                let write = write.clone();
                let probe_view = probe_view.clone();
                window.defer(cx, move |_, cx| {
                    probe_view.update(cx, |this, cx| {
                        write(this, bounds);
                        cx.notify();
                    });
                });
            },
            |_, _, _, _| (),
        )
        .absolute()
        .size_full()
        .top_0()
        .left_0()
    }
    #[cfg(not(feature = "ui-tests"))]
    {
        let _ = (probe_view, write);
        div()
    }
}

#[derive(Default)]
pub(super) struct AgentUiProbe {
    pub scroll: Option<Bounds<Pixels>>,
    pub markdown: HashMap<u32, Bounds<Pixels>>,
    pub ref_chips: HashMap<u32, Bounds<Pixels>>,
    pub prompt: Option<Bounds<Pixels>>,
    pub send: Option<Bounds<Pixels>>,
    pub stop: Option<Bounds<Pixels>>,
    pub tree_files: HashMap<String, Bounds<Pixels>>,
}
use difly::agent::{
    ActiveAgentBackend, AgentEvent, AgentRequest, ContextScope, DIFLY_REF_SCHEME, build_context,
    conflict_mode, linkify_file_refs, parse_refs,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::base::text::{TextView, TextViewState, TextViewStyle};
use gpui_kit::component::input::Input;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug)]
pub(super) struct AgentTurn {
    pub user: String,
    pub reply: String,
    pub reply_view: Entity<TextViewState>,
    pub traces: Vec<String>,
    pub trace_open: bool,
    pub refs: Vec<difly::agent::FileRef>,
}

impl DiffApp {
    pub(super) fn toggle_agent(&mut self, cx: &mut Context<Self>) {
        self.agent_open = !self.agent_open;
        cx.notify();
    }

    pub(super) fn agent_backend_label(&self) -> SharedString {
        let backend = ActiveAgentBackend::new(&self.settings.agent);
        format!("{} · {}", backend.kind_label(), backend.command_label()).into()
    }

    fn agent_conflict(&self) -> bool {
        conflict_mode(&self.session)
    }

    pub(super) fn agent_quick_prompts(&self) -> Vec<(&'static str, &'static str)> {
        if self.agent_conflict() {
            vec![
                (
                    "Explain ours vs theirs",
                    "Explain ours vs theirs for the active conflict: what each side changed, \
where they disagree, and cite file:line evidence from the diff context.",
                ),
                (
                    "Safe to combine?",
                    "Can these sides be combined safely? List merge risks, missing tests, and \
invariants that could break. Cite file:line references only.",
                ),
                (
                    "Check callers",
                    "Which callers or tests outside this file are affected by resolving the \
conflict either way? Cite file:line refs from the diff context.",
                ),
            ]
        } else {
            vec![
                (
                    "Explain change",
                    "Explain what actually changed and why in plain English. Walk through the \
diff with file:line references; no generic praise.",
                ),
                (
                    "Blast radius",
                    "What callers, tests, and invariants outside this diff could be affected? \
Cite concrete file:line references.",
                ),
                (
                    "Try to break it",
                    "Adversarial review: the sharpest bug, edge case, or non-idiomatic pattern \
you see. No generic praise; cite file:line evidence.",
                ),
            ]
        }
    }

    pub(super) fn agent_send_prompt(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.agent_running {
            return;
        }
        self.agent_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.start_agent_turn(prompt, window, cx);
    }

    fn start_agent_turn(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let backend = ActiveAgentBackend::new(&self.settings.agent);
        if !backend.is_configured() {
            self.agent_inline_help();
            cx.notify();
            return;
        }
        let hunk_cursor = self.session.cursor;
        let context = match build_context(
            &mut self.session,
            self.agent_scope,
            hunk_cursor,
            Some(&self.blast_radius),
        ) {
            Ok(context) => context,
            Err(e) => {
                self.agent_status = format!("Could not build diff context: {e:#}").into();
                cx.notify();
                return;
            }
        };
        let request = AgentRequest {
            repo_root: self.session.repo.root.clone(),
            user_prompt: prompt.clone(),
            context,
            scope: self.agent_scope,
            conflict_mode: self.agent_conflict(),
        };
        let epoch = self.agent_turn_epoch.wrapping_add(1);
        self.agent_turn_epoch = epoch;
        self.agent_status = "Streaming…".into();
        self.agent_running = true;
        self.agent_streaming.clear();
        self.agent_traces.clear();
        self.agent_trace_open = false;
        self.agent_run = None;
        let reply_view = cx.new(|cx| TextViewState::markdown("", cx));
        let turn_index = self.agent_turns.len();
        self.agent_turns.push(AgentTurn {
            user: prompt,
            reply: String::new(),
            reply_view,
            traces: vec![],
            trace_open: false,
            refs: vec![],
        });
        self.agent_scroll_follow = false;
        self.agent_scroll_turn_pending = Some(turn_index);
        cx.notify();

        let agent_settings = self.settings.agent.clone();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::ZERO)
                .await;

            let run_result = cx
                .background_executor()
                .spawn(async move { ActiveAgentBackend::new(&agent_settings).run(request) })
                .await;
            let (rx, handle) = match run_result {
                Ok(pair) => pair,
                Err(message) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        if this.agent_turn_epoch != epoch {
                            return;
                        }
                        this.fail_agent_turn(message, cx);
                    });
                    return;
                }
            };

            let adopt = this
                .update_in(cx, |this, _, _| this.agent_turn_epoch == epoch)
                .unwrap_or(false);
            if !adopt {
                handle.cancel();
                return;
            }
            let _ = this.update_in(cx, |this, _, _| {
                this.agent_run = Some(handle);
            });

            let (async_tx, async_rx) = smol::channel::unbounded();
            std::thread::spawn(move || {
                while let Ok(event) = rx.recv() {
                    if async_tx.send_blocking(event).is_err() {
                        break;
                    }
                }
            });

            while let Ok(event) = async_rx.recv().await {
                let done = this
                    .update_in(cx, |this, _, cx| {
                        if this.agent_turn_epoch != epoch {
                            return true;
                        }
                        let finished = matches!(&event, AgentEvent::Finished);
                        this.dispatch_agent_event(event, cx);
                        if finished {
                            this.finish_agent_turn(cx);
                        }
                        cx.notify();
                        finished
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::ZERO)
                    .await;
            }
        })
        .detach();
    }

    fn fail_agent_turn(&mut self, message: String, cx: &mut Context<Self>) {
        self.agent_running = false;
        self.agent_run = None;
        self.agent_streaming.clear();
        self.agent_traces.clear();
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.traces.clear();
        }
        self.agent_status = message.into();
        cx.notify();
    }

    fn dispatch_agent_event(&mut self, event: AgentEvent, cx: &mut Context<Self>) {
        match event {
            AgentEvent::TextDelta(delta) => {
                self.agent_streaming.push_str(&delta);
                if let Some(turn) = self.agent_turns.last() {
                    let view = turn.reply_view.clone();
                    let delta = delta.clone();
                    view.update(cx, |state, cx| state.push_str(&delta, cx));
                }
                if self.agent_scroll_follow {
                    self.agent_reply_scroll.scroll_to_bottom();
                }
            }
            AgentEvent::Trace(line) => self.agent_traces.push(line),
            AgentEvent::Error(message) => {
                self.agent_status = message.into();
            }
            AgentEvent::Finished => {}
        }
        cx.notify();
    }

    fn finish_agent_turn(&mut self, cx: &mut Context<Self>) {
        self.agent_running = false;
        self.agent_run = None;
        let paths = self.agent_session_paths();
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.reply = std::mem::take(&mut self.agent_streaming);
            turn.traces = std::mem::take(&mut self.agent_traces);
            turn.refs = parse_refs(&turn.reply, &paths);
            let linked = linkify_file_refs(&turn.reply, &paths);
            let reply_view = turn.reply_view.clone();
            reply_view.update(cx, |state, cx| state.set_text(&linked, cx));
        }
        if self.agent_status == "Streaming…" {
            self.agent_status = "Ready".into();
        }
        self.agent_scroll_follow = false;
        self.agent_scroll_turn_pending = Some(self.agent_turns.len().saturating_sub(1));
    }

    #[cfg(feature = "ui-tests")]
    pub(super) fn agent_reply_scroll_y(&self) -> Pixels {
        self.agent_reply_scroll.offset().y
    }

    #[cfg(feature = "ui-tests")]
    pub(super) fn agent_turn_top_aligned(&self, turn_index: usize, scroll_top: Pixels) -> bool {
        let Some(turn_bounds) = self.agent_reply_scroll.bounds_for_item(turn_index) else {
            return false;
        };
        let visible_top = turn_bounds.origin.y + self.agent_reply_scroll.offset().y;
        (visible_top - scroll_top).abs() <= px(12.)
    }

    pub(super) fn agent_stop(&mut self, cx: &mut Context<Self>) {
        self.agent_turn_epoch = self.agent_turn_epoch.wrapping_add(1);
        if let Some(handle) = self.agent_run.take() {
            handle.cancel();
        }
        self.finish_agent_turn(cx);
        self.agent_status = "Stopped".into();
        cx.notify();
    }

    fn agent_session_paths(&self) -> Vec<PathBuf> {
        self.session.files.iter().map(|f| f.path.clone()).collect()
    }

    fn agent_inline_help(&mut self) {
        let path = self.settings_path.display();
        self.agent_status = format!(
            "Configure an `agent` section in {path} (CLI example: backend = \"cli\", \
command = [\"claude\", \"-p\"]; ACP example: backend = \"acp\", command = [\"opencode\", \"acp\"]). \
The drawer stays read-only — no file edits."
        )
        .into();
    }

    pub(super) fn agent_jump_ref(
        &mut self,
        path: &std::path::Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let relative = path
            .strip_prefix(&self.session.repo.root)
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| path.to_path_buf());
        if let Some(index) = self
            .session
            .files
            .iter()
            .position(|f| f.path == relative || f.path == path || f.path.ends_with(&relative))
        {
            self.activate(index, window, cx);
            self.jump_editor_line(line, window, cx);
            cx.notify();
            return;
        }
        let full = self.session.repo.root.join(&relative);
        if full.is_file()
            && let Ok(text) = std::fs::read_to_string(&full)
        {
            let language = super::language::detect(&relative, &text);
            self.old.update(cx, |s, cx| {
                s.set_value(text.clone(), window, cx);
                s.set_highlighter(language.clone(), cx);
            });
            self.working.update(cx, |s, cx| {
                s.set_value(text, window, cx);
                s.set_highlighter(language, cx);
            });
            self.jump_editor_line(line, window, cx);
            self.status = format!(
                "Caller ref: {} (read-only preview — not in this diff)",
                relative.display()
            )
            .into();
            cx.notify();
        }
    }

    fn jump_editor_line(&mut self, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = line else {
            return;
        };
        let text = self.working.read(cx).value().to_string();
        let line_ix = line.saturating_sub(1) as usize;
        let start = text
            .lines()
            .take(line_ix)
            .map(|l| l.len() + 1)
            .sum::<usize>()
            .min(text.len());
        let end = text[start..]
            .find('\n')
            .map(|n| start + n)
            .unwrap_or(text.len());
        for editor in [self.old.clone(), self.working.clone()] {
            editor.update(cx, |s, cx| {
                s.set_cursor_position(Position::new(line_ix as u32, 0), window, cx);
                s.set_selected_range(start..end, cx);
            });
        }
    }

    pub(super) fn agent_drawer(
        &self,
        palette: super::view::Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let conflict = self.agent_conflict();
        let title = if conflict {
            "Agent · Merge conflict"
        } else {
            "Agent"
        };
        let scope = self.agent_scope;
        let view = cx.entity();
        let quick = self.agent_quick_prompts();
        let backend_label = self.agent_backend_label();
        let turns = &self.agent_turns;
        let traces = self.agent_traces.clone();
        let reply_scroll = self.agent_reply_scroll.clone();
        let scroll_entity = view.clone();
        let trace_open = self.agent_trace_open;
        let running = self.agent_running;

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.panel)
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(36.))
                    .px_3()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(scope_button(
                        view.clone(),
                        0,
                        "Hunk",
                        ContextScope::Hunk,
                        scope,
                        cx,
                    ))
                    .child(scope_button(
                        view.clone(),
                        1,
                        "File",
                        ContextScope::File,
                        scope,
                        cx,
                    ))
                    .child(scope_button(
                        view.clone(),
                        2,
                        "Whole diff",
                        ContextScope::WholeDiff,
                        scope,
                        cx,
                    ))
                    .when(self.blast_radius.caller_count_total > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .px_2()
                                .py_0p5()
                                .rounded(px(10.))
                                .bg(cx.theme().background)
                                .border_1()
                                .border_color(palette.border)
                                .text_color(palette.muted)
                                .child(format!(
                                    "Context: diff + {} static callers",
                                    self.blast_radius.caller_count_total
                                )),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.))
                            .px_2()
                            .py_0p5()
                            .rounded(px(10.))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(palette.border)
                            .text_color(palette.muted)
                            .child(backend_label.clone()),
                    )
                    .child(
                        Button::new("hide-agent")
                            .label("Hide")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_agent(cx))),
                    ),
            )
            .child({
                let mut col = div()
                    .id("agent-reply-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&reply_scroll)
                    .on_scroll({
                        let reply_scroll = reply_scroll.clone();
                        move |_, _, cx| {
                            scroll_entity.update(cx, |this, cx| {
                                this.agent_scroll_follow = agent_scroll_is_at_bottom(&reply_scroll);
                                cx.notify();
                            });
                        }
                    })
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_3();
                if turns.is_empty() && !running {
                    col = col.child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(self.agent_status.clone()),
                    );
                }
                for (i, turn) in turns.iter().enumerate() {
                    let turn_view = view.clone();
                    col = col.child(
                        div()
                            .id(("agent-turn", i as u32))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child("You"),
                            )
                            .child(div().text_size(px(12.)).child(turn.user.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child("Agent"),
                            )
                            .child(agent_markdown_view(
                                i as u32,
                                &turn.reply_view,
                                palette,
                                turn_view,
                                cx,
                            ))
                            .when(!turn.traces.is_empty(), |d| {
                                d.child(trace_toggle(
                                    view.clone(),
                                    turn.trace_open,
                                    turn.traces.join(" · "),
                                    palette,
                                    true,
                                ))
                                .when(turn.trace_open, |d| {
                                    d.child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(palette.muted)
                                            .child(turn.traces.join("\n")),
                                    )
                                })
                            })
                            .when(!turn.refs.is_empty(), |d| {
                                d.child(ref_chips(view.clone(), turn.refs.clone(), palette, cx))
                            }),
                    );
                }
                if running && !traces.is_empty() {
                    col = col.child(trace_toggle(
                        view.clone(),
                        trace_open,
                        traces.join(" · "),
                        palette,
                        false,
                    ));
                    if trace_open {
                        col = col.child(
                            div()
                                .text_size(px(10.))
                                .text_color(palette.muted)
                                .child(traces.join("\n")),
                        );
                    }
                }
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(cfg!(feature = "ui-tests"), {
                        let probe_view = view.clone();
                        move |d| {
                            d.child(track_probe(probe_view, |this, bounds| {
                                this.agent_ui_probe.scroll = Some(bounds);
                            }))
                        }
                    })
                    .child(col)
            })
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .px_3()
                    .pb_1()
                    .children(quick.into_iter().enumerate().map(|(i, (label, prompt))| {
                        let view = view.clone();
                        let prompt = prompt.to_string();
                        Button::new(("agent-quick", i as u32))
                            .label(label)
                            .xsmall()
                            .ghost()
                            .disabled(running)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| {
                                    this.agent_send_prompt(prompt.clone(), window, cx);
                                });
                            })
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(palette.border)
                    .child({
                        let probe_view = view.clone();
                        div()
                            .relative()
                            .id("agent-prompt")
                            .flex_1()
                            .when(cfg!(feature = "ui-tests"), {
                                let probe_view = probe_view.clone();
                                move |d| {
                                    d.child(track_probe(probe_view, |this, bounds| {
                                        this.agent_ui_probe.prompt = Some(bounds);
                                    }))
                                }
                            })
                            .child(
                                Input::new(&self.agent_input)
                                    .w_full()
                                    .small()
                                    .disabled(running),
                            )
                    })
                    .child(if running {
                        let probe_view = view.clone();
                        div()
                            .relative()
                            .when(cfg!(feature = "ui-tests"), {
                                let probe_view = probe_view.clone();
                                move |d| {
                                    d.child(track_probe(probe_view, |this, bounds| {
                                        this.agent_ui_probe.stop = Some(bounds);
                                    }))
                                }
                            })
                            .child(
                                Button::new("agent-stop")
                                    .label("Stop")
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, _, cx| this.agent_stop(cx))),
                            )
                    } else {
                        let probe_view = view.clone();
                        div()
                            .relative()
                            .when(cfg!(feature = "ui-tests"), {
                                let probe_view = probe_view.clone();
                                move |d| {
                                    d.child(track_probe(probe_view, |this, bounds| {
                                        this.agent_ui_probe.send = Some(bounds);
                                    }))
                                }
                            })
                            .child(Button::new("agent-send").label("Send").xsmall().on_click(
                                cx.listener(|this, _, window, cx| {
                                    let prompt = this.agent_input.read(cx).value().to_string();
                                    this.agent_send_prompt(prompt, window, cx);
                                }),
                            ))
                    }),
            )
    }
}

fn agent_scroll_is_at_bottom(scroll: &ScrollHandle) -> bool {
    let offset = scroll.offset().y;
    let max = scroll.max_offset().y;
    if max >= px(0.) {
        return true;
    }
    (offset - max).abs() <= px(28.)
}

fn compact_agent_text_style(
    cx: &mut Context<DiffApp>,
    palette: super::view::Palette,
) -> TextViewStyle {
    let theme = cx.theme();
    let code_bg = theme.accent.opacity(0.35);
    TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(palette.muted)
        .with_link(theme.primary)
        .with_code_background(code_bg)
        .with_border(palette.border)
        .with_paragraph_gap(rems(0.35))
        .with_dark(matches!(theme.mode, gpui_kit::component::ThemeMode::Dark))
        .with_heading(|level| {
            StyleRefinement::default()
                .text_size(px(11.5 + (3_u8.saturating_sub(level.min(3))) as f32))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .with_inline_code_style(
            StyleRefinement::default()
                .text_size(px(11.))
                .font_family(theme.mono_font_family.clone()),
        )
        .with_inline_code(gpui::HighlightStyle {
            background_color: Some(code_bg),
            ..Default::default()
        })
}

fn agent_markdown_view(
    turn_index: u32,
    state: &Entity<TextViewState>,
    palette: super::view::Palette,
    view: Entity<DiffApp>,
    cx: &mut Context<DiffApp>,
) -> impl IntoElement {
    let style = compact_agent_text_style(cx, palette);
    let probe_view = view.clone();
    div()
        .relative()
        .id(("agent-markdown", turn_index))
        .when(cfg!(feature = "ui-tests"), {
            let probe_view = probe_view.clone();
            move |d| {
                d.child(track_probe(probe_view, {
                    let turn_index = turn_index;
                    move |this, bounds| {
                        this.agent_ui_probe.markdown.insert(turn_index, bounds);
                    }
                }))
            }
        })
        .child(
            TextView::new(state)
                .selectable(true)
                .style(style)
                .text_size(px(12.))
                .image_source(|_| gpui::ImageSource::Custom(Arc::new(|_, _| None)))
                .on_link_click({
                    let view = view.clone();
                    move |url, _, window, cx| {
                        if let Some((path, line)) = parse_difly_ref(url.as_ref()) {
                            view.update(cx, |this, cx| {
                                this.agent_jump_ref(&path, line, window, cx);
                            });
                        }
                    }
                }),
        )
}

fn parse_difly_ref(url: &str) -> Option<(PathBuf, Option<u32>)> {
    let rest = url.strip_prefix(DIFLY_REF_SCHEME)?;
    match rest.rsplit_once(':') {
        Some((path, line)) if line.chars().all(|c| c.is_ascii_digit()) && !path.is_empty() => {
            Some((PathBuf::from(path), line.parse().ok()))
        }
        _ => Some((PathBuf::from(rest), None)),
    }
}

fn scope_button(
    view: Entity<DiffApp>,
    id: u32,
    label: &'static str,
    scope: ContextScope,
    active: ContextScope,
    cx: &mut Context<DiffApp>,
) -> impl IntoElement {
    let selected = scope == active;
    Button::new(("agent-scope", id))
        .label(label)
        .xsmall()
        .ghost()
        .when(selected, |b| b.bg(cx.theme().accent))
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.agent_scope = scope;
                cx.notify();
            });
        })
}

fn trace_toggle(
    view: Entity<DiffApp>,
    open: bool,
    summary: String,
    palette: super::view::Palette,
    historical: bool,
) -> impl IntoElement {
    let marker = if open { "▾" } else { "▸" };
    div().w_full().flex().justify_start().child(
        Button::new(if historical {
            "agent-trace-history"
        } else {
            "agent-trace-live"
        })
        .label(format!("{marker} {summary}"))
        .ghost()
        .xsmall()
        .text_color(palette.muted)
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
                if historical {
                    if let Some(turn) = this.agent_turns.last_mut() {
                        turn.trace_open = !turn.trace_open;
                    }
                } else {
                    this.agent_trace_open = !this.agent_trace_open;
                }
                cx.notify();
            });
        }),
    )
}

fn ref_chips(
    view: Entity<DiffApp>,
    refs: Vec<difly::agent::FileRef>,
    palette: super::view::Palette,
    _cx: &mut Context<DiffApp>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .children(refs.into_iter().enumerate().map(|(i, reference)| {
            let path = reference.path.clone();
            let line = reference.line;
            let view = view.clone();
            let label = reference.label.clone();
            let chip_index = i as u32;
            let probe_view = view.clone();
            div()
                .relative()
                .when(cfg!(feature = "ui-tests"), {
                    let probe_view = probe_view.clone();
                    move |d| {
                        d.child(track_probe(probe_view, {
                            let chip_index = chip_index;
                            move |this, bounds| {
                                this.agent_ui_probe.ref_chips.insert(chip_index, bounds);
                            }
                        }))
                    }
                })
                .child(
                    Button::new(("agent-ref", chip_index))
                        .label(label)
                        .xsmall()
                        .ghost()
                        .border_1()
                        .border_color(palette.border)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                this.agent_jump_ref(&path, line, window, cx);
                            });
                        }),
                )
        }))
}
