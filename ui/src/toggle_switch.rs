use crate::{NavTooltip, Palette, i18n::Language};
use gpui::{AppContext, FocusHandle, Window, div, prelude::*, px, rgb};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(180);
const TRAVEL: f32 = 20.;

#[derive(Default)]
pub struct Motion {
    start: Option<Instant>,
    from: f32,
}
impl Motion {
    fn sample(&self, on: bool, now: Instant) -> (f32, bool) {
        let target = if on { 1. } else { 0. };
        let Some(start) = self.start else {
            return (target, false);
        };
        let t = (now.saturating_duration_since(start).as_secs_f32() / DURATION.as_secs_f32())
            .clamp(0., 1.);
        let eased = t * t * (3. - 2. * t);
        (self.from + (target - self.from) * eased, t < 1.)
    }
    pub fn toggle(&mut self, was_on: bool) {
        let now = Instant::now();
        self.from = self.sample(was_on, now).0;
        self.start = Some(now);
    }
}
fn blend(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        (x + (y - x) * t).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

pub fn view(
    p: Palette,
    l: Language,
    id: &'static str,
    on: bool,
    motion: &Motion,
    focus: &FocusHandle,
    window: &Window,
) -> gpui::Stateful<gpui::Div> {
    let (t, animating) = motion.sample(on, Instant::now());
    if animating {
        window.request_animation_frame();
    }
    let track = blend(p.raised, p.accent, t);
    let border = blend(p.muted, p.accent, t);
    let knob = blend(p.second, if p.bg == 0x141415 { p.bg } else { p.panel }, t);
    let label = l.text(if on { "On" } else { "Off" });
    div()
        .id(id)
        .track_focus(focus)
        .tab_stop(true)
        .w(px(48.))
        .h(px(36.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(move |_, cx| cx.new(|_| NavTooltip { label, palette: p }).into())
        .child(
            div()
                .relative()
                .w(px(44.))
                .h(px(24.))
                .rounded(px(12.))
                .bg(rgb(track))
                .border_1()
                .border_color(rgb(border))
                .child(
                    div()
                        .absolute()
                        .left(px(1. + TRAVEL * t))
                        .top(px(1.))
                        .size(px(20.))
                        .rounded(px(10.))
                        .bg(rgb(knob)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn motion_endpoints_and_midpoint() {
        let now = Instant::now();
        assert_eq!(Motion::default().sample(false, now), (0., false));
        assert_eq!(Motion::default().sample(true, now), (1., false));
        let m = Motion {
            start: Some(now),
            from: 0.,
        };
        assert_eq!(m.sample(true, now), (0., true));
        assert_eq!(m.sample(true, now + DURATION / 2), (0.5, true));
        assert_eq!(m.sample(true, now + DURATION), (1., false));
        let reverse = Motion {
            start: Some(now),
            from: 0.5,
        };
        assert_eq!(reverse.sample(false, now), (0.5, true));
        assert_eq!(reverse.sample(false, now + DURATION), (0., false));
        assert_eq!(blend(0, 0xffffff, 0.5), 0x808080);
    }
}
