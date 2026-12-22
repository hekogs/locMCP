use crate::{Palette, i18n::Language};
use gpui::{
    Animation, AnimationExt as _, App, ClickEvent, FocusHandle, MouseButton, Transformation,
    Window, div, percentage, prelude::*, px, rgb,
};
use std::{cell::Cell, rc::Rc};

const DIAMETER: f32 = 256.;
const OUTLINE_WIDTH: f32 = 2.;
const ARC: &str = "status/connecting.svg";
pub const ARC_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M128 1.5 A126.5 126.5 0 0 1 254.5 128"/></svg>"#;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Service {
    #[default]
    Absent,
    Inactive,
    Running,
}

impl From<Option<bool>> for Service {
    fn from(running: Option<bool>) -> Self {
        match running {
            None => Self::Absent,
            Some(false) => Self::Inactive,
            Some(true) => Self::Running,
        }
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub gateway: Service,
    pub starting: bool,
    pub gateway_error: bool,
    pub tunnel_error: bool,
    pub local_confirmed: bool,
    pub remote_confirmed: bool,
    pub tunnel: Service,
    pub tunnel_endpoint: Service,
    pub tunnel_configured: bool,
    pub tunnel_ready: bool,
    pub stopping: bool,
    pub stop_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Connected,
    Offline,
    NotConfigured,
    Connecting,
    Ready,
    Stopping,
    Error,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Offline => "Offline",
            Self::NotConfigured => "Not configured",

            Self::Connecting => "Connecting…",
            Self::Ready => "Ready",
            Self::Stopping => "Stopping…",
            Self::Error => "Error",
        }
    }
    fn dot(self, p: Palette) -> u32 {
        match self {
            Self::Connected => p.positive,
            Self::Ready => {
                if p.bg == 0xfafafa {
                    0xc18a00
                } else {
                    0xfacc15
                }
            }
            Self::Connecting | Self::Stopping => p.accent,
            Self::Error | Self::Offline => p.negative,
            Self::NotConfigured => p.muted,
        }
    }
}

impl Snapshot {
    fn action(&self) -> &'static str {
        if self.stopping {
            "Stopping…"
        } else if self.starting {
            "Connecting…"
        } else if self.stop_failed {
            "Retry stop"
        } else if self.tunnel != Service::Absent {
            "Disconnect"
        } else if self.gateway != Service::Absent || self.tunnel_endpoint != Service::Absent {
            "Stop local server"
        } else if self.tunnel_configured {
            "Connect"
        } else {
            "Start local server"
        }
    }
    fn gateway_status(&self) -> Status {
        match self.gateway {
            _ if self.stopping => Status::Stopping,
            _ if self.gateway_error => Status::Error,
            _ if self.starting => Status::Connecting,
            Service::Absent => Status::Offline,
            _ if self.stop_failed => Status::Error,
            Service::Inactive => Status::Error,
            Service::Running if self.local_confirmed || self.remote_connected() => {
                Status::Connected
            }
            Service::Running => Status::Ready,
        }
    }
    fn remote_connected(&self) -> bool {
        self.tunnel_status() == Status::Connected
    }
    pub fn tunnel_label(&self) -> &'static str {
        self.tunnel_status().label()
    }
    fn tunnel_status(&self) -> Status {
        let has_tunnel = self.tunnel != Service::Absent || self.tunnel_endpoint != Service::Absent;
        if self.stopping && (self.tunnel_configured || has_tunnel) {
            Status::Stopping
        } else if self.tunnel_error {
            Status::Error
        } else if self.starting && self.tunnel_configured {
            Status::Connecting
        } else if !has_tunnel {
            if self.tunnel_configured {
                Status::Offline
            } else {
                Status::NotConfigured
            }
        } else if self.stop_failed
            || self.gateway != Service::Running
            || self.tunnel != Service::Running
            || self.tunnel_endpoint != Service::Running
        {
            Status::Error
        } else if self.tunnel_ready && self.remote_confirmed {
            Status::Connected
        } else if self.tunnel_ready {
            Status::Ready
        } else {
            Status::Connecting
        }
    }
}

fn status_cell(p: Palette, l: Language, label: &'static str, status: Status) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .h(px(64.))
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .px_3()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(p.line))
        .bg(rgb(p.panel))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(rgb(p.muted))
                .child(l.text(label)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .line_height(px(16.))
                .text_color(rgb(p.second))
                .child(
                    div()
                        .size(px(8.))
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .bg(rgb(status.dot(p))),
                )
                .child(l.text(status.label())),
        )
}

#[derive(Clone, Default)]
pub struct Press(Rc<Cell<bool>>);

impl Press {
    fn arm(&self) {
        self.0.set(true);
    }
    fn take(&self) -> bool {
        self.0.replace(false)
    }
    pub fn cancel(&self) {
        self.0.set(false);
    }
}

struct CircleStyle {
    outline: u32,
    focus_fill: u32,
    show_arc: bool,
}

impl CircleStyle {
    fn new(p: Palette, gateway: Status, tunnel: Status) -> Self {
        let active = matches!(tunnel, Status::Ready | Status::Connected)
            || (matches!(gateway, Status::Ready | Status::Connected)
                && tunnel == Status::NotConfigured);
        Self {
            outline: if active { p.accent } else { p.line },
            focus_fill: p.raised,
            show_arc: gateway == Status::Connecting || tunnel == Status::Connecting,
        }
    }
}

pub fn view(
    p: Palette,
    l: Language,
    snapshot: Snapshot,
    focus: &FocusHandle,
    press: &Press,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> (impl IntoElement, impl IntoElement) {
    let gateway = snapshot.gateway_status();
    let tunnel = snapshot.tunnel_status();
    let style = CircleStyle::new(p, gateway, tunnel);
    let circle = div()
        .id("connection-circle")
        .track_focus(focus)
        .relative()
        .size(px(DIAMETER))
        .flex_shrink_0()
        .rounded(px(DIAMETER / 2.))
        .border_2()
        .border_color(rgb(style.outline))
        .bg(rgb(p.panel))
        .flex()
        .items_center()
        .justify_center()
        .when(!snapshot.stopping && !snapshot.starting, |circle| {
            let on_toggle = Rc::new(on_toggle);
            circle
                .tab_index(0)
                .cursor_pointer()
                .hover(|s| s.bg(rgb(p.raised)))
                .active(|s| s.bg(rgb(p.bg)))
                .focus(|s| s.bg(rgb(style.focus_fill)))
                .on_mouse_down(MouseButton::Left, {
                    let press = press.clone();
                    move |_, _, _| press.arm()
                })
                .on_mouse_down_out({
                    let press = press.clone();
                    move |event, _, _| {
                        if event.button == MouseButton::Left {
                            press.cancel();
                        }
                    }
                })
                .on_mouse_up_out(MouseButton::Left, {
                    let press = press.clone();
                    move |_, _, _| press.cancel()
                })
                .on_mouse_up(MouseButton::Left, {
                    let press = press.clone();
                    let on_toggle = on_toggle.clone();
                    move |_, window, cx| {
                        if press.take() {
                            on_toggle(window, cx);
                        }
                    }
                })
                .on_click({
                    let press = press.clone();
                    move |event, window, cx| {
                        if matches!(event, ClickEvent::Keyboard(_)) {
                            press.cancel();
                            on_toggle(window, cx);
                        }
                    }
                })
        })
        .child(
            div()
                .w_full()
                .px_4()
                .text_center()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(if snapshot.stopping { p.second } else { p.text }))
                .child(l.text(snapshot.action())),
        )
        .when(style.show_arc, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-OUTLINE_WIDTH))
                    .left(px(-OUTLINE_WIDTH))
                    .size(px(DIAMETER))
                    .child(
                        gpui::svg()
                            .path(ARC)
                            .size_full()
                            .text_color(rgb(p.accent))
                            .with_animation(
                                "connection-ring-rotation",
                                Animation::new(std::time::Duration::from_millis(1600))
                                    .repeat()
                                    .with_easing(gpui::linear),
                                |svg, delta| {
                                    svg.with_transformation(Transformation::rotate(percentage(
                                        delta,
                                    )))
                                },
                            ),
                    ),
            )
        });
    let control = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(circle);
    let statuses = div()
        .w_full()
        .flex()
        .flex_shrink_0()
        .gap_3()
        .child(status_cell(p, l, "Gateway", gateway))
        .child(status_cell(p, l, "Tunnel", tunnel));
    (control, statuses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_press_survives_repaint_and_can_only_be_consumed_once() {
        let press = Press::default();
        assert!(!press.take());
        press.arm();

        let next_frame = press.clone();
        assert!(next_frame.take());
        assert!(!press.take());

        press.arm();
        next_frame.cancel();
        assert!(!press.take());
    }

    #[test]
    fn connection_outline_and_progress_arc_follow_status() {
        for p in [Palette::new(false), Palette::new(true)] {
            for (gateway, tunnel, active, arc) in [
                (Status::Offline, Status::Offline, false, false),
                (Status::Ready, Status::Connecting, false, true),
                (Status::Ready, Status::Ready, true, false),
                (Status::Connected, Status::Connected, true, false),
                (Status::Ready, Status::NotConfigured, true, false),
            ] {
                let style = CircleStyle::new(p, gateway, tunnel);
                assert_eq!(style.outline, if active { p.accent } else { p.line });
                assert_eq!(style.show_arc, arc);
                assert_eq!(style.focus_fill, p.raised);
                assert_ne!(style.focus_fill, p.accent);
            }
        }
    }

    #[test]
    fn neutral_focus_fill_is_distinct_and_keeps_text_legible_in_both_themes() {
        fn luminance(color: u32) -> f64 {
            let linear = |shift: u32| {
                let scaled = ((color >> shift) & 0xff) as f64 / 255.;
                if scaled <= 0.04045 {
                    scaled / 12.92
                } else {
                    ((scaled + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
        }
        for p in [Palette::new(false), Palette::new(true)] {
            let style = CircleStyle::new(p, Status::Offline, Status::Offline);
            assert_ne!(style.focus_fill, p.panel);
            let fill = luminance(style.focus_fill);
            let text = luminance(p.text);
            let ratio = (fill.max(text) + 0.05) / (fill.min(text) + 0.05);
            assert!(ratio >= 4.5, "focused label contrast: {ratio}");
        }
    }

    #[test]
    fn starting_and_failed_states_take_precedence() {
        let mut state = Snapshot {
            starting: true,
            tunnel_configured: true,
            ..Default::default()
        };
        assert_eq!(state.gateway_status(), Status::Connecting);
        assert_eq!(state.tunnel_status(), Status::Connecting);
        state.starting = false;
        state.gateway_error = true;
        assert_eq!(state.gateway_status(), Status::Error);
        assert_eq!(state.tunnel_status(), Status::Offline);
        state.gateway_error = false;
        state.tunnel_error = true;
        assert_eq!(state.gateway_status(), Status::Offline);
        assert_eq!(state.tunnel_status(), Status::Error);
    }

    #[test]
    fn local_only_action_and_status_are_distinct() {
        let mut state = Snapshot::default();
        assert_eq!(state.action(), "Start local server");
        assert_eq!(state.gateway_status(), Status::Offline);
        assert_eq!(state.tunnel_status(), Status::NotConfigured);

        state.gateway = Service::Running;
        assert_eq!(state.action(), "Stop local server");
        assert_eq!(state.gateway_status(), Status::Ready);
        assert_eq!(state.tunnel_status(), Status::NotConfigured);

        state.gateway = Service::Inactive;
        assert_eq!(state.action(), "Stop local server");
        assert_eq!(state.gateway_status(), Status::Error);
    }

    #[test]
    fn tunnel_needs_a_healthy_gateway_endpoint_and_process_to_be_ready() {
        let mut state = Snapshot {
            tunnel_configured: true,
            tunnel_ready: true,
            ..Snapshot::default()
        };
        assert_eq!(state.action(), "Connect");
        assert_eq!(state.tunnel_status(), Status::Offline);
        assert_eq!(
            Snapshot {
                tunnel_ready: true,
                ..Snapshot::default()
            }
            .tunnel_status(),
            Status::NotConfigured
        );

        state.gateway = Service::Running;
        state.tunnel = Service::Running;
        assert_eq!(state.action(), "Disconnect");
        assert_eq!(state.tunnel_status(), Status::Error);
        state.tunnel_endpoint = Service::Running;
        state.tunnel_ready = false;
        assert_eq!(state.gateway_status(), Status::Ready);
        assert_eq!(state.tunnel_status(), Status::Connecting);
        state.tunnel_ready = true;
        assert_eq!(state.tunnel_status(), Status::Ready);
        state.local_confirmed = true;
        assert_eq!(state.gateway_status(), Status::Connected);
        assert_eq!(state.tunnel_status(), Status::Ready);
        state.local_confirmed = false;
        state.remote_confirmed = true;
        assert_eq!(state.gateway_status(), Status::Connected);
        assert_eq!(state.tunnel_status(), Status::Connected);
        state.tunnel_error = true;
        assert_eq!(state.tunnel_status(), Status::Error);
        assert_eq!(state.gateway_status(), Status::Ready);
        state.tunnel_error = false;
        state.tunnel = Service::Inactive;
        assert_eq!(state.tunnel_status(), Status::Error);
    }

    #[test]
    fn shutdown_and_retry_do_not_show_ready_or_offer_a_new_connection() {
        let mut state = Snapshot {
            stopping: true,
            tunnel_configured: true,
            tunnel_ready: true,
            ..Snapshot::default()
        };
        assert_eq!(state.action(), "Stopping…");
        assert_eq!(state.gateway_status(), Status::Stopping);
        assert_eq!(state.tunnel_status(), Status::Stopping);
        state.stopping = false;
        state.stop_failed = true;
        state.tunnel_endpoint = Service::Inactive;
        assert_eq!(state.action(), "Retry stop");
        assert_eq!(state.gateway_status(), Status::Offline);
        assert_eq!(state.tunnel_status(), Status::Error);
    }
}
