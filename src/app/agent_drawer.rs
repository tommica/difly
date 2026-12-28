//! Read-only diff agent bottom drawer (CLI or ACP backend).
use super::*;
use difly::agent::{
    ActiveAgentBackend, AgentEvent, AgentRequest, ContextScope, build_context, conflict_mode,
    parse_refs,
};
use gpui_kit::component::input::Input;

#[derive(Clone, Debug)]
pub(super) struct AgentTurn {
    pub user: String,
    pub reply: String,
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
        let (rx, handle) = match backend.run(request) {
            Ok(pair) => pair,
            Err(message) => {
                self.agent_status = message.into();
                cx.notify();
                return;
            }
        };
        self.agent_status = "Streaming…".into();
        self.agent_running = true;
        self.agent_streaming.clear();
        self.agent_traces.clear();
        self.agent_trace_open = false;
        self.agent_run = Some(handle);
        self.agent_turns.push(AgentTurn {
            user: prompt,
            reply: String::new(),
            traces: vec![],
            trace_open: false,
            refs: vec![],
        });
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = rx.recv() {
                let finished = matches!(event, AgentEvent::Finished);
                let _ = this.update_in(cx, |this, _, cx| {
                    match event {
                        AgentEvent::TextDelta(delta) => this.agent_streaming.push_str(&delta),
                        AgentEvent::Trace(line) => this.agent_traces.push(line),
                        AgentEvent::Error(message) => {
                            this.agent_status = message.into();
                        }
                        AgentEvent::Finished => {}
                    }
                    cx.notify();
                });
                if finished {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, _, cx| {
                this.finish_agent_turn();
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_agent_turn(&mut self) {
        self.agent_running = false;
        self.agent_run = None;
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.reply = std::mem::take(&mut self.agent_streaming);
            turn.traces = std::mem::take(&mut self.agent_traces);
            let paths: Vec<_> = self.session.files.iter().map(|f| f.path.clone()).collect();
            turn.refs = parse_refs(&turn.reply, &paths);
        }
        if self.agent_status == "Streaming…" {
            self.agent_status = "Ready".into();
        }
    }

    pub(super) fn agent_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.agent_run.take() {
            handle.cancel();
        }
        self.finish_agent_turn();
        self.agent_status = "Stopped".into();
        cx.notify();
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
        let turns = self.agent_turns.clone();
        let streaming = self.agent_streaming.clone();
        let traces = self.agent_traces.clone();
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
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_3();
                if turns.is_empty() && streaming.is_empty() && !running {
                    col = col.child(
                        div()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(self.agent_status.clone()),
                    );
                }
                for turn in &turns {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child("You"),
                            )
                            .child(div().child(turn.user.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child("Agent"),
                            )
                            .child(div().child(turn.reply.clone()))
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
                if running && !streaming.is_empty() {
                    col = col.child(div().child(streaming.clone()));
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
                col
            })
            .child(div().flex().flex_wrap().gap_1().px_3().pb_1().children(
                quick.into_iter().enumerate().map(|(i, (label, prompt))| {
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
                }),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        Input::new(&self.agent_input)
                            .w_full()
                            .small()
                            .disabled(running),
                    )
                    .child(if running {
                        Button::new("agent-stop")
                            .label("Stop")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.agent_stop(cx)))
                    } else {
                        Button::new("agent-send")
                            .label("Send")
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let prompt = this.agent_input.read(cx).value().to_string();
                                this.agent_send_prompt(prompt, window, cx);
                            }))
                    }),
            )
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
    })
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
            Button::new(("agent-ref", i as u32))
                .label(label)
                .xsmall()
                .ghost()
                .border_1()
                .border_color(palette.border)
                .on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.agent_jump_ref(&path, line, window, cx);
                    });
                })
        }))
}
