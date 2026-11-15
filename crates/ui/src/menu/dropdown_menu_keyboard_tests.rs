//! A focused `DropdownMenu` trigger opens from the keyboard: Enter or Space, released, no modifiers.
//!
//! Real keys: `simulate_keystrokes` sends the key DOWN only, so every press here is that plus a dispatched
//! `KeyUpEvent`; a held key is extra down events with `is_held`. What a dropdown built is counted in its menu
//! builder closure, which the popover runs on the first draw after it opens, so every observation follows an
//! explicit draw. The mouse path and a plain `Popover` (no opt-in) are held to what they always did.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, PlatformInput, Point, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, point, px,
};

use crate::{
    Disableable as _,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
    v_flex,
};

#[derive(Clone, Default)]
struct Counters {
    /// Times each dropdown's menu builder ran (the menu was built to open).
    opens_a: Rc<Cell<usize>>,
    opens_b: Rc<Cell<usize>>,
    /// Times the first menu item was activated.
    items: Rc<Cell<usize>>,
    /// Times a trigger's own click listener ran.
    trigger_clicks: Rc<Cell<usize>>,
    /// Times an unrelated plain button's click listener ran.
    plain_clicks: Rc<Cell<usize>>,
    /// Times a generic popover's content was built.
    plain_content: Rc<Cell<usize>>,
}

#[derive(Clone, Copy)]
enum Kind {
    One,
    Two,
    Disabled,
    Unrelated,
    WithClick,
    Plain,
    /// A dropdown whose surroundings take the key DOWN (capture phase, default prevented) before it arrives.
    PreventedDown,
    /// The same for the key UP.
    PreventedUp,
}

struct Host {
    kind: Kind,
    c: Counters,
}

fn dropdown(
    id: &'static str,
    opens: &Rc<Cell<usize>>,
    items: &Rc<Cell<usize>>,
    disabled: bool,
    click: Option<&Rc<Cell<usize>>>,
) -> impl IntoElement {
    let (opens, items) = (opens.clone(), items.clone());
    let mut button = Button::new(id).w(px(80.)).h(px(32.)).disabled(disabled);
    if let Some(clicks) = click {
        let clicks = clicks.clone();
        button = button.on_click(move |_, _, _| clicks.set(clicks.get() + 1));
    }
    button.dropdown_menu(move |menu, _window, _cx| {
        opens.set(opens.get() + 1);
        let items = items.clone();
        menu.item(PopupMenuItem::new("One").on_click(move |_, _, _| items.set(items.get() + 1)))
    })
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.c.clone();
        let column = v_flex().size_full();
        match self.kind {
            Kind::One => column.child(dropdown("dd-a", &c.opens_a, &c.items, false, None)),
            Kind::Two => column
                .child(dropdown("dd-a", &c.opens_a, &c.items, false, None))
                .child(dropdown("dd-b", &c.opens_b, &c.items, false, None)),
            Kind::Disabled => column.child(dropdown("dd-c", &c.opens_a, &c.items, true, None)),
            Kind::Unrelated => column
                .child(dropdown("dd-a", &c.opens_a, &c.items, false, None))
                .child(Button::new("plain").w(px(80.)).h(px(32.)).on_click({
                    let n = c.plain_clicks.clone();
                    move |_, _, _| n.set(n.get() + 1)
                })),
            Kind::WithClick => column.child(dropdown(
                "dd-e",
                &c.opens_a,
                &c.items,
                false,
                Some(&c.trigger_clicks),
            )),
            Kind::Plain => column.child(
                Popover::new("plain-popover")
                    .trigger(Button::new("plain-trigger").w(px(80.)).h(px(32.)))
                    .content({
                        let n = c.plain_content.clone();
                        move |_, _, _| {
                            n.set(n.get() + 1);
                            div()
                        }
                    }),
            ),
            Kind::PreventedDown => column.child(
                div()
                    .capture_key_down(|_, window, _| window.prevent_default())
                    .child(dropdown("dd-a", &c.opens_a, &c.items, false, None)),
            ),
            Kind::PreventedUp => column.child(
                div()
                    .capture_key_up(|_, window, _| window.prevent_default())
                    .child(dropdown("dd-a", &c.opens_a, &c.items, false, None)),
            ),
        }
    }
}

fn open_host(cx: &mut TestAppContext, kind: Kind) -> (Counters, &mut VisualTestContext) {
    cx.update(crate::init);
    let c = Counters::default();
    let host = Host { kind, c: c.clone() };
    let (_, vcx) = cx.add_window_view(move |_, _| host);
    draw(vcx);
    draw(vcx);
    (c, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

/// Dismiss a menu a test deliberately opened (Escape, which an open popover binds), so its cached menu and its
/// subscriptions are drained before the next host is opened or the test ends, not left for teardown.
fn close_menu(vcx: &mut VisualTestContext) {
    press(vcx, "escape");
    draw(vcx);
    draw(vcx);
}

fn focus_next(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.focus_next(cx));
    draw(vcx);
}

fn focused(vcx: &mut VisualTestContext) -> Option<FocusHandle> {
    vcx.update(|window, cx| window.focused(cx))
}

/// The key DOWN (as `simulate_keystrokes` sends it), parked.
fn key_down(vcx: &mut VisualTestContext, key: &str) {
    vcx.simulate_keystrokes(key);
}

/// A repeat of a key already down.
fn key_held(vcx: &mut VisualTestContext, key: &str) {
    let keystroke = Keystroke::parse(key).unwrap();
    vcx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke,
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
    });
    vcx.run_until_parked();
}

fn key_up(vcx: &mut VisualTestContext, key: &str) {
    let keystroke = Keystroke::parse(key).unwrap();
    vcx.update(|window, cx| {
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    });
    vcx.run_until_parked();
}

/// A whole press: down, then up.
fn press(vcx: &mut VisualTestContext, key: &str) {
    key_down(vcx, key);
    key_up(vcx, key);
}

fn click_at(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers: Modifiers::none(),
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
            cx,
        );
        window.refresh();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn enter_and_space_open_a_focused_dropdown_once(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        let (c, vcx) = open_host(cx, Kind::One);
        focus_next(vcx);
        press(vcx, key);
        draw(vcx);
        draw(vcx);
        assert_eq!(c.opens_a.get(), 1, "{key} must open the menu exactly once");
        close_menu(vcx);
    }
}

#[gpui::test]
fn the_menu_opens_on_release_not_on_press(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    key_down(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        0,
        "the key is only down: nothing opens yet"
    );
    key_up(vcx, "enter");
    draw(vcx);
    assert_eq!(c.opens_a.get(), 1, "the release opens it");
    close_menu(vcx);
}

#[gpui::test]
fn modified_enter_and_space_do_not_open(cx: &mut TestAppContext) {
    for key in ["ctrl-enter", "shift-space", "alt-enter", "ctrl-space"] {
        let (c, vcx) = open_host(cx, Kind::One);
        focus_next(vcx);
        press(vcx, key);
        draw(vcx);
        draw(vcx);
        assert_eq!(c.opens_a.get(), 0, "{key} is not an activation");
    }
}

#[gpui::test]
fn a_held_key_opens_once_on_release_and_a_repeat_alone_never_opens(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    key_down(vcx, "enter");
    for _ in 0..3 {
        key_held(vcx, "enter");
    }
    draw(vcx);
    assert_eq!(c.opens_a.get(), 0, "repeats do not open");
    key_up(vcx, "enter");
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        1,
        "the one release opens once, whatever the repeats"
    );
    close_menu(vcx);

    // Repeats that never had a first press (focus arrived while the key was already down) do not arm.
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    key_held(vcx, "enter");
    key_held(vcx, "enter");
    key_up(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(c.opens_a.get(), 0, "a repeat never arms");
}

#[gpui::test]
fn the_released_key_must_be_the_armed_key(cx: &mut TestAppContext) {
    for (down, up) in [("enter", "space"), ("space", "enter")] {
        let (c, vcx) = open_host(cx, Kind::One);
        focus_next(vcx);
        key_down(vcx, down);
        key_up(vcx, up);
        draw(vcx);
        draw(vcx);
        assert_eq!(c.opens_a.get(), 0, "{down} down then {up} up must not open");
    }
}

#[gpui::test]
fn an_unrelated_key_between_press_and_release_cancels(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    key_down(vcx, "enter");
    key_down(vcx, "a");
    key_up(vcx, "a");
    key_up(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        0,
        "another key pressed in between cancels the activation"
    );
}

#[gpui::test]
fn a_disabled_trigger_takes_no_focus_and_never_opens(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::Disabled);
    focus_next(vcx);
    assert!(
        focused(vcx).is_none(),
        "a disabled trigger is not a tab stop"
    );
    press(vcx, "enter");
    press(vcx, "space");
    draw(vcx);
    draw(vcx);
    assert_eq!(c.opens_a.get(), 0, "nothing opens a disabled trigger");
}

#[gpui::test]
fn an_unrelated_focused_button_is_not_a_dropdown(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::Unrelated);
    focus_next(vcx);
    focus_next(vcx);
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.plain_clicks.get(),
        1,
        "the focused plain button ran its own click"
    );
    assert_eq!(c.opens_a.get(), 0, "the dropdown elsewhere stayed closed");
}

#[gpui::test]
fn a_trigger_with_its_own_click_listener_runs_it_and_opens_once(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::WithClick);
    focus_next(vcx);
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.trigger_clicks.get(),
        1,
        "the trigger's own click listener ran once"
    );
    assert_eq!(
        c.opens_a.get(),
        1,
        "and the menu opened once, as a mouse press does"
    );
    close_menu(vcx);
}

#[gpui::test]
fn the_mouse_still_opens_once_and_a_later_enter_does_not_reopen(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::One);
    click_at(vcx, point(px(40.), px(16.)));
    draw(vcx);
    draw(vcx);
    assert_eq!(c.opens_a.get(), 1, "a mouse press opens it once, as before");
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        1,
        "Enter while the menu owns the keys builds nothing more"
    );
    close_menu(vcx);
}

#[gpui::test]
fn escape_gives_focus_back_to_the_exact_trigger(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    let trigger = focused(vcx);
    assert!(trigger.is_some(), "the trigger holds focus");
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(c.opens_a.get(), 1);
    assert!(focused(vcx) != trigger, "focus is inside the opened menu");
    // A Space that goes DOWN while the menu owns the keys (nothing in the menu binds Space).
    key_down(vcx, "space");
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        1,
        "Space going down while the menu is open builds no second menu"
    );
    assert!(focused(vcx) != trigger, "and does not close it");
    // Escape (down and up) dismisses the menu before Space is released.
    press(vcx, "escape");
    draw(vcx);
    assert!(
        focused(vcx) == trigger,
        "Escape restores the very handle that opened it"
    );
    // The Space release now lands on the trigger: that press began while the menu was open, so it
    // must not reopen it.
    key_up(vcx, "space");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        1,
        "the release of a Space that went down while the menu was open must not reopen it"
    );
    assert!(
        focused(vcx) == trigger,
        "and focus stays on the exact trigger"
    );
}

#[gpui::test]
fn two_dropdowns_are_independent(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::Two);
    focus_next(vcx);
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        (c.opens_a.get(), c.opens_b.get()),
        (1, 0),
        "only the focused one opened"
    );
    press(vcx, "escape");
    draw(vcx);
    focus_next(vcx);
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        (c.opens_a.get(), c.opens_b.get()),
        (1, 1),
        "the second opens on its own"
    );
    close_menu(vcx);
}

#[gpui::test]
fn the_release_of_the_enter_that_confirmed_an_item_does_not_reopen_the_menu(
    cx: &mut TestAppContext,
) {
    let (c, vcx) = open_host(cx, Kind::One);
    focus_next(vcx);
    press(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(c.opens_a.get(), 1);
    // Select the first item and confirm it with Enter: the item runs and the menu dismisses on the
    // key DOWN, focus returns to the trigger, and the key UP that follows lands on the trigger.
    vcx.simulate_keystrokes("down");
    draw(vcx);
    key_down(vcx, "enter");
    draw(vcx);
    assert_eq!(c.items.get(), 1, "Enter confirmed the item");
    key_up(vcx, "enter");
    draw(vcx);
    draw(vcx);
    assert_eq!(
        c.opens_a.get(),
        1,
        "the release must not open the menu again"
    );
}

#[gpui::test]
fn a_generic_popover_does_not_open_on_enter(cx: &mut TestAppContext) {
    let (c, vcx) = open_host(cx, Kind::Plain);
    focus_next(vcx);
    press(vcx, "enter");
    press(vcx, "space");
    draw(vcx);
    draw(vcx);
    assert_eq!(c.plain_content.get(), 0, "the opt-in is off by default");
}

#[gpui::test]
fn a_key_already_taken_around_the_trigger_does_not_open(cx: &mut TestAppContext) {
    for (label, kind) in [
        ("key down", Kind::PreventedDown),
        ("key up", Kind::PreventedUp),
    ] {
        let (c, vcx) = open_host(cx, kind);
        focus_next(vcx);
        press(vcx, "enter");
        draw(vcx);
        draw(vcx);
        assert_eq!(
            c.opens_a.get(),
            0,
            "an Enter whose {label} was already taken (default prevented) must not open the menu"
        );
    }
}
