//! Window buttons and the drag area in place of a native title bar.
//!
//! Windows is told what each area is, so dragging to snap, double-click to maximize, the system menu
//! and closing to the tray all stay native. The maximize button is the exception: naming it to
//! Windows opens the snap layouts flyout over the page.
//!
//! Linux has no such areas, so the window asks the compositor for each action. The desktop has the
//! last word on who draws the frame: KDE and GNOME leave it to the app, while Hyprland keeps its own
//! and gets no buttons from here. macOS keeps its native title bar.

use super::{kit, locale::t, motion};
use crate::utils::window_manager::WindowManager;
use gpui::{
    AnyElement, App, Corners, Decorations, Div, Global, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Size, StatefulInteractiveElement as _, Styled, Window, WindowButton,
    WindowControlArea as Area, deferred, div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{ActiveTheme as _, IconName, IconNamed as _, WindowExt as _};

const BUTTON: f32 = 38.;
const EDGE: f32 = 8.;
/// The window frame resizes the window from this far inside its edges.
const RESIZE: f32 = 4.;

/// The parts of the frame drawn here. Pages lay out around them without access to the window.
#[derive(Clone, Copy, PartialEq)]
struct Caption {
    shown: bool,
    minimize: bool,
    maximize: bool,
    close: bool,
    corners: Corners<Pixels>,
}

impl Global for Caption {}

impl Caption {
    fn new(shown: bool) -> Self {
        Self {
            shown,
            minimize: shown,
            maximize: shown,
            close: shown,
            corners: Corners::default(),
        }
    }

    fn read(window: &Window, cx: &App) -> Self {
        if !cfg!(target_os = "linux") {
            return Self::new(cfg!(windows));
        }
        if !matches!(window.window_decorations(), Decorations::Client { .. }) {
            return Self::new(false);
        }
        // Desktops choose which buttons windows have, and tiling ones cannot minimize.
        let wanted = |button| {
            cx.button_layout()
                .is_none_or(|layout| layout.left.iter().chain(&layout.right).any(|b| *b == Some(button)))
        };
        let supported = window.window_controls();
        Self {
            shown: true,
            minimize: supported.minimize && wanted(WindowButton::Minimize),
            maximize: supported.maximize && wanted(WindowButton::Maximize),
            close: wanted(WindowButton::Close),
            corners: gpui_component::window_corner_radii(window, cx),
        }
    }

    fn current(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_else(|| Self::new(cfg!(windows)))
    }
}

/// Follow what the desktop leaves to the app. Called when the window's root view renders.
pub(super) fn sync(window: &Window, cx: &mut App) {
    let caption = Caption::read(window, cx);
    if caption != Caption::current(cx) {
        cx.set_global(caption);
        // Views that are reused in this frame still have the old layout.
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// Space the page header leaves for the window buttons.
pub(super) fn width(cx: &App) -> f32 {
    let caption = Caption::current(cx);
    let buttons = [caption.minimize, caption.maximize, caption.close]
        .into_iter()
        .filter(|shown| *shown)
        .count();
    if buttons == 0 {
        0.
    } else {
        BUTTON * buttons as f32 + EDGE
    }
}

/// Space above a dialog that would otherwise reach under the window buttons, which stay on top.
pub(super) fn clearance(cx: &App) -> f32 {
    if width(cx) > 0. { 56. } else { 0. }
}

/// The rounded corners of the window. Children are only clipped to rectangles, so whatever paints a
/// corner has to round it.
pub(super) fn corners(cx: &App) -> Corners<Pixels> {
    Caption::current(cx).corners
}

pub(super) fn rounded<E: Styled>(element: E, corners: Corners<Pixels>) -> E {
    element
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
}

/// The size of the window's content. On Linux the viewport can include a shadow around it.
pub(super) fn viewport(window: &Window) -> Size<Pixels> {
    let shadow = gpui_component::window_paddings(window);
    let viewport = window.viewport_size();
    size(
        viewport.width - shadow.left - shadow.right,
        viewport.height - shadow.top - shadow.bottom,
    )
}

/// The top of the window, which moves it like a title bar. Goes below everything else, so controls
/// that reach into it must occlude it to receive the mouse.
///
/// It belongs to the window's root view: GPUI forgets the control areas of a cached view whenever it
/// reuses that view.
pub(super) fn strip(height: f32, window: &mut Window, cx: &mut App) -> Option<Div> {
    if !Caption::current(cx).shown {
        return None;
    }
    let strip = div().absolute().top_0().left_0().right_0().h(px(height));
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Some(strip.window_control_area(Area::Drag));
    };
    let edge = |tiled: bool| px(if tiled { 0. } else { RESIZE });
    // Moving hands the pointer to the compositor, so it waits for the first motion. Otherwise a
    // double click would never arrive.
    let pressed = window.use_keyed_state(("caption", height as usize), cx, |_, _| false);
    let (moved, released, elsewhere) = (pressed.clone(), pressed.clone(), pressed.clone());
    Some(
        strip
            .top(edge(tiling.top))
            .left(edge(tiling.left))
            .right(edge(tiling.right))
            .h(px(height) - edge(tiling.top))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let maximize = event.click_count == 2 && window.window_controls().maximize;
                if maximize {
                    window.zoom_window();
                }
                pressed.update(cx, |pressed, _| *pressed = !maximize);
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                released.update(cx, |pressed, _| *pressed = false);
            })
            .on_mouse_down_out(move |_, _, cx| elsewhere.update(cx, |pressed, _| *pressed = false))
            .on_mouse_move(move |event, window, cx| {
                let pressed = moved.update(cx, |pressed, _| std::mem::take(pressed));
                if pressed && event.pressed_button == Some(MouseButton::Left) {
                    window.start_window_move();
                }
            })
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                if window.window_controls().window_menu {
                    window.show_window_menu(event.position);
                }
            }),
    )
}

pub(super) fn controls(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let caption = Caption::current(cx);
    if !caption.shown {
        return None;
    }
    // Dialogs cover the page, but the window can still be moved, minimized and closed.
    let strip = if window.has_active_dialog(cx) {
        strip(34., window, cx)
    } else {
        None
    };
    let (resize, resize_label) = if window.is_maximized() {
        (IconName::WindowRestore, t!("shared.window.restore"))
    } else {
        (IconName::WindowMaximize, t!("shared.window.maximize"))
    };
    let theme = cx.theme();
    let (color, tint) = (theme.foreground, theme.foreground.opacity(0.12));
    // Windows handles the mouse where it knows the area. Assistive technology has no pointer, so it
    // needs an action here.
    let button = |area: Option<Area>, icon: IconName, label: gpui::SharedString, tint, over, press: fn(&Window)| {
        div()
            .id(icon.clone().path())
            .map(|button| match area.filter(|_| cfg!(windows)) {
                Some(area) => button.window_control_area(area),
                None => button.on_click(move |_, window, _| press(window)),
            })
            .occlude()
            .role(gpui::Role::Button)
            .aria_label(label)
            .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, _| press(window))
            .size(px(BUTTON))
            .flex()
            .items_center()
            .justify_center()
            .child(motion::icon(icon.path(), 14., 34., 9., color).tint(tint).over(over))
    };
    let buttons = kit::row()
        .absolute()
        .top(px(15.))
        .right(px(EDGE))
        .gap_0()
        .when(caption.minimize, |row| {
            row.child(button(
                Some(Area::Min),
                IconName::WindowMinimize,
                t!("shared.window.minimize"),
                tint,
                color,
                Window::minimize_window,
            ))
        })
        .when(caption.maximize, |row| {
            row.child(button(
                None,
                resize,
                resize_label,
                tint,
                color,
                crate::desktop::toggle_maximized,
            ))
        })
        .when(caption.close, |row| {
            row.child(button(
                Some(Area::Close),
                IconName::WindowClose,
                t!("shared.actions.close"),
                theme.danger,
                theme.button_danger_foreground,
                |_| WindowManager::hide_main_window(),
            ))
        });
    Some(
        deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .children(strip.map(|strip| strip.occlude()))
                .child(buttons),
        )
        .with_priority(usize::MAX)
        .into_any_element(),
    )
}
