use super::*;
impl Console {
    pub(super) fn sync_browser(&self) -> Result<(), String> {
        let Some(server) = self.control_server() else {
            return Ok(());
        };
        server.revoke_browser();
        if self.settings.browser_enabled && self.mode.lock().is_ok_and(|m| m.can_control()) {
            let path = self
                .settings
                .browser
                .as_ref()
                .ok_or("Choose a browser in Settings")?;
            server.approve_browser_local(path)?;
        }
        Ok(())
    }
    fn toggle_browser_access(&mut self, cx: &mut Context<Self>) {
        self.browser_motion.toggle(self.settings.browser_enabled);
        self.settings.browser_enabled = !self.settings.browser_enabled;
        self.browser_settings_changed("Browser preference saved.");
        cx.notify();
    }
    pub(super) fn browser_settings_changed(&mut self, notice: &str) {
        self.persist(notice);
        if let Err(e) = self.sync_browser() {
            log_failure(Source::Browser, Failure::OperationFailed);
            self.message = e;
        }
    }
    fn browser_name(&self) -> String {
        let Some(p) = self.settings.browser.as_ref() else {
            return "Not detected".into();
        };
        browser::discover()
            .into_iter()
            .find(|b| &b.path == p)
            .map(|b| b.name.to_owned())
            .unwrap_or_else(|| {
                p.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
    }
    pub(super) fn browser_panel(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let l = self.settings.language;
        panel(p)
            .child(section_title(p, l.text("Browser")))
            .child(
                row().child(l.text("Browser access")).child(
                    toggle_switch::view(
                        p,
                        l,
                        "browser-toggle",
                        self.settings.browser_enabled,
                        &self.browser_motion,
                        &self.browser_toggle_focus,
                        window,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.browser_toggle_focus.focus(window);
                            this.toggle_browser_access(cx);
                        }),
                    )
                    .on_key_down(cx.listener(
                        |this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "space" | "enter")
                                && !event.is_held
                            {
                                this.toggle_browser_access(cx);
                            }
                        },
                    )),
                ),
            )
            .child(
                row()
                    .child(small(p, l.text(&self.browser_name()).to_owned()))
                    .child(
                        action(p, "choose-browser", l.text("Choose browser")).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.choose_path(picker::Kind::Browser, cx);
                            }),
                        ),
                    ),
            )
    }
}
