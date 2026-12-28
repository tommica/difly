//! Blast-radius pill, popover, and sidebar caller badges.
use super::*;
use difly::blast_radius::CallerRef;

impl DiffApp {
    pub(super) fn refresh_blast_radius(&mut self) {
        self.blast_radius = difly::blast_radius::analyze(&self.session.repo, &self.session.files);
    }

    pub(super) fn toggle_blast_popover(&mut self, cx: &mut Context<Self>) {
        self.blast_popover_open = !self.blast_popover_open;
        cx.notify();
    }

    pub(super) fn close_blast_popover(&mut self, cx: &mut Context<Self>) {
        if self.blast_popover_open {
            self.blast_popover_open = false;
            cx.notify();
        }
    }

    pub(super) fn ask_semantic_blast_radius(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.blast_popover_open = false;
        if !self.agent_open {
            self.agent_open = true;
        }
        let prompt = self
            .agent_quick_prompts()
            .into_iter()
            .find(|(label, _)| *label == "Blast radius" || *label == "Check callers")
            .map(|(_, p)| p.to_string())
            .unwrap_or_else(|| {
                "What callers, tests, and invariants outside this diff could be affected? \
Cite concrete file:line references."
                    .into()
            });
        self.agent_send_prompt(prompt, window, cx);
    }

    pub(super) fn blast_radius_pill(
        &self,
        palette: super::view::Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity();
        let label = self.blast_radius.header_pill();
        let muted = self.blast_radius.caller_count_total == 0;
        let open = self.blast_popover_open;
        div()
            .relative()
            .child(
                Button::new("blast-radius-pill")
                    .label(label)
                    .xsmall()
                    .ghost()
                    .when(muted, |b| b.text_color(palette.muted))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_blast_popover(cx))),
            )
            .when(open, |d| {
                d.child(self.blast_popover_panel(palette, view.clone(), cx))
            })
    }

    fn blast_popover_panel(
        &self,
        palette: super::view::Palette,
        view: Entity<DiffApp>,
        cx: &mut Context<DiffApp>,
    ) -> impl IntoElement {
        let report = &self.blast_radius;
        let callers = report.top_callers(MAX_POPOVER_CALLERS);
        let extra = report.caller_count_total.saturating_sub(callers.len());
        let signals = report.risk_signals.clone();
        let mono_font = cx.theme().mono_font_family.clone();
        let foreground = cx.theme().foreground;
        div()
            .absolute()
            .top(px(32.))
            .right_0()
            .w(px(360.))
            .max_h(px(420.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(palette.border)
            .bg(palette.panel)
            .shadow_lg()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .text_size(px(11.))
                    .text_color(palette.muted)
                    .child("Local blast radius · static scan"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted)
                            .child("Callers"),
                    )
                    .when(callers.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.muted)
                                .child("No cross-file caller refs found."),
                        )
                    })
                    .children(callers.iter().enumerate().map(|(i, caller)| {
                        caller_row(
                            view.clone(),
                            i as u32,
                            (*caller).clone(),
                            palette,
                            mono_font.clone(),
                            foreground,
                        )
                    }))
                    .when(extra > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(palette.muted)
                                .child(format!("+{extra} more")),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted)
                            .child("Risk signals"),
                    )
                    .when(signals.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.muted)
                                .child("None detected."),
                        )
                    })
                    .children(signals.into_iter().enumerate().map(|(i, signal)| {
                        div()
                            .id(("blast-risk", i as u32))
                            .text_size(px(10.))
                            .px_2()
                            .py_0p5()
                            .rounded(px(10.))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(palette.border)
                            .child(signal.label)
                    })),
            )
            .child(
                div().p_2().border_t_1().border_color(palette.border).child(
                    Button::new("blast-semantic")
                        .label("Ask Agent for semantic impact →")
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_semantic_blast_radius(window, cx);
                        })),
                ),
            )
    }

    pub(super) fn caller_badge(
        &self,
        file_path: &std::path::Path,
        palette: super::view::Palette,
    ) -> Option<impl IntoElement> {
        let count = self.blast_radius.callers_for_changed_file(file_path);
        if count == 0 {
            return None;
        }
        let accent = count >= 8;
        Some(
            div()
                .flex_shrink_0()
                .text_size(px(10.))
                .px_1()
                .rounded(px(6.))
                .when(accent, |d| d.bg(rgb(0x4A3A1A)).text_color(rgb(0xF0C070)))
                .when(!accent, |d| d.text_color(palette.muted))
                .child(format!("{count}↗")),
        )
    }
}

const MAX_POPOVER_CALLERS: usize = 24;

fn caller_row(
    view: Entity<DiffApp>,
    id: u32,
    caller: CallerRef,
    palette: super::view::Palette,
    mono_font: SharedString,
    foreground: Hsla,
) -> impl IntoElement {
    let path = self_normalize_path(&caller.path);
    let line = caller.line;
    let label = format!(
        "{}:{} {}",
        caller.path.display(),
        caller.line,
        caller.symbol
    );
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            Button::new(("blast-caller", id))
                .label(label)
                .xsmall()
                .ghost()
                .w_full()
                .text_color(foreground)
                .font_family(mono_font)
                .on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.agent_jump_ref(&path, Some(line), window, cx);
                        this.close_blast_popover(cx);
                    });
                }),
        )
        .child(
            div()
                .pl_2()
                .text_size(px(9.))
                .text_color(palette.muted)
                .truncate()
                .child(caller.preview),
        )
}

fn self_normalize_path(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}
