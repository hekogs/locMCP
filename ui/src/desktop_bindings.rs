use super::*;
fn current_desktop_bindings(
    ids: &[String],
    mut read_current: impl FnMut() -> Result<locmcp_core::virtual_desktops::VirtualDesktop, String>,
) -> Result<Vec<String>, String> {
    const RESERVED: &str = "Desktop 1 is reserved for the user.";
    const CHANGED: &str = "The active desktop changed. Try again.";
    fn feedback(error: String) -> String {
        match error.as_str() {
            RESERVED => error,
            "Current desktop changed; refresh" => CHANGED.into(),
            _ => "Could not identify the active desktop. Try again.".into(),
        }
    }
    let desktop = read_current().map_err(feedback)?;
    if desktop.number == 1 {
        return Err(RESERVED.into());
    }
    if ids.contains(&desktop.id) {
        return Err("This desktop is already bound.".into());
    }
    let next = locmcp_core::virtual_desktops::update_binding(
        ids,
        std::slice::from_ref(&desktop),
        &desktop.id,
        true,
    )?;
    let rechecked = read_current().map_err(feedback)?;
    if rechecked.id != desktop.id || rechecked.number == 1 {
        return Err(CHANGED.into());
    }
    Ok(next)
}

impl Console {
    fn desktop_bindings_busy(&self) -> bool {
        self.stopping || self.stop_failed || self.picker_pending
    }
    fn bind_current_desktop(&mut self) {
        if self.desktop_bindings_busy() {
            return;
        }
        let next = current_desktop_bindings(
            &self.settings.bound_desktops,
            locmcp_core::virtual_desktops::current,
        );
        self.apply_desktop_bindings(next);
    }
    fn unbind_desktop(&mut self, id: &str) {
        if self.desktop_bindings_busy() {
            return;
        }
        let next = locmcp_core::virtual_desktops::update_binding(
            &self.settings.bound_desktops,
            &[],
            id,
            false,
        );
        self.apply_desktop_bindings(next);
    }
    fn apply_desktop_bindings(&mut self, next: Result<Vec<String>, String>) {
        let mut settings = self.settings.clone();
        match next {
            Ok(ids) => settings.bound_desktops = ids,
            Err(e) => {
                self.desktop_binding_feedback = Some(e);
                return;
            }
        }
        match settings.save() {
            Ok(()) => {
                self.settings = settings;
                self.sync_desktop_bindings();
                self.desktop_inventory = locmcp_core::virtual_desktops::discover();
                self.desktop_binding_feedback = None;
            }
            Err(e) => {
                log_failure(Source::Settings, Failure::PersistenceFailed);
                self.desktop_binding_feedback = Some(format!("Could not save settings: {e}"));
            }
        }
    }
    pub(super) fn sync_desktop_bindings(&self) {
        for server in [&self.server, &self.tunnel_server].into_iter().flatten() {
            if server
                .set_bound_desktops(&self.settings.bound_desktops)
                .is_err()
            {
                log_failure(Source::Desktop, Failure::OperationFailed);
            }
        }
    }
    fn toggle_hud(&mut self, cx: &mut Context<Self>) {
        self.hud_motion.toggle(self.settings.activity_hud);
        self.settings.activity_hud = !self.settings.activity_hud;
        locmcp_core::activity_hud::configure(
            self.settings.activity_hud,
            self.settings.language == Language::Russian,
        );
        self.persist("HUD preference saved.");
        cx.notify();
    }
    pub(super) fn desktop_bindings_panel(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let l = self.settings.language;
        let busy = self.desktop_bindings_busy();
        let bind = action(p, "bind-current-desktop", l.text("Bind"))
            .when(busy, |button| button.opacity(0.45))
            .when(!busy, |button| {
                button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.bind_current_desktop();
                        cx.notify();
                    }),
                )
            });
        let mut section = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .child(section_title(p, l.text("Agent desktops")))
                    .child(bind),
            )
            .child(
                row().child(l.text("Activity HUD")).child(
                    toggle_switch::view(
                        p,
                        l,
                        "hud-toggle",
                        self.settings.activity_hud,
                        &self.hud_motion,
                        &self.hud_focus,
                        window,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.hud_focus.focus(window);
                            this.toggle_hud(cx);
                        }),
                    )
                    .on_key_down(cx.listener(
                        |this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "space" | "enter")
                                && !event.is_held
                            {
                                this.toggle_hud(cx);
                            }
                        },
                    )),
                ),
            );
        if let Some(message) = &self.desktop_binding_feedback {
            section = section.child(small(p, l.message(message)));
        }
        let inventory = self.desktop_inventory.as_ref().ok();
        if self.settings.bound_desktops.is_empty() {
            return section.child(small(p, l.text("No bound desktops.")));
        }
        section = section.child(small(p, l.text("Bound desktops")));
        for id in &self.settings.bound_desktops {
            let desktop = inventory.and_then(|ds| ds.iter().find(|desktop| &desktop.id == id));
            let title = desktop
                .map(|desktop| {
                    desktop
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("{} {}", l.text("Desktop"), desktop.number))
                })
                .unwrap_or_else(|| {
                    format!(
                        "{} …{}",
                        l.text("Desktop"),
                        &id[id.len().saturating_sub(8)..]
                    )
                });
            let status = match desktop {
                Some(desktop) if desktop.number > 1 => l.text("Bound"),
                Some(_) => l.text("Reserved"),
                None => l.text("Unavailable"),
            };
            let id = id.clone();
            let unbind = action(
                p,
                SharedString::from(format!("unbind-{id}")),
                l.text("Unbind"),
            )
            .when(busy, |button| button.opacity(0.45))
            .when(!busy, |button| {
                button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.unbind_desktop(&id);
                        cx.notify();
                    }),
                )
            });
            section = section.child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().overflow_hidden().child(title))
                            .child(small(p, status)),
                    )
                    .child(unbind),
            );
        }
        section
    }
}

#[cfg(test)]
mod desktop_binding_tests {
    use super::current_desktop_bindings;
    use locmcp_core::virtual_desktops::VirtualDesktop;

    fn desktop(number: usize) -> VirtualDesktop {
        VirtualDesktop {
            id: uuid::Uuid::new_v4().to_string(),
            number,
            name: None,
        }
    }

    #[test]
    fn appends_only_the_stable_active_desktop() {
        let first = desktop(2);
        let current = desktop(3);
        let previously_bound = vec![first.id];
        let mut reads = 0;
        let next = current_desktop_bindings(&previously_bound, || {
            reads += 1;
            Ok(current.clone())
        })
        .unwrap();
        assert_eq!(next, [previously_bound[0].clone(), current.id]);
        assert_eq!(reads, 2);
    }

    #[test]
    fn rejects_reserved_duplicate_missing_and_changed_desktops() {
        let current = desktop(2);
        let other = desktop(3);
        let reserved = desktop(1);
        assert_eq!(
            current_desktop_bindings(&[], || Ok(reserved.clone())).unwrap_err(),
            "Desktop 1 is reserved for the user."
        );
        assert_eq!(
            current_desktop_bindings(std::slice::from_ref(&current.id), || Ok(current.clone()))
                .unwrap_err(),
            "This desktop is already bound."
        );
        assert_eq!(
            current_desktop_bindings(&[], || Err(
                "Current desktop is not in the inventory; refresh".into()
            ))
            .unwrap_err(),
            "Could not identify the active desktop. Try again."
        );
        let mut readings = [current, other].into_iter();
        assert_eq!(
            current_desktop_bindings(&[], || Ok(readings.next().unwrap())).unwrap_err(),
            "The active desktop changed. Try again."
        );
    }
}
