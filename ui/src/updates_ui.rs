use super::*;

pub(super) enum State {
    Idle,
    Checking,
    Status(&'static str),
    Available(update::Offer, bool),
    Downloading,
    Installing(update::Prepared),
}
impl Console {
    pub(super) fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.stopping
            || matches!(
                self.update,
                State::Checking | State::Downloading | State::Installing(_)
            )
        {
            return;
        }
        self.update = State::Checking;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async { update::check() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.update = match result {
                    Ok(None) => State::Status("You are up to date."),
                    Ok(Some(offer)) => State::Available(offer, false),
                    Err(reason) => State::Status(reason),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn download_update(&mut self, cx: &mut Context<Self>) {
        let State::Available(offer, true) = &self.update else {
            return;
        };
        if self.stopping || self.picker_pending || self.page != Page::Settings {
            return;
        }
        let offer = offer.clone();
        self.update = State::Downloading;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update::prepare(&offer) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(prepared)
                        if !this.stopping
                            && !this.picker_pending
                            && this.page == Page::Settings =>
                    {
                        this.update = State::Installing(prepared);
                        this.request_shutdown(false, cx);
                    }
                    Ok(_) => this.update = State::Status("Update canceled. Check again."),
                    Err(reason) => this.update = State::Status(reason),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn update_panel(&self, p: Palette, cx: &mut Context<Self>) -> gpui::Div {
        let l = self.settings.language;
        let mut header = row().child(format!(
            "{} {}",
            l.text("Version"),
            env!("CARGO_PKG_VERSION")
        ));
        header = match &self.update {
            State::Checking => header.child(small(p, l.text("Checking…"))),
            State::Downloading => header.child(small(p, l.text("Downloading…"))),
            State::Installing(_) => header.child(small(p, l.text("Restarting…"))),
            State::Available(_, false) => header.child(
                action(p, "update", l.text("Update")).on_click(cx.listener(|this, _, _, cx| {
                    if let State::Available(_, confirm) = &mut this.update {
                        *confirm = true;
                        cx.notify();
                    }
                })),
            ),
            State::Available(_, true) => header,
            _ => header.child(
                action(p, "check-update", l.text("Check"))
                    .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
            ),
        };
        let mut card = panel(p)
            .child(section_title(p, l.text("Updates")))
            .child(header);
        match &self.update {
            State::Status(message) => card = card.child(small(p, l.text(message))),
            State::Available(offer, confirm) => {
                let url = offer.notes();
                card = card.child(
                    row()
                        .child(
                            small(p, format!("{} {}", l.text("Available:"), offer.version))
                                .text_color(rgb(p.positive)),
                        )
                        .child(
                            action(p, "update-notes", l.text("Release notes"))
                                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                        ),
                );
                if *confirm {
                    card=card.child(small(p,l.text("After verification, locMCP will disconnect and restart. Install the update?")))
                    .child(row().child(action(p,"update-cancel",l.text("Cancel")).on_click(cx.listener(|this,_,_,cx|{
                        if let State::Available(_,confirm)=&mut this.update{*confirm=false;cx.notify();}
                    }))).child(action(p,"update-install",l.text("Install and restart")).on_click(cx.listener(|this,_,_,cx|this.download_update(cx)))));
                }
            }
            _ => (),
        }
        card.child(
            row().child(small(p, l.text("Check on startup"))).child(
                action(
                    p,
                    "startup-updates",
                    if self.settings.check_on_start {
                        l.text("On")
                    } else {
                        l.text("Off")
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.check_on_start = !this.settings.check_on_start;
                    if this.settings.save().is_err() {
                        this.settings.check_on_start = !this.settings.check_on_start;
                        this.message = "Could not save settings.".into();
                    }
                    cx.notify();
                })),
            ),
        )
    }
}
