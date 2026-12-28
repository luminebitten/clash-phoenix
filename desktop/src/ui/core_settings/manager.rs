use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};

use super::{CoreCheck, CoreSettings, CoreTransfer, TransferKind, model::installed_cores, progress_block, result_line};
use crate::{
    config::CoreFamily,
    feat::CoreStatus,
    ui::{
        caption,
        kit::{self, ButtonIcon, Tone},
        locale::t,
        style,
    },
};

const fn icon(family: CoreFamily) -> &'static str {
    match family {
        CoreFamily::Mihomo => "cores/mihomo.png",
        CoreFamily::ClashRs => "cores/clash-rs.png",
        CoreFamily::Meow => "cores/meow.png",
    }
}

impl CoreSettings {
    pub(super) fn core_card(&self, window: &Window, cx: &Context<Self>) -> Div {
        let mut card = kit::card(cx).min_w_0().flex_shrink_0();
        if self.state.is_none() {
            return card.child(match &self.load_error {
                Some(error) => kit::banner(Tone::Error, None, error.clone(), None, cx),
                None => kit::muted(t!("shared.statuses.loading"), cx),
            });
        }
        let Some(current) = self.selected_status() else {
            return card.child(
                result_line(&self.core_result, cx).unwrap_or_else(|| kit::muted(t!("shared.statuses.loading"), cx)),
            );
        };
        let columns = if caption::viewport(window).width < px(620.) {
            1
        } else {
            2
        };
        card = card.child(self.core_row(current, cx));
        if let Some(transfer) = &self.transfer {
            card = card.child(self.transfer_progress(transfer, cx));
        } else if let Some(target) = self.changing_core {
            card = card.child(kit::row().px_2().child(kit::spinner(cx.theme().primary)).child(format!(
                "{} · {}",
                target.display_name(),
                t!("settings.statuses.clash.switching")
            )));
        }
        if let Some(result) = result_line(&self.core_result, cx) {
            card = card.child(result);
        }
        if let Some(Err(error)) = &self.core_version {
            card = card.child(kit::banner(Tone::Warning, None, error.clone(), None, cx));
        }
        card.child(
            div().grid().grid_cols(columns).gap_2().children(
                self.cores
                    .iter()
                    .filter(|status| status.core != current.core)
                    .map(|status| self.core_row(status, cx)),
            ),
        )
        .child(
            kit::row().justify_end().child(
                kit::button(
                    "core-check",
                    t!("settings.components.verge.advanced.fields.checkUpdates"),
                )
                .primary()
                .disabled(self.busy() || installed_cores(&self.cores).next().is_none())
                .when(self.checking_cores(), |button| kit::loading_primary_button(button, cx))
                .on_click(cx.listener(|view, _, _, cx| view.check_cores(cx))),
            ),
        )
    }

    fn core_row(&self, status: &CoreStatus, cx: &Context<Self>) -> Div {
        let core = status.core;
        let selected = core == self.config.selected_core;
        let busy = self.busy();
        let theme = cx.theme();
        let transferring = self.transfer.as_ref().is_some_and(|transfer| transfer.core == core);
        let switching = self.changing_core == Some(core);
        let check = self.checks.get(&core);
        let running_version = if selected { self.running_version() } else { None };
        let latest = check.and_then(|check| check.update_for(status));
        let version = if latest.is_some() {
            status.version.as_deref().or(running_version)
        } else {
            running_version.or(status.version.as_deref())
        };
        let detail: SharedString = if transferring && !status.installed {
            t!("settings.statuses.clash.downloading")
        } else if !status.installed && core.is_bundled() {
            t!("settings.modals.clashCore.bundledMissing")
        } else if !status.installed {
            t!("settings.modals.clashCore.notDownloaded")
        } else {
            let old = version.map_or_else(|| t!("settings.modals.clashCore.versionUnknown"), SharedString::from);
            match latest {
                Some(new) => format!("{old} → {new}").into(),
                None => old,
            }
        };
        let labels = kit::column()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(selected, |d| d.text_size(px(style::TEXT_LG)))
                    .child(core.display_name()),
            )
            .child(
                kit::muted(detail.clone(), cx)
                    .whitespace_normal()
                    .when(latest.is_some(), |d| d.text_color(theme.foreground)),
            )
            .when(selected && self.stopped(), |d| {
                d.child(kit::muted(t!("home.components.systemInfo.badges.notRunning"), cx))
            });
        let identity = kit::row()
            .flex_1()
            .min_w_0()
            .py_2()
            .px_2()
            .child(
                img(icon(core.family()))
                    .size(px(if selected { 44. } else { 32. }))
                    .rounded(px(style::RADIUS_MD))
                    .flex_shrink_0(),
            )
            .child(labels)
            .when(matches!(check, Some(CoreCheck::Checking)), |d| {
                d.child(kit::spinner(theme.primary))
            })
            .when(
                !status.installed && !core.is_bundled() && !transferring && !switching,
                |d| d.child(kit::material("DownloadRounded", 18., theme.muted_foreground)),
            )
            .when(
                matches!(check, Some(CoreCheck::Found(_))) && latest.is_none() && status.installed && !switching,
                |d| d.child(kit::material("CheckRounded", 18., theme.success)),
            );

        let row = kit::row().gap_1().min_w_0();
        let mut row = if selected {
            row.child(
                identity
                    .id("core-current")
                    .role(gpui::Role::RadioButton)
                    .aria_label(format!("{} · {detail}", core.display_name()))
                    .aria_toggled(gpui::Toggled::True),
            )
        } else {
            row.child(
                gpui_base::Button::new(core.id())
                    .flex_1()
                    .min_w_0()
                    .line_height(relative(1.4))
                    .rounded(px(style::RADIUS_MD))
                    .accessibility_label(format!("{} · {detail}", core.display_name()))
                    .disabled(busy)
                    .when(!busy, |button| button.cursor_pointer())
                    .hover(|s| s.bg(theme.list_hover))
                    .focus_visible(|s| s.border_2().border_color(theme.ring))
                    .child(identity)
                    .on_click(cx.listener(move |view, _, _, cx| view.select_core(core, cx))),
            )
        };
        if latest.is_some() && !transferring {
            let label = format!(
                "{} · {}",
                t!("settings.modals.update.actions.update"),
                core.display_name()
            );
            row = row.child(
                kit::icon_button(
                    ("core-update", core as usize),
                    ButtonIcon::Regular("CloudDownloadRounded", theme.primary),
                    label,
                    cx,
                )
                .disabled(busy)
                .on_click(cx.listener(move |view, _, _, cx| view.start_transfer(core, TransferKind::Update, cx))),
            );
        }
        if selected {
            let restart = if self.core_restart_job.busy() {
                kit::loading_icon_button("core-restart", t!("settings.statuses.clash.restarting"), 34.)
            } else {
                kit::icon_button("core-restart", "RestartAltRounded", t!("shared.actions.restart"), cx)
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, _, cx| view.restart_core(cx)))
            };
            row = row.child(restart);
        }
        let mut item = kit::column()
            .gap_1()
            .min_w_0()
            .rounded(px(style::RADIUS_MD))
            .when(selected, |d| d.bg(theme.primary.opacity(0.10)).p_1().pr_3())
            .when(!selected && (switching || transferring), |d| d.bg(theme.muted))
            .child(row);
        if let Some(CoreCheck::Failed(error)) = check {
            item = item.child(kit::banner(
                Tone::Error,
                Some(t!("settings.modals.clashCore.checkFailed")),
                error.clone(),
                None,
                cx,
            ));
        }
        item
    }

    fn transfer_progress(&self, transfer: &CoreTransfer, cx: &Context<Self>) -> Div {
        let action = match transfer.kind {
            TransferKind::Download => t!("settings.statuses.clash.downloading"),
            TransferKind::Update => t!("settings.statuses.clash.updating"),
        };
        let title = kit::row()
            .flex_wrap()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{} · {action}", transfer.core.display_name())),
            )
            .when(transfer.kind == TransferKind::Download, |d| {
                d.child(
                    kit::button("core-download-cancel", t!("shared.actions.cancel"))
                        .when(transfer.cancelling, kit::loading_button)
                        .on_click(cx.listener(|view, _, _, cx| view.cancel_core_download(cx))),
                )
            });
        kit::column()
            .gap_1()
            .px_2()
            .child(title)
            .child(progress_block("core-progress", transfer.progress, cx))
    }
}
