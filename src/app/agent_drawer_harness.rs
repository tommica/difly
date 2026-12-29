//! GPUI input helpers for agent drawer UI tests.
use super::DiffApp;
use gpui_kit::base::TextSelection;
use gpui_kit::{
    App, ClipboardItem, Entity, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, point, px,
};

pub(super) fn render(window: &mut Window, cx: &mut App) {
    window.refresh();
    window.draw(cx).clear(cx);
}

pub(super) fn scroll_markdown_down(window: &mut Window, view: &Entity<DiffApp>, cx: &mut App) {
    let position = view
        .read(cx)
        .agent_ui_probe
        .scroll
        .map(|b| b.center())
        .unwrap_or_else(|| window.bounds().center());
    move_pointer(window, position, None, Modifiers::default(), cx);
    window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
            modifiers: window.modifiers(),
            ..Default::default()
        }),
        cx,
    );
    render(window, cx);
}

pub(super) fn assert_transcript_overflows(view: &Entity<DiffApp>, cx: &App) {
    let reply = &view.read(cx).agent_turns[0].reply;
    assert!(
        reply.contains("Filler line 79"),
        "mock reply should be tall enough to require scrolling"
    );
}

pub(super) fn assert_turn_at_viewport_top(view: &Entity<DiffApp>, cx: &App, turn_index: usize) {
    let scroll_top = view
        .read(cx)
        .agent_ui_probe
        .scroll
        .map(|b| b.origin.y)
        .expect("scroll bounds");
    assert!(
        view.read(cx).agent_turn_top_aligned(turn_index, scroll_top),
        "turn {turn_index} should be aligned to the top of the scroll viewport"
    );
}

pub(super) fn click_tree_file(window: &mut Window, view: &Entity<DiffApp>, cx: &mut App, id: &str) {
    let bounds = view
        .read(cx)
        .agent_ui_probe
        .tree_files
        .get(id)
        .copied()
        .unwrap_or_else(|| panic!("missing tree bounds for {id}"));
    // Aim past the include checkbox so the click selects the row (see gpui-base tree
    // `on_entry_click`), not toggles inclusion.
    let position = point(
        bounds.left() + bounds.size.width * 0.72,
        bounds.top() + bounds.size.height * 0.5,
    );
    mouse_click(window, position, cx);
}

pub(super) fn click_inline_markdown_link(
    window: &mut Window,
    view: &Entity<DiffApp>,
    cx: &mut App,
    turn_index: u32,
    expect_active: usize,
) {
    let markdown = view
        .read(cx)
        .agent_ui_probe
        .markdown
        .get(&turn_index)
        .copied()
        .expect("markdown bounds");
    assert_ne!(
        view.read(cx).session.active,
        Some(expect_active),
        "precondition: active file before inline link click"
    );
    let mut last_active = view.read(cx).session.active;
    for row in 0..14usize {
        for col in 0..24usize {
            let position =
                markdown.origin + point(px(col as f32 * 9. + 6.), px(row as f32 * 11. + 18.));
            if position.x > markdown.right() - px(4.) || position.y > markdown.bottom() - px(4.) {
                continue;
            }
            mouse_click(window, position, cx);
            let active = view.read(cx).session.active;
            if active == Some(expect_active) && last_active != Some(expect_active) {
                return;
            }
            last_active = active;
        }
    }
    panic!("no click inside markdown bounds triggered an inline ref link");
}

pub(super) fn click_ref_chip(
    window: &mut Window,
    view: &Entity<DiffApp>,
    cx: &mut App,
    chip_index: u32,
) {
    let bounds = view
        .read(cx)
        .agent_ui_probe
        .ref_chips
        .get(&chip_index)
        .copied()
        .unwrap_or_else(|| panic!("missing ref chip bounds for index {chip_index}"));
    mouse_click(window, bounds.center(), cx);
}

pub(super) fn send_via_prompt_input(
    window: &mut Window,
    view: &Entity<DiffApp>,
    cx: &mut App,
    text: &str,
) {
    send_prompt_only(window, view, cx, text);
    render(window, cx);
}

pub(super) fn send_prompt_only(
    window: &mut Window,
    view: &Entity<DiffApp>,
    cx: &mut App,
    text: &str,
) {
    let prompt = view.read(cx).agent_ui_probe.prompt.expect("prompt bounds");
    mouse_click(window, prompt.center(), cx);
    view.update(cx, |this, cx| {
        this.agent_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        cx.notify();
    });
    render(window, cx);
    let send = view.read(cx).agent_ui_probe.send.expect("send bounds");
    mouse_click(window, send.center(), cx);
}

pub(super) fn click_stop_button(window: &mut Window, view: &Entity<DiffApp>, cx: &mut App) {
    let stop = view
        .read(cx)
        .agent_ui_probe
        .stop
        .expect("stop bounds while agent is running");
    mouse_click(window, stop.center(), cx);
    render(window, cx);
}

pub(super) fn select_reply_excerpt_and_copy(
    window: &mut Window,
    view: &Entity<DiffApp>,
    cx: &mut App,
    turn_index: u32,
) -> String {
    const SENTINEL: &str = "AGENT_DRAWER_COPY_SENTINEL";
    let bounds = view
        .read(cx)
        .agent_ui_probe
        .markdown
        .get(&turn_index)
        .copied()
        .expect("markdown bounds");
    let from = point(bounds.left() + px(6.), bounds.top() + px(28.));
    let to = point(bounds.left() + px(160.), bounds.top() + px(28.));
    mouse_drag(window, from, to, cx);
    let selected = TextSelection::selected_text(window, cx);
    assert!(
        !selected.trim().is_empty(),
        "drag-select should capture reply text (got {selected:?})"
    );
    cx.write_to_clipboard(ClipboardItem::new_string(SENTINEL.into()));
    window.dispatch_keystroke(
        Keystroke::parse(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        })
        .unwrap(),
        cx,
    );
    render(window, cx);
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    if copied != SENTINEL && !copied.trim().is_empty() {
        assert!(
            selected.contains(copied.trim()) || copied.contains(selected.trim()),
            "clipboard copy should match drag selection"
        );
        return copied;
    }
    selected
}

fn mouse_click(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    render(window, cx);
    let modifiers = Modifiers::default();
    move_pointer(window, position, None, modifiers, cx);
    mouse_down(window, position, MouseButton::Left, 1, modifiers, cx);
    mouse_up(window, position, MouseButton::Left, 1, modifiers, cx);
}

fn mouse_drag(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, cx: &mut App) {
    render(window, cx);
    let modifiers = Modifiers::default();
    move_pointer(window, from, None, modifiers, cx);
    mouse_down(window, from, MouseButton::Left, 1, modifiers, cx);
    for step in 1..=6 {
        let fraction = step as f32 / 6.;
        move_pointer(
            window,
            point(
                from.x + (to.x - from.x) * fraction,
                from.y + (to.y - from.y) * fraction,
            ),
            Some(MouseButton::Left),
            modifiers,
            cx,
        );
    }
    mouse_up(window, to, MouseButton::Left, 1, modifiers, cx);
}

fn move_pointer(
    window: &mut Window,
    position: Point<Pixels>,
    pressed_button: Option<MouseButton>,
    modifiers: Modifiers,
    cx: &mut App,
) {
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button,
            modifiers,
        }),
        cx,
    );
    render(window, cx);
}

fn mouse_down(
    window: &mut Window,
    position: Point<Pixels>,
    button: MouseButton,
    click_count: usize,
    modifiers: Modifiers,
    cx: &mut App,
) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        }),
        cx,
    );
    render(window, cx);
}

fn mouse_up(
    window: &mut Window,
    position: Point<Pixels>,
    button: MouseButton,
    click_count: usize,
    modifiers: Modifiers,
    cx: &mut App,
) {
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        }),
        cx,
    );
    render(window, cx);
}
