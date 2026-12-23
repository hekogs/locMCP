use serde_json::{Value, json};
use std::sync::Mutex;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
#[derive(Default)]
pub(crate) struct Guard(Mutex<Option<u32>>);
fn stamp() -> Result<u32, String> {
    let mut i = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut i) } == 0 {
        Err("Input state unavailable".into())
    } else {
        Ok(i.dwTime)
    }
}
impl Guard {
    pub(crate) fn check(&self) -> Result<(), String> {
        if let Some(old) = *self.0.lock().map_err(|_| "Input guard busy")?
            && stamp()? != old
        {
            return Err(
                "Input changed. Pause and inspect before explicitly resuming agent_interrupt."
                    .into(),
            );
        }
        Ok(())
    }
    pub(crate) fn manage(&self, a: &Value) -> Result<Value, String> {
        let mut state = self.0.lock().map_err(|_| "Input guard busy")?;
        match a["operation"].as_str() {
            Some("arm") if state.is_none() => *state = Some(stamp()?),
            Some("arm" | "status") => {}
            Some("resume") => *state = Some(stamp()?),
            Some("disarm") => *state = None,
            _ => return Err("Choose arm, status, resume or disarm".into()),
        }
        let paused = match *state {
            Some(t) => stamp()? != t,
            None => false,
        };
        Ok(
            json!({"physical_mouse_active":crate::physical_input::moving(),"automatic_mouse_pause":true,"armed":state.is_some(),"paused":paused,"scope":"between desktop commands; Windows may include synthesized input"}),
        )
    }
}
