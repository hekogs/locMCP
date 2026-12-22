use serde::Serialize;
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::*,
};

pub(crate) const TOLERANCE: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Focus,
    Minimize,
    Maximize,
    Restore,
    Close,
    Move(i32, i32),
    Resize(i32, i32),
    Bounds(i32, i32, i32, i32),
    Drag(i32, i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) operation: Operation,
    pub(crate) headed: bool,
    pub(crate) verify_ms: u64,
}

impl Request {
    pub(crate) fn parse(operation: &str, args: &Value) -> Result<Self, String> {
        let integer = |key: &str, min: i64, max: i64| -> Result<i32, String> {
            args[key]
                .as_i64()
                .filter(|v| (min..=max).contains(v))
                .map(|v| v as i32)
                .ok_or_else(|| format!("Invalid window argument: {key}"))
        };
        let (pos, size) = (
            |key| integer(key, -32_768, 32_767),
            |key| integer(key, 100, 4096),
        );
        let operation = match operation {
            "focus" => Operation::Focus,
            "minimize" => Operation::Minimize,
            "maximize" => Operation::Maximize,
            "restore" => Operation::Restore,
            "close" => Operation::Close,
            "move" => Operation::Move(pos("x")?, pos("y")?),
            "resize" => Operation::Resize(size("width")?, size("height")?),
            "set_bounds" => {
                Operation::Bounds(pos("x")?, pos("y")?, size("width")?, size("height")?)
            }
            "drag_window" => Operation::Drag(pos("x")?, pos("y")?),
            _ => return Err("Unsupported window operation".into()),
        };
        let headed = args
            .get("headed")
            .map(|v| v.as_bool().ok_or("Invalid headed flag"))
            .transpose()?
            .unwrap_or(true);
        let verify_ms = args
            .get("verify_ms")
            .map(|v| {
                v.as_u64()
                    .filter(|n| (100..=1500).contains(n))
                    .ok_or("Invalid verify_ms (100 to 1500)")
            })
            .transpose()?
            .unwrap_or(650);
        Ok(Self {
            operation,
            headed,
            verify_ms,
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) visible: bool,
    pub(crate) minimized: bool,
    pub(crate) maximized: bool,
    pub(crate) foreground: bool,
    pub(crate) resizable: bool,
    pub(crate) can_minimize: bool,
    pub(crate) can_maximize: bool,
}

impl State {
    pub(crate) fn read(hwnd: HWND) -> Result<Self, String> {
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return Err("WINDOW_RECT_FAILED".into());
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let captionless = style & WS_CAPTION != WS_CAPTION;
            Ok(Self {
                x: rect.left,
                y: rect.top,
                width: rect
                    .right
                    .checked_sub(rect.left)
                    .ok_or("WINDOW_RECT_FAILED")?,
                height: rect
                    .bottom
                    .checked_sub(rect.top)
                    .ok_or("WINDOW_RECT_FAILED")?,
                visible: IsWindowVisible(hwnd) != 0,
                minimized: IsIconic(hwnd) != 0,
                maximized: IsZoomed(hwnd) != 0,
                foreground: GetForegroundWindow() == hwnd,
                resizable: captionless || style & WS_THICKFRAME != 0,
                can_minimize: captionless || style & WS_MINIMIZEBOX != 0,
                can_maximize: captionless || style & WS_MAXIMIZEBOX != 0,
            })
        }
    }
}

impl Operation {
    pub(crate) fn satisfied(self, before: State, actual: State) -> bool {
        let near = |a: i32, b: i32| a.abs_diff(b) <= TOLERANCE;
        match self {
            Self::Focus => actual.foreground,
            Self::Minimize => actual.minimized,
            Self::Maximize => actual.maximized && !actual.minimized,
            Self::Restore => !actual.minimized && (before.minimized || !actual.maximized),
            Self::Close => false,
            Self::Move(x, y) | Self::Drag(x, y) => near(actual.x, x) && near(actual.y, y),
            Self::Resize(w, h) => near(actual.width, w) && near(actual.height, h),
            Self::Bounds(x, y, w, h) => {
                near(actual.x, x)
                    && near(actual.y, y)
                    && near(actual.width, w)
                    && near(actual.height, h)
            }
        }
    }

    pub(crate) fn preflight(self, before: State, headed: bool) -> Result<(), String> {
        if !before.visible {
            return Err("WINDOW_NOT_VISIBLE".into());
        }
        if !headed {
            match self {
                Self::Focus | Self::Close => return Err("WINDOW_NEEDS_HEADED".into()),
                Self::Minimize if before.foreground && !before.minimized => {
                    return Err("WINDOW_NEEDS_HEADED".into());
                }
                Self::Maximize if !before.maximized || before.minimized => {
                    return Err("WINDOW_NEEDS_HEADED".into());
                }
                Self::Restore if before.minimized => return Err("WINDOW_NEEDS_HEADED".into()),
                _ => {}
            }
        }
        if matches!(
            self,
            Self::Move(..) | Self::Drag(..) | Self::Resize(..) | Self::Bounds(..)
        ) && (before.minimized || before.maximized)
        {
            return Err("WINDOW_RESTORE_REQUIRED".into());
        }
        if !self.satisfied(before, before) {
            match self {
                Self::Minimize if !before.can_minimize => {
                    return Err("WINDOW_MINIMIZE_NOT_SUPPORTED".into());
                }
                Self::Maximize if !before.can_maximize => {
                    return Err("WINDOW_MAXIMIZE_NOT_SUPPORTED".into());
                }
                Self::Resize(..) | Self::Bounds(..) if !before.resizable => {
                    return Err("WINDOW_RESIZE_NOT_SUPPORTED".into());
                }
                _ => {}
            }
        }
        if self == Self::Close && !before.foreground {
            return Err("TARGET_NOT_FOREGROUND".into());
        }
        Ok(())
    }

    pub(crate) fn scope(self) -> &'static str {
        match self {
            Self::Focus => "foreground",
            Self::Minimize | Self::Maximize | Self::Restore => "window_state",
            Self::Close => "window_closed",
            Self::Move(..) | Self::Drag(..) => "window_position",
            Self::Resize(..) => "window_size",
            Self::Bounds(..) => "window_bounds",
        }
    }
}

pub(crate) enum Delivery {
    AlreadySatisfied,
    Verified,
    Closed,
    Unverified,
}
pub(crate) fn report(
    operation: &str,
    op: Operation,
    delivery: Delivery,
    observed: Option<State>,
    original_foreground: HWND,
    reason: Option<&str>,
) -> Value {
    let requested = !matches!(delivery, Delivery::AlreadySatisfied);
    let verified = !matches!(delivery, Delivery::Unverified);
    let closed = matches!(delivery, Delivery::Closed);
    let foreground_unchanged = (!original_foreground.is_null())
        .then(|| unsafe { GetForegroundWindow() == original_foreground });
    let mut result = json!({"operation":operation,"requested":requested,"verified":verified,
        "disposition":{"delivery":if !requested {"not_delivered"} else if verified {"delivered_verified"} else {"delivered_unverified"},
            "retry": if requested {"unsafe"} else {"safe"}},
        "verification_scope":op.scope(),"observed":observed,
        "foreground_unchanged":foreground_unchanged,"closed":closed,
        "reason":reason,
        "next":if verified {"Use a fresh observation before another UI action."} else {"Inspect the window; do not blindly repeat the operation."}});
    if matches!(
        op,
        Operation::Move(..) | Operation::Drag(..) | Operation::Resize(..) | Operation::Bounds(..)
    ) {
        result["tolerance_px"] = json!(TOLERANCE);
    }
    if matches!(op, Operation::Drag(..)) {
        result["transport"] = json!("window_position");
        result["hardware_cursor"] = json!(false);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> State {
        State {
            x: -300,
            y: 100,
            width: 640,
            height: 480,
            visible: true,
            minimized: false,
            maximized: false,
            foreground: false,
            resizable: true,
            can_minimize: true,
            can_maximize: true,
        }
    }

    #[test]
    fn placement_and_window_state_readback() {
        let before = state();
        let op = Operation::Bounds(-300, 100, 640, 480);
        assert!(op.satisfied(
            before,
            State {
                width: 638,
                ..before
            }
        ));
        assert!(!op.satisfied(
            before,
            State {
                width: 637,
                ..before
            }
        ));
        assert!(!Operation::Maximize.satisfied(before, before));
        let minimized = State {
            minimized: true,
            ..before
        };
        let maximized = State {
            maximized: true,
            ..before
        };
        assert!(Operation::Restore.satisfied(minimized, maximized));
        assert!(!Operation::Restore.satisfied(maximized, maximized));
    }

    #[test]
    fn headed_and_style_policy() {
        let before = state();
        assert!(Operation::Focus.preflight(before, false).is_err());
        assert!(Operation::Maximize.preflight(before, false).is_err());
        assert!(
            Operation::Minimize
                .preflight(
                    State {
                        foreground: true,
                        ..before
                    },
                    false
                )
                .is_err()
        );
        assert!(
            Operation::Restore
                .preflight(
                    State {
                        minimized: true,
                        ..before
                    },
                    false
                )
                .is_err()
        );
        assert!(
            Operation::Restore
                .preflight(
                    State {
                        maximized: true,
                        ..before
                    },
                    false
                )
                .is_ok()
        );
        assert!(Operation::Minimize.preflight(before, false).is_ok());
        assert!(
            Operation::Resize(500, 500)
                .preflight(
                    State {
                        resizable: false,
                        ..before
                    },
                    true
                )
                .is_err()
        );
        assert!(
            Request::parse(
                "set_bounds",
                &json!({"x":-30,"y":3,"width":900,"height":700})
            )
            .is_ok()
        );
        assert!(Request::parse("set_bounds", &json!({"x":0,"y":0,"width":900})).is_err());
    }
}
