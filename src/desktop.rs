#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub title: String,
    pub class: String,
}

#[cfg(windows)]
mod discovery {
    use super::WindowInfo;
    use std::{
        collections::HashMap,
        time::{Duration, Instant},
    };
    use uuid::Uuid;
    use windows_sys::{
        Win32::{
            Foundation::{CloseHandle, FILETIME, HWND, LPARAM},
            System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
            UI::WindowsAndMessaging::{
                EnumWindows, GA_ROOT, GetAncestor, GetClassNameW, GetWindowTextW,
                GetWindowThreadProcessId, IsWindowVisible,
            },
        },
        core::BOOL,
    };

    const MAX_WINDOWS: usize = 256;
    const TTL: Duration = Duration::from_secs(60);

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    pub(crate) struct Identity {
        pub(crate) handle: usize,
        pub(crate) pid: u32,
        tid: u32,
        class: String,
        process_started: Option<u64>,
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Target {
        pub(crate) info: WindowInfo,
        pub(crate) identity: Identity,
    }

    fn process_started(pid: u32) -> Option<u64> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut started = FILETIME::default();
            let mut exited = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            let ok = GetProcessTimes(process, &mut started, &mut exited, &mut kernel, &mut user);
            CloseHandle(process);
            (ok != 0).then_some(
                (u64::from(started.dwHighDateTime) << 32) | u64::from(started.dwLowDateTime),
            )
        }
    }

    impl Target {
        fn inspect(hwnd: HWND) -> Option<Self> {
            unsafe {
                if hwnd.is_null()
                    || IsWindowVisible(hwnd) == 0
                    || GetAncestor(hwnd, GA_ROOT) != hwnd
                {
                    return None;
                }
                let mut pid = 0;
                let tid = GetWindowThreadProcessId(hwnd, &mut pid);
                if tid == 0 || pid == 0 || pid == std::process::id() {
                    return None;
                }
                let mut title = [0u16; 512];
                let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
                if n <= 0 {
                    return None;
                }
                let title = String::from_utf16_lossy(&title[..n as usize]);
                if title == "locMCP"
                    || title == crate::agent_cursor::WINDOW_TITLE
                    || (title.starts_with("locMCP ") && title.ends_with(" agent cursor"))
                {
                    return None;
                }
                let mut class = [0u16; 256];
                let c = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
                if c <= 0 {
                    return None;
                }
                let class = String::from_utf16_lossy(&class[..c as usize]);
                let started = process_started(pid);
                let mut current = 0;
                if GetWindowThreadProcessId(hwnd, &mut current) != tid || current != pid {
                    return None;
                }
                Some(Self {
                    info: WindowInfo {
                        title,
                        class: class.clone(),
                    },
                    identity: Identity {
                        handle: hwnd as usize,
                        pid,
                        tid,
                        class,
                        process_started: started,
                    },
                })
            }
        }

        pub(crate) fn same_process(&self, other: &Self) -> bool {
            self.identity.pid == other.identity.pid
                && self.identity.process_started.is_some()
                && self.identity.process_started == other.identity.process_started
        }
        pub(crate) fn has_process_identity(&self) -> bool {
            self.identity.process_started.is_some()
        }

        pub(crate) fn still_exists(&self) -> bool {
            use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
            let hwnd = self.identity.handle as HWND;
            let mut pid = 0;
            let mut class = [0u16; 256];
            unsafe {
                if IsWindow(hwnd) == 0
                    || GetWindowThreadProcessId(hwnd, &mut pid) != self.identity.tid
                    || pid != self.identity.pid
                {
                    return false;
                }
                let length = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
                length > 0
                    && String::from_utf16_lossy(&class[..length as usize]) == self.identity.class
                    && self.identity.process_started.is_none_or(|start| {
                        process_started(pid).is_none_or(|current| current == start)
                    })
            }
        }

        pub(crate) fn current(&self) -> Option<Self> {
            Self::inspect(self.identity.handle as HWND).filter(|now| now.identity == self.identity)
        }
    }

    pub(crate) fn targets() -> Vec<Target> {
        sample_targets().0
    }

    pub(crate) fn sample_targets() -> (Vec<Target>, bool) {
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            let out = unsafe { &mut *(data as *mut Vec<Target>) };
            if out.len() >= MAX_WINDOWS {
                return 0;
            }
            if let Some(target) = Target::inspect(hwnd) {
                out.push(target);
            }
            1
        }
        let mut out = Vec::new();
        let complete =
            unsafe { EnumWindows(Some(visit), (&mut out as *mut Vec<Target>) as LPARAM) } != 0;
        (out, complete)
    }

    pub(crate) fn target_by_title(title: &str) -> Result<Target, String> {
        let mut matches = targets().into_iter().filter(|w| w.info.title == title);
        let first = matches.next().ok_or("WINDOW_NOT_FOUND")?;
        if matches.next().is_some() {
            return Err("AMBIGUOUS_TARGET; select window_id from agent_windows".into());
        }
        Ok(first)
    }

    #[derive(Default)]
    pub(crate) struct WindowIds {
        stamp: Option<(u64, Instant)>,
        entries: HashMap<String, Target>,
    }

    impl WindowIds {
        fn fresh(&self, epoch: u64, now: Instant) -> bool {
            self.stamp.is_some_and(|(issued_epoch, issued)| {
                issued_epoch == epoch && now.saturating_duration_since(issued) < TTL
            })
        }

        pub(crate) fn refresh(
            &mut self,
            epoch: u64,
            targets: Vec<Target>,
        ) -> Vec<(String, WindowInfo)> {
            self.refresh_at(epoch, targets, Instant::now())
        }

        fn refresh_at(
            &mut self,
            epoch: u64,
            targets: Vec<Target>,
            now: Instant,
        ) -> Vec<(String, WindowInfo)> {
            let mut old = if self.fresh(epoch, now) {
                std::mem::take(&mut self.entries)
                    .into_iter()
                    .map(|(id, target)| (target.identity, id))
                    .collect::<HashMap<_, _>>()
            } else {
                self.entries.clear();
                HashMap::new()
            };
            let mut result = Vec::new();
            for target in targets.into_iter().take(MAX_WINDOWS) {
                let id = old
                    .remove(&target.identity)
                    .unwrap_or_else(|| format!("w-{}", Uuid::new_v4().simple()));
                result.push((id.clone(), target.info.clone()));
                self.entries.insert(id, target);
            }
            self.stamp = Some((epoch, now));
            result
        }

        fn lookup_at(&self, epoch: u64, id: &str, now: Instant) -> Option<&Target> {
            self.fresh(epoch, now)
                .then(|| self.entries.get(id))
                .flatten()
        }

        pub(crate) fn known(&self, epoch: u64, id: &str) -> Option<Target> {
            self.lookup_at(epoch, id, Instant::now()).cloned()
        }

        pub(crate) fn lookup(&self, epoch: u64, id: &str) -> Option<Target> {
            self.lookup_at(epoch, id, Instant::now())
                .and_then(Target::current)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn fake(handle: usize, title: &str) -> Target {
            Target {
                info: WindowInfo {
                    title: title.into(),
                    class: "fixture".into(),
                },
                identity: Identity {
                    handle,
                    pid: 1234,
                    tid: 1,
                    class: "fixture".into(),
                    process_started: Some(24),
                },
            }
        }

        #[test]
        fn opaque_ids_follow_identity_not_title_and_expire() {
            let mut ids = WindowIds::default();
            let t = Instant::now();
            let first = ids.refresh_at(1, vec![fake(1, "Same"), fake(2, "Same")], t);
            assert_ne!(first[0].0, first[1].0);
            let renewed = ids.refresh_at(1, vec![fake(2, "Renamed"), fake(1, "Same")], t);
            assert_eq!(renewed[0].0, first[1].0);
            assert_eq!(renewed[1].0, first[0].0);
            assert!(ids.lookup_at(2, &first[0].0, t).is_none());
            assert!(ids.lookup_at(1, &first[0].0, t + TTL).is_none());
            assert!(WindowIds::default().lookup_at(1, &first[0].0, t).is_none());
            let mut replacement = fake(1, "Same");
            replacement.identity.process_started = Some(25);
            let refreshed = ids.refresh_at(1, vec![replacement], t + Duration::from_secs(1));
            assert_ne!(refreshed[0].0, first[0].0);
            assert!(
                ids.lookup_at(1, &first[1].0, t + Duration::from_secs(1))
                    .is_none()
            );
        }
    }
}

#[cfg(windows)]
pub(crate) use discovery::{Target, WindowIds, sample_targets, target_by_title, targets};

#[cfg(windows)]
pub fn windows() -> Vec<WindowInfo> {
    targets().into_iter().map(|target| target.info).collect()
}

#[cfg(not(windows))]
pub fn windows() -> Vec<WindowInfo> {
    Vec::new()
}
