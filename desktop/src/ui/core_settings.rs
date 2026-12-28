mod manager;
mod model;
mod stream;

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Div, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, button::ButtonVariants as _, progress::Progress,
    switch::Switch,
};

use crate::{
    config::{ClashCore, Config, IVerge},
    core::{
        CoreManager, SilentUpdater,
        handle::Handle,
        manager::RunningMode,
        runstate::{PendingAction, RUN_STATE, RunState, ServiceHealth},
        updater::InstallUpdateOutcome,
    },
    desktop,
    feat::{self, CoreStatus, ServiceInstallOutcome},
    ui::{
        format,
        kit::{self, AsyncJob, Modal, ModalAction, Tone},
        locale::t,
        style,
    },
};

use self::model::{
    AppUpdateStatus, CoreCheck, CoreConfigSnapshot, DOCS_URL, DirectoryKind, DownloadProgress, GITHUB_ISSUES_URL,
    GITHUB_REPO_URL, PendingConfirmation, RuntimeDiagnosticsSnapshot, ServiceOperation, can_continue_with_sidecar,
    can_uninstall_service, format_uptime, parse_diagnostic_lines, primary_service_action, release_tag_url,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Loaded {
    state: RunState,
    config: CoreConfigSnapshot,
    diagnostics: RuntimeDiagnosticsSnapshot,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferKind {
    Download,
    Update,
}

struct CoreTransfer {
    core: ClashCore,
    kind: TransferKind,
    progress: DownloadProgress,
    cancelling: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Core,
    Service,
    EnableTun,
    Uninstall,
    Update,
    Graphics,
}

impl Section {
    pub(super) fn title(self) -> SharedString {
        match self {
            Self::Graphics => t!("settings.components.verge.advanced.fields.graphics"),
            Self::Core => t!("settings.sections.clash.form.fields.clashCore"),
            Self::Service => t!("home.components.systemInfo.fields.runningMode"),
            Self::EnableTun => t!("layout.components.sysproxyPrivilege.tunTitle"),
            Self::Uninstall => service_label(ServiceOperation::Uninstall),
            Self::Update => t!("settings.components.verge.advanced.fields.checkUpdates"),
        }
    }

    pub(super) const fn dimensions(self) -> (f32, f32) {
        match self {
            Self::Core => (630., 610.),
            Self::Service | Self::EnableTun | Self::Uninstall => (550., 310.),
            Self::Update => (540., 285.),
            Self::Graphics => (540., 320.),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Conf,
    CoreDir,
    Logs,
    Update,
    Uwp,
    Exit,
    Diagnostics,
    Version,
}

pub(super) struct UpdateAvailable;
impl gpui::EventEmitter<UpdateAvailable> for CoreSettings {}

pub(crate) struct CoreSettings {
    section: Section,
    scroll: ScrollHandle,
    state: Option<RunState>,
    config: CoreConfigSnapshot,
    diagnostics: RuntimeDiagnosticsSnapshot,
    load_error: Option<String>,
    load_job: AsyncJob,
    core_version: Option<Result<String, String>>,
    version_job: AsyncJob,

    service_busy: Option<ServiceOperation>,
    service_result: Option<Result<SharedString, SharedString>>,

    cores: Vec<CoreStatus>,
    cores_job: AsyncJob,
    checks: HashMap<ClashCore, CoreCheck>,
    changing_core: Option<ClashCore>,
    core_restart_job: AsyncJob,
    core_result: Option<Result<SharedString, SharedString>>,
    transfer: Option<CoreTransfer>,

    app_update: AppUpdateStatus,
    update_gen: u64,
    update_cancelling: bool,
    auto_update_job: AsyncJob,

    pending: Option<PendingConfirmation>,
    confirm_focus: FocusHandle,
    lifecycle_job: AsyncJob,
    uwp_job: AsyncJob,
    show_diagnostics: bool,
}

impl CoreSettings {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            section: Section::Core,
            scroll: ScrollHandle::new(),
            state: None,
            config: CoreConfigSnapshot::default(),
            diagnostics: RuntimeDiagnosticsSnapshot::default(),
            load_error: None,
            load_job: AsyncJob::default(),
            core_version: None,
            version_job: AsyncJob::default(),
            service_busy: None,
            service_result: None,
            cores: Vec::new(),
            cores_job: AsyncJob::default(),
            checks: HashMap::new(),
            changing_core: None,
            core_restart_job: AsyncJob::default(),
            core_result: None,
            transfer: None,
            app_update: AppUpdateStatus::Idle,
            update_gen: 0,
            update_cancelling: false,
            auto_update_job: AsyncJob::default(),
            pending: None,
            confirm_focus: cx.focus_handle(),
            lifecycle_job: AsyncJob::default(),
            uwp_job: AsyncJob::default(),
            show_diagnostics: false,
        }
    }

    pub(super) fn select(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.scroll.set_offset(Default::default());
        if section == Section::Core && !self.cores_busy() {
            self.checks.clear();
            self.refresh_cores(cx);
        }
        self.pending = if section == Section::Uninstall && !self.busy() {
            Some(PendingConfirmation::Service(ServiceOperation::Uninstall))
        } else {
            None
        };
        cx.notify();
    }

    pub(super) fn version(&self) -> SharedString {
        if self.stopped() {
            return t!("home.components.systemInfo.badges.notRunning");
        }
        self.running_version()
            .or_else(|| self.selected_status()?.version.as_deref())
            .map_or_else(SharedString::default, SharedString::from)
    }

    fn stopped(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|state| state.mode == RunningMode::NotRunning)
    }

    fn selected_status(&self) -> Option<&CoreStatus> {
        self.cores
            .iter()
            .find(|status| status.core == self.config.selected_core)
    }

    fn running_version(&self) -> Option<&str> {
        self.core_version
            .as_ref()
            .and_then(|v| v.as_deref().ok())
            .filter(|version| !version.trim().is_empty())
    }

    pub(super) fn app_version() -> String {
        format!("v{VERSION}")
    }

    pub(super) fn action_busy(&self, action: Action) -> bool {
        match action {
            Action::Uwp => self.uwp_job.busy(),
            Action::Update => matches!(self.app_update, AppUpdateStatus::Checking),
            Action::Exit => self.lifecycle_job.busy(),
            _ => false,
        }
    }

    pub(super) fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Conf => self.open_dir(DirectoryKind::AppConf, cx),
            Action::CoreDir => self.open_dir(DirectoryKind::Core, cx),
            Action::Logs => self.open_dir(DirectoryKind::Logs, cx),
            Action::Uwp => self.open_uwp(cx),
            Action::Update
                if matches!(
                    self.app_update,
                    AppUpdateStatus::Available { .. } | AppUpdateStatus::Downloading { .. }
                ) =>
            {
                cx.emit(UpdateAvailable)
            }
            Action::Update => self.check_update(cx),
            Action::Exit => {
                let owner = cx.weak_entity();
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let owner = owner.clone();
                    dialog
                        .centered()
                        .entrance(gpui_component::dialog::DialogEntrance::Fade)
                        .show_cancel(true)
                        .title(t!("settings.components.verge.advanced.fields.exit"))
                        .description("Clash Phoenix and its core will stop.")
                        .ok_text(t!("shared.actions.confirm"))
                        .cancel_text(t!("shared.actions.cancel"))
                        .on_ok(move |_, _, cx| {
                            let _ = owner.update(cx, |view, cx| view.app_lifecycle(false, cx));
                            true
                        })
                });
            }
            Action::Diagnostics => {
                let success = t!("shared.feedback.notifications.common.copySuccess");
                let graphics = graphics_info(window);
                kit::run(
                    cx,
                    async move {
                        let text = tokio::task::spawn_blocking(crate::core::sysinfo::diagnostic_info).await?;
                        desktop::copy_text(format!("{text}\n{graphics}")).await
                    },
                    move |_, result, _| match result {
                        Ok(()) => kit::notice(success),
                        Err(err) => kit::error(err),
                    },
                );
            }
            Action::Version => self.copy(
                Self::app_version(),
                t!("settings.components.verge.advanced.notifications.versionCopied"),
                cx,
            ),
        }
    }

    pub(super) fn links(&self, cx: &Context<Self>) -> Div {
        kit::row().gap_0().children(
            [
                (
                    "manual",
                    "HelpOutlineRounded",
                    t!("settings.page.actions.manual"),
                    DOCS_URL,
                ),
                ("github", "GitHub", t!("settings.page.actions.github"), GITHUB_REPO_URL),
            ]
            .into_iter()
            .map(|(id, icon, label, url)| {
                kit::icon_button(id, icon, label, cx)
                    .h(px(40.))
                    .w(px(40.))
                    .on_click(cx.listener(move |view, _, _, cx| view.open_url(url.to_owned(), cx)))
            }),
        )
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_job.start(cx, load(), |view, result, cx| {
            match result {
                Ok(loaded) => {
                    view.state = Some(loaded.state);
                    view.set_selected_core(loaded.config.selected_core);
                    // Keep the optimistic preference while its patch is still in flight.
                    if !view.auto_update_job.busy() {
                        view.config.auto_check_update = loaded.config.auto_check_update;
                    }
                    view.diagnostics = loaded.diagnostics;
                    view.load_error = None;
                }
                Err(err) => view.load_error = Some(format!("{err:#}")),
            }
            view.refresh_core_version(cx);
        });
    }

    fn set_selected_core(&mut self, core: ClashCore) {
        if self.config.selected_core != core {
            self.config.selected_core = core;
            self.version_job.cancel();
            self.core_version = None;
        }
    }

    fn refresh_core_version(&mut self, cx: &mut Context<Self>) {
        let running = self
            .state
            .as_ref()
            .is_some_and(|state| state.mode != RunningMode::NotRunning);
        if !running {
            self.version_job.cancel();
            self.core_version = None;
            return;
        }
        if self.changing_core.is_some()
            || self
                .transfer
                .as_ref()
                .is_some_and(|t| t.core == self.config.selected_core)
        {
            return;
        }
        self.version_job.start(
            cx,
            async {
                let version = tokio::time::timeout(std::time::Duration::from_secs(5), Handle::mihomo().get_version())
                    .await
                    .map_err(|_| anyhow::anyhow!("core version request timed out"))?
                    .map_err(|err| anyhow::anyhow!("{err}"))?;
                Ok(version.version)
            },
            |view, result, _| {
                view.core_version = Some(result.map_err(|err| format!("{err:#}")));
            },
        );
    }

    fn busy(&self) -> bool {
        self.service_busy.is_some() || self.cores_busy() || self.app_update.is_installing()
    }

    fn cores_busy(&self) -> bool {
        self.changing_core.is_some()
            || self.core_restart_job.busy()
            || self.cores_job.busy()
            || self.checking_cores()
            || self.transfer.is_some()
    }

    // ---- confirmations ----

    fn request(&mut self, confirmation: PendingConfirmation, cx: &mut Context<Self>) {
        if self.lifecycle_job.busy() {
            return;
        }
        self.pending = Some(confirmation);
        cx.notify();
    }

    fn cancel_confirmation(&mut self, cx: &mut Context<Self>) {
        if self.lifecycle_job.busy() {
            return;
        }
        self.pending = None;
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending {
            PendingConfirmation::Service(op) => self.run_service(op, cx),
            PendingConfirmation::DownloadCore(core) => self.start_transfer(core, TransferKind::Download, cx),
            PendingConfirmation::RestartApp => self.app_lifecycle(true, cx),
        }
        cx.notify();
    }

    // ---- service ----

    fn service_requested(&mut self, op: ServiceOperation, cx: &mut Context<Self>) {
        if matches!(op, ServiceOperation::RestartCore) || self.section == Section::EnableTun && !op.is_destructive() {
            self.run_service(op, cx);
        } else {
            self.request(PendingConfirmation::Service(op), cx);
        }
    }

    fn run_service(&mut self, op: ServiceOperation, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.service_busy = Some(op);
        self.service_result = None;
        let enable_tun = self.section == Section::EnableTun
            && !matches!(op, ServiceOperation::ContinueWithSidecar | ServiceOperation::Uninstall);
        kit::run(
            cx,
            async move {
                let message = match op {
                    ServiceOperation::Install | ServiceOperation::Reinstall | ServiceOperation::Repair => {
                        let action = match op {
                            ServiceOperation::Install => PendingAction::Install,
                            ServiceOperation::Reinstall => PendingAction::Reinstall,
                            _ => PendingAction::ForceReinstall,
                        };
                        if let ServiceInstallOutcome::Sidecar { reason } = feat::install_service(action).await? {
                            return Ok(SharedString::from(format::template(
                                &t!("settings.feedback.notifications.clashService.permissionFallback"),
                                &[("{{reason}}", &reason)],
                            )));
                        }
                        feat::restart_core().await?;
                        if op == ServiceOperation::Install {
                            t!("settings.feedback.notifications.clashService.installSuccess")
                        } else {
                            t!("layout.components.serviceMigration.success")
                        }
                    }
                    ServiceOperation::Uninstall => {
                        CoreManager::global().uninstall_service_and_start_sidecar().await?;
                        t!("settings.feedback.notifications.clashService.uninstallSuccess")
                    }
                    ServiceOperation::ContinueWithSidecar => {
                        CoreManager::global().continue_with_sidecar(None).await?;
                        t!("home.components.systemInfo.badges.sidecarMode")
                    }
                    ServiceOperation::RestartCore => {
                        feat::restart_core().await?;
                        t!("settings.feedback.notifications.clash.restartSuccess")
                    }
                };
                if enable_tun {
                    anyhow::ensure!(
                        RUN_STATE.state().tun_capable(),
                        "{}",
                        t!("settings.sections.proxyControl.messages.installedCoreNotOnService")
                    );
                    feat::patch_verge_config(IVerge {
                        enable_tun_mode: Some(true),
                        ..Default::default()
                    })
                    .await?;
                }
                Ok(message)
            },
            move |view, result, cx| {
                view.service_busy = None;
                if view.section == Section::EnableTun {
                    view.section = Section::Service;
                }
                view.service_result = Some(match result {
                    Ok(message) => {
                        kit::notice(message.clone());
                        Ok(message)
                    }
                    Err(err) => {
                        let text: SharedString = format!("{}: {err:#}", service_failure_title(op)).into();
                        kit::error(text.clone());
                        Err(text)
                    }
                });
                view.refresh(cx);
            },
        );
        cx.notify();
    }

    // ---- core ----

    fn refresh_cores(&self, cx: &mut Context<Self>) {
        self.cores_job.start(
            cx,
            async { Ok(feat::core_statuses().await) },
            |view, result, _| match result {
                Ok(statuses) => view.cores = statuses,
                Err(err) => view.core_failed(format!("{err:#}").into()),
            },
        );
    }

    fn checking_cores(&self) -> bool {
        self.checks.values().any(|check| matches!(check, CoreCheck::Checking))
    }

    fn check_cores(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.core_result = None;
        self.checks.clear();
        for core in model::installed_cores(&self.cores) {
            self.checks.insert(core, CoreCheck::Checking);
            kit::run(cx, feat::latest_core_version(core), move |view, result, _| {
                view.checks.insert(
                    core,
                    match result {
                        Ok(latest) => CoreCheck::Found(latest),
                        Err(err) => CoreCheck::Failed(format!("{err:#}")),
                    },
                );
            });
        }
        cx.notify();
    }

    fn select_core(&mut self, core: ClashCore, cx: &mut Context<Self>) {
        if core == self.config.selected_core || self.busy() {
            return;
        }
        self.changing_core = Some(core);
        self.core_result = None;
        kit::run(
            cx,
            async move { feat::is_core_installed(core) },
            move |view, result, cx| match result {
                Ok(true) => view.switch_core(core, cx),
                Ok(false) => {
                    view.changing_core = None;
                    view.checks.remove(&core);
                    if let Some(status) = view.cores.iter_mut().find(|status| status.core == core) {
                        status.installed = false;
                        status.version = None;
                    }
                    if core.is_bundled() {
                        view.core_failed(t!("settings.modals.clashCore.bundledMissing"));
                    } else {
                        view.request(PendingConfirmation::DownloadCore(core), cx);
                    }
                }
                Err(err) => {
                    view.changing_core = None;
                    view.core_failed(format!("{err:#}").into());
                }
            },
        );
        cx.notify();
    }

    fn switch_core(&mut self, core: ClashCore, cx: &Context<Self>) {
        self.show_core_result();
        self.changing_core = Some(core);
        self.core_result = None;
        self.version_job.cancel();
        kit::run(cx, feat::change_clash_core(core), move |view, result, cx| {
            view.changing_core = None;
            view.show_core_result();
            // The backend emits its own notice. Keep the full validation error in the dialog.
            view.core_result = Some(match result {
                Ok(()) => {
                    view.set_selected_core(core);
                    Ok(t!("settings.feedback.notifications.clash.changeSuccess"))
                }
                Err(err) if CoreManager::core_was_changed(&err) => {
                    view.set_selected_core(core);
                    Err(format!("{err:#}").into())
                }
                Err(err) => Err(format!(
                    "{} · {}\n{err:#}",
                    core.display_name(),
                    t!("settings.feedback.notifications.clash.changeFailed")
                )
                .into()),
            });
            view.refresh(cx);
            view.refresh_cores(cx);
        });
    }

    fn start_transfer(&mut self, core: ClashCore, kind: TransferKind, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.show_core_result();
        self.transfer = Some(CoreTransfer {
            core,
            kind,
            progress: DownloadProgress::default(),
            cancelling: false,
        });
        self.core_result = None;
        stream::run_download_stream(
            cx,
            move |events| async move {
                let progress = |event| {
                    let _ = events.send(event);
                };
                match kind {
                    TransferKind::Download => feat::download_core(core, progress).await,
                    TransferKind::Update => feat::upgrade_core(core, false, progress)
                        .await
                        .map(|report| report.upgraded),
                }
            },
            |view, event, _| {
                if let Some(transfer) = view.transfer.as_mut() {
                    transfer.progress.apply(&event);
                }
            },
            move |view, result, cx| {
                let Some(transfer) = view.transfer.take() else { return };
                match result {
                    Ok(true) if kind == TransferKind::Download && !transfer.cancelling => {
                        if let Some(status) = view.cores.iter_mut().find(|status| status.core == core) {
                            status.installed = true;
                        }
                        view.switch_core(core, cx);
                        return;
                    }
                    Ok(upgraded) if kind == TransferKind::Update => {
                        view.checks.remove(&core);
                        let message = if upgraded {
                            t!("settings.feedback.notifications.clash.versionUpdated")
                        } else {
                            t!("settings.feedback.notifications.clash.alreadyLatestVersion")
                        };
                        view.core_result = Some(Ok(format!("{} · {message}", core.display_name()).into()));
                    }
                    Ok(_) => {}
                    Err(err) => view.core_failed(format!("{}\n{err:#}", core.display_name()).into()),
                }
                if kind == TransferKind::Update && core == view.config.selected_core {
                    view.version_job.cancel();
                    view.core_version = None;
                    view.refresh(cx);
                }
                view.refresh_cores(cx);
            },
        );
        cx.notify();
    }

    fn cancel_core_download(&mut self, cx: &mut Context<Self>) {
        if let Some(transfer) = self
            .transfer
            .as_mut()
            .filter(|t| t.kind == TransferKind::Download && !t.cancelling)
        {
            transfer.cancelling = true;
            feat::cancel_core_download();
            cx.notify();
        }
    }

    fn restart_core(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.core_result = None;
        self.core_restart_job
            .start(cx, async { Ok(feat::restart_core().await?) }, |view, result, cx| {
                match result {
                    Ok(()) => view.core_result = Some(Ok(t!("settings.feedback.notifications.clash.restartSuccess"))),
                    Err(err) => view
                        .core_failed(format!("{}: {err:#}", t!("settings.feedback.errors.clash.restartFailed")).into()),
                }
                view.refresh(cx);
            });
    }

    fn core_failed(&mut self, text: SharedString) {
        kit::error(text.clone());
        self.core_result = Some(Err(text));
        self.show_core_result();
    }

    fn show_core_result(&self) {
        if self.section == Section::Core {
            self.scroll.set_offset(Default::default());
        }
    }

    // ---- app updates ----

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if !SilentUpdater::available() {
            cx.open_url(model::GITHUB_RELEASES_URL);
            return;
        }
        if self.app_update.is_busy() {
            return;
        }
        self.update_gen = self.update_gen.wrapping_add(1);
        let generation = self.update_gen;
        self.app_update = AppUpdateStatus::Checking;
        kit::run(
            cx,
            async { SilentUpdater::global().check_update().await },
            move |view, result, cx| {
                if generation != view.update_gen {
                    return;
                }
                view.app_update = match result {
                    Ok(Some(version)) => {
                        cx.emit(UpdateAvailable);
                        AppUpdateStatus::Available { version }
                    }
                    Ok(None) => {
                        kit::notice(t!("settings.components.verge.advanced.notifications.latestVersion"));
                        AppUpdateStatus::UpToDate
                    }
                    Err(err) => {
                        let message = format!("{err:#}");
                        kit::error(&message);
                        AppUpdateStatus::Error(message)
                    }
                };
            },
        );
        cx.notify();
    }

    /// Shows a version the background check already found and downloaded.
    pub(super) fn offer_update(&mut self, version: String, cx: &mut Context<Self>) {
        if self.app_update.is_downloading() {
            return;
        }
        self.update_gen = self.update_gen.wrapping_add(1);
        self.app_update = AppUpdateStatus::Available { version };
        cx.notify();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let AppUpdateStatus::Available { version } = self.app_update.clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        self.update_gen = self.update_gen.wrapping_add(1);
        let generation = self.update_gen;
        self.update_cancelling = false;
        self.app_update = AppUpdateStatus::Downloading {
            version: version.clone(),
            progress: DownloadProgress::default(),
        };
        let requested = version.clone();
        stream::run_download_stream(
            cx,
            move |events| async move {
                SilentUpdater::global()
                    .install_update(&requested, |event| {
                        let _ = events.send(event);
                    })
                    .await
            },
            move |view, event, _| {
                if generation != view.update_gen {
                    return;
                }
                if let AppUpdateStatus::Downloading { progress, .. } = &mut view.app_update {
                    progress.apply(&event);
                }
            },
            move |view, result, cx| {
                if generation != view.update_gen {
                    return;
                }
                view.update_cancelling = false;
                match result {
                    Ok(InstallUpdateOutcome::Installed) => {
                        view.app_update = AppUpdateStatus::Available { version };
                        #[cfg(not(windows))]
                        view.app_lifecycle(true, cx);
                    }
                    Ok(InstallUpdateOutcome::Cancelled) => view.app_update = AppUpdateStatus::Available { version },
                    // The offer changed under us; it must be confirmed again before installing.
                    Ok(InstallUpdateOutcome::UpdateChanged) => {
                        view.app_update = AppUpdateStatus::Idle;
                        view.check_update(cx);
                    }
                    Err(err) => {
                        let text = format!("{err:#}");
                        kit::error(&text);
                        view.app_update = AppUpdateStatus::Error(text);
                    }
                }
            },
        );
        cx.notify();
    }

    fn cancel_update(&mut self, cx: &mut Context<Self>) {
        if self.app_update.is_downloading() && !self.app_update.is_installing() && !self.update_cancelling {
            self.update_cancelling = true;
            SilentUpdater::global().cancel_download();
            cx.notify();
        }
    }

    fn set_auto_update(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.auto_update_job.busy() {
            return;
        }
        let previous = self.config.auto_check_update;
        self.config.auto_check_update = enabled;
        self.auto_update_job.start(
            cx,
            async move {
                feat::patch_verge_config(IVerge {
                    auto_check_update: Some(enabled),
                    ..Default::default()
                })
                .await?;
                Ok(())
            },
            move |view, result, _| {
                if let Err(err) = result {
                    view.config.auto_check_update = previous;
                    kit::error(format!("{err:#}"));
                }
            },
        );
    }

    // ---- misc ----

    fn app_lifecycle(&self, restart: bool, cx: &mut Context<Self>) {
        if desktop::is_preview() {
            desktop::exit(restart);
            return;
        }
        if self.lifecycle_job.busy() {
            return;
        }
        self.lifecycle_job.start(
            cx,
            async move {
                if restart {
                    feat::restart_app().await;
                } else {
                    feat::quit().await;
                }
                Ok(())
            },
            |_view, result, _| {
                if let Err(err) = result {
                    kit::error(format!("{err:#}"));
                }
            },
        );
    }

    fn open_dir(&self, kind: DirectoryKind, cx: &Context<Self>) {
        kit::run(
            cx,
            async move {
                match kind {
                    DirectoryKind::AppConf => feat::open_app_dir(),
                    DirectoryKind::Core => feat::open_core_dir().await,
                    DirectoryKind::Logs => feat::open_logs_dir(),
                }
            },
            |_, result, _| {
                if let Err(err) = result {
                    kit::error(format!("{err:#}"));
                }
            },
        );
    }

    fn open_url(&self, url: String, cx: &Context<Self>) {
        kit::run(
            cx,
            async move {
                tokio::task::spawn_blocking(move || open::that(url)).await??;
                Ok(())
            },
            |_, result, _| {
                if let Err(err) = result {
                    kit::error(format!("{err:#}"));
                }
            },
        );
    }

    fn copy(&self, text: String, done: SharedString, cx: &Context<Self>) {
        kit::run(cx, desktop::copy_text(text), move |_, result, _| match result {
            Ok(()) => kit::notice(done),
            Err(err) => kit::error(format!("{err:#}")),
        });
    }

    fn open_uwp(&self, cx: &mut Context<Self>) {
        if self.uwp_job.busy() {
            return;
        }
        self.uwp_job
            .start(cx, async { crate::core::win_uwp::invoke_uwptools() }, |_, result, _| {
                if let Err(err) = result {
                    kit::error(format!("{err:#}"));
                }
            });
    }
}

fn service_failure_title(op: ServiceOperation) -> SharedString {
    match op {
        ServiceOperation::Install => t!("settings.feedback.errors.clashService.installFailed"),
        ServiceOperation::Reinstall => t!("settings.feedback.errors.clashService.reinstallFailed"),
        ServiceOperation::Repair => t!("settings.feedback.errors.clashService.repairFailed"),
        ServiceOperation::Uninstall => t!("settings.feedback.errors.clashService.uninstallFailed"),
        ServiceOperation::ContinueWithSidecar => t!("settings.feedback.errors.clashService.sidecarFailed"),
        ServiceOperation::RestartCore => t!("settings.feedback.errors.clash.restartFailed"),
    }
}

fn service_label(op: ServiceOperation) -> SharedString {
    match op {
        ServiceOperation::Install => t!("settings.sections.proxyControl.actions.installService"),
        ServiceOperation::Reinstall => t!("layout.components.serviceMigration.reinstall"),
        ServiceOperation::Repair => t!("layout.components.serviceMigration.repair"),
        ServiceOperation::Uninstall => t!("settings.sections.proxyControl.actions.uninstallService"),
        ServiceOperation::ContinueWithSidecar => t!("layout.components.serviceMigration.continueSidecar"),
        ServiceOperation::RestartCore => t!("settings.sections.proxyControl.actions.switchToServiceMode"),
    }
}

fn service_busy_label(op: ServiceOperation) -> SharedString {
    match op {
        ServiceOperation::Install | ServiceOperation::Reinstall | ServiceOperation::Repair => {
            t!("settings.statuses.clashService.installing")
        }
        ServiceOperation::Uninstall => t!("settings.statuses.clashService.uninstalling"),
        ServiceOperation::ContinueWithSidecar | ServiceOperation::RestartCore => {
            t!("settings.statuses.clash.restarting")
        }
    }
}

fn mode_label(state: &RunState) -> SharedString {
    match (state.mode, state.is_admin) {
        (RunningMode::Service, true) => t!("home.components.systemInfo.badges.adminServiceMode"),
        (RunningMode::Service, false) => t!("home.components.systemInfo.badges.serviceMode"),
        (RunningMode::Sidecar, true) => t!("home.components.systemInfo.badges.adminMode"),
        (RunningMode::Sidecar, false) => t!("home.components.systemInfo.badges.sidecarMode"),
        (RunningMode::NotRunning, _) => t!("home.components.systemInfo.badges.notRunning"),
    }
}

async fn load() -> anyhow::Result<Loaded> {
    let verge = Config::verge().await.data_arc();
    let config = CoreConfigSnapshot::from_verge(&verge);
    let diagnostics = tokio::task::spawn_blocking(|| {
        let diagnostic_text = crate::core::sysinfo::diagnostic_info();
        RuntimeDiagnosticsSnapshot {
            fields: parse_diagnostic_lines(&diagnostic_text),
            diagnostic_text,
            app_dir: crate::utils::dirs::app_home_dir()
                .map_or_else(|err| err.to_string(), |dir| dir.to_string_lossy().into_owned()),
            uptime_label: format_uptime(crate::core::sysinfo::get_app_uptime()),
            is_admin: crate::core::sysinfo::is_admin(),
        }
    })
    .await?;
    Ok(Loaded {
        state: RUN_STATE.state(),
        config,
        diagnostics,
    })
}

// ---- rendering ----

fn result_line(result: &Option<Result<SharedString, SharedString>>, cx: &Context<CoreSettings>) -> Option<Div> {
    let (tone, text) = match result.as_ref()? {
        Ok(text) => (Tone::Success, text.clone()),
        Err(text) => (Tone::Error, text.clone()),
    };
    Some(kit::banner(tone, None, text, None, cx))
}

fn badge(text: impl Into<SharedString>, color: gpui::Hsla) -> Div {
    kit::row()
        .h(px(22.))
        .px_2()
        .rounded(px(style::RADIUS_PILL))
        .bg(color.opacity(0.12))
        .text_color(color)
        .text_size(px(style::TEXT_SM))
        .child(
            div()
                .size(px(style::RADIUS_SM))
                .rounded(px(style::RADIUS_PILL))
                .bg(color),
        )
        .child(text.into())
}

fn progress_block(id: &'static str, progress: DownloadProgress, cx: &Context<CoreSettings>) -> Div {
    let label = progress.summary_label();
    if progress.is_determinate() {
        kit::column()
            .gap_1()
            .child(Progress::new(id).value(progress.percent()))
            .child(kit::muted(label, cx))
    } else {
        div().child(
            kit::row()
                .id(id)
                .role(gpui::Role::ProgressIndicator)
                .aria_label(label.clone())
                .child(kit::spinner(cx.theme().primary).size_3p5())
                .child(kit::muted(label, cx)),
        )
    }
}

impl CoreSettings {
    fn service_card(&self, cx: &Context<Self>) -> Div {
        let mut card = kit::card(cx).child(kit::heading(t!("home.components.systemInfo.fields.runningMode")));
        let Some(state) = self.state.as_ref() else {
            return card.child(kit::muted(
                self.load_error.clone().map_or_else(
                    || t!("layout.components.serviceMigration.checkingMessage"),
                    SharedString::from,
                ),
                cx,
            ));
        };
        let theme = cx.theme();
        let (health, color, detail) = match &state.health {
            ServiceHealth::Unknown => (
                "Checking",
                theme.muted_foreground,
                Some(t!("layout.components.serviceMigration.checkingMessage")),
            ),
            ServiceHealth::Ready => ("Installed", theme.success, None),
            ServiceHealth::NotInstalled => ("Not installed", theme.muted_foreground, None),
            ServiceHealth::VersionMismatch => (
                "Version mismatch",
                theme.warning,
                Some(t!("layout.components.serviceMigration.message")),
            ),
            ServiceHealth::Unavailable(reason) => ("Unavailable", theme.danger, Some(reason.clone().into())),
        };
        let mode_color = match state.mode {
            RunningMode::Service => theme.success,
            RunningMode::Sidecar => theme.primary,
            RunningMode::NotRunning => theme.danger,
        };
        card = card
            .child(
                kit::row()
                    .flex_wrap()
                    .child(badge(format!("Service: {health}"), color))
                    .child(badge(mode_label(state), mode_color))
                    .when(state.sidecar_allowed && state.mode != RunningMode::Service, |d| {
                        d.child(badge(
                            t!("layout.components.serviceMigration.continueSidecar"),
                            theme.warning,
                        ))
                    }),
            )
            .when_some(detail, |d, detail| d.child(kit::muted(detail, cx)));

        let busy = self.busy();
        let mut actions = kit::row().flex_wrap();
        if let Some(op) = self.service_busy {
            actions = actions.child(kit::loading_button(kit::button("service-busy", service_busy_label(op))));
        } else if let Some(op) = primary_service_action(state) {
            actions = actions.child(
                kit::button("service-primary", service_label(op))
                    .primary()
                    .disabled(busy)
                    .on_click(cx.listener(move |view, _, _, cx| view.service_requested(op, cx))),
            );
        }
        if self.service_busy.is_none() {
            if can_continue_with_sidecar(state) {
                actions = actions.child(
                    kit::button("service-sidecar", service_label(ServiceOperation::ContinueWithSidecar))
                        .disabled(busy)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.service_requested(ServiceOperation::ContinueWithSidecar, cx)
                        })),
                );
            }
            if matches!(state.health, ServiceHealth::Ready) && primary_service_action(state).is_none() {
                actions = actions.child(
                    kit::button("service-repair", service_label(ServiceOperation::Repair))
                        .disabled(busy || state.op_in_flight)
                        .on_click(cx.listener(|view, _, _, cx| view.service_requested(ServiceOperation::Repair, cx))),
                );
            }
            if can_uninstall_service(state) {
                actions = actions.child(
                    kit::button("service-remove", service_label(ServiceOperation::Uninstall))
                        .danger()
                        .disabled(busy)
                        .on_click(
                            cx.listener(|view, _, _, cx| view.service_requested(ServiceOperation::Uninstall, cx)),
                        ),
                );
            }
        }
        if state.op_in_flight && self.service_busy.is_none() {
            actions = actions.child(kit::muted(t!("layout.components.serviceMigration.checkingMessage"), cx));
        }
        card.child(actions)
            .when_some(result_line(&self.service_result, cx), |d, line| d.child(line))
    }

    fn update_card(&self, cx: &Context<Self>) -> Div {
        if !SilentUpdater::available() {
            return kit::card(cx)
                .child(kit::heading(format!("Clash Phoenix · v{VERSION}")))
                .child(kit::muted(t!("settings.modals.update.manual"), cx))
                .child(
                    kit::button("project-releases", t!("settings.modals.update.actions.goToRelease"))
                        .primary()
                        .on_click(|_, _, cx| cx.open_url(model::GITHUB_RELEASES_URL)),
                );
        }
        let status = match &self.app_update {
            AppUpdateStatus::Idle => None,
            AppUpdateStatus::Checking => Some(Ok(SharedString::from("Checking for updates…"))),
            AppUpdateStatus::UpToDate => Some(Ok(t!("settings.components.verge.advanced.notifications.latestVersion"))),
            AppUpdateStatus::Available { version } => Some(Ok(format::template(
                &t!("settings.modals.update.title"),
                &[("{{version}}", version)],
            )
            .into())),
            AppUpdateStatus::Downloading { .. } => None,
            AppUpdateStatus::Error(err) => Some(Err(err.clone().into())),
        };
        let mut actions = kit::row().flex_wrap().child(
            kit::button(
                "update-check",
                t!("settings.components.verge.advanced.fields.checkUpdates"),
            )
            .disabled(self.app_update.is_busy())
            .when(
                matches!(self.app_update, AppUpdateStatus::Checking),
                kit::loading_button,
            )
            .on_click(cx.listener(|view, _, _, cx| view.check_update(cx))),
        );
        if let AppUpdateStatus::Available { version } = &self.app_update {
            let url = release_tag_url(version);
            actions = actions
                .child(
                    kit::button("update-install", t!("settings.modals.update.actions.update"))
                        .primary()
                        .disabled(self.busy())
                        .on_click(cx.listener(|view, _, _, cx| view.install_update(cx))),
                )
                .child(
                    kit::button("update-release", t!("settings.modals.update.actions.goToRelease"))
                        .ghost()
                        .on_click(cx.listener(move |view, _, _, cx| view.open_url(url.clone(), cx))),
                );
        }
        let auto_checked = self.config.auto_check_update;
        let auto_view = cx.entity().downgrade();
        let mut card = kit::card(cx)
            .child(kit::heading(t!(
                "settings.components.verge.advanced.fields.checkUpdates"
            )))
            .child(
                kit::setting_row(
                    t!("settings.modals.misc.fields.autoCheckUpdate"),
                    Some(
                        format!(
                            "{}: v{VERSION}",
                            t!("settings.components.verge.advanced.fields.vergeVersion")
                        )
                        .into(),
                    ),
                    self.auto_update_job.busy(),
                    move |disabled| {
                        Switch::new("auto-check-update")
                            .small()
                            .checked(auto_checked)
                            .disabled(disabled)
                            .on_change(move |checked: &bool, _, cx| {
                                let _ = auto_view.update(cx, |view, cx| view.set_auto_update(*checked, cx));
                            })
                    },
                    cx,
                )
                .border_b_1()
                .border_color(cx.theme().border),
            )
            .child(actions);
        if let AppUpdateStatus::Downloading { version, progress } = &self.app_update {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(style::RADIUS_MD))
                    .bg(cx.theme().muted)
                    .child(format!("v{version}"))
                    .child(progress_block("update-progress", *progress, cx))
                    .when(!progress.installing, |d| {
                        d.child(
                            kit::row().justify_end().child(
                                kit::button("update-cancel", t!("shared.actions.cancel"))
                                    .when(self.update_cancelling, kit::loading_button)
                                    .on_click(cx.listener(|view, _, _, cx| view.cancel_update(cx))),
                            ),
                        )
                    }),
            );
        }
        card.when_some(result_line(&status, cx), |d, line| d.child(line))
    }

    fn graphics_card(&self, window: &Window, cx: &Context<Self>) -> Div {
        let mut card = kit::card(cx).child(info_row(
            t!("settings.components.verge.advanced.fields.renderer"),
            renderer_name().into(),
            cx,
        ));
        if let Some(gpu) = window.gpu_specs() {
            card = card.child(info_row("GPU".into(), gpu.device_name, cx));
            let driver = [gpu.driver_name, gpu.driver_info]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if !driver.is_empty() {
                card = card.child(info_row(
                    t!("settings.components.verge.advanced.fields.driver"),
                    driver,
                    cx,
                ));
            }
            if gpu.is_software_emulated {
                card = card.child(
                    div()
                        .text_color(cx.theme().warning)
                        .child(t!("settings.components.verge.advanced.fields.softwareRendering")),
                );
            }
        }
        let actions = kit::row()
            .justify_end()
            .child(
                kit::button("copy-graphics", t!("shared.actions.copy")).on_click(cx.listener(|view, _, window, cx| {
                    view.copy(
                        graphics_info(window),
                        t!("shared.feedback.notifications.common.copySuccess"),
                        cx,
                    )
                })),
            );
        #[cfg(debug_assertions)]
        let actions = actions.child(
            kit::button("gpui-inspector", "GPUI Inspector")
                .ghost()
                .on_click(cx.listener(|_, _, window, cx| window.toggle_inspector(cx))),
        );
        card.child(info_row(
            t!("settings.components.verge.advanced.fields.displayScale"),
            format!("{:.0}%", window.scale_factor() * 100.),
            cx,
        ))
        .child(actions)
    }

    fn runtime_card(&self, cx: &Context<Self>) -> Div {
        let diagnostics = &self.diagnostics;
        let admin = if diagnostics.is_admin { "Yes" } else { "No" };
        let mut card = kit::card(cx)
            .child(
                kit::row()
                    .justify_between()
                    .child(kit::heading(t!("home.components.systemInfo.title")))
                    .child(
                        kit::row()
                            .child(
                                kit::button(
                                    "diag-toggle",
                                    if self.show_diagnostics {
                                        t!("shared.actions.hideDetails")
                                    } else {
                                        t!("shared.actions.showDetails")
                                    },
                                )
                                .ghost()
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.show_diagnostics ^= true;
                                    cx.notify();
                                })),
                            )
                            .child(
                                kit::button(
                                    "diag-copy",
                                    t!("settings.components.verge.advanced.fields.exportDiagnostics"),
                                )
                                .disabled(diagnostics.diagnostic_text.is_empty())
                                .on_click(cx.listener(|view, _, window, cx| {
                                    let text =
                                        format!("{}\n{}", view.diagnostics.diagnostic_text, graphics_info(window));
                                    view.copy(text, t!("shared.feedback.notifications.common.copySuccess"), cx);
                                })),
                            ),
                    ),
            )
            .child(info_row(
                t!("home.components.clashInfo.fields.uptime"),
                diagnostics.uptime_label.clone(),
                cx,
            ))
            .child(info_row("Administrator".into(), admin.into(), cx))
            .child(info_row("App directory".into(), diagnostics.app_dir.clone(), cx));
        if self.show_diagnostics {
            card = card.children(
                diagnostics
                    .fields
                    .iter()
                    .map(|(key, value)| info_row(key.clone().into(), value.clone(), cx)),
            );
        }
        card
    }

    fn management_actions(&self, cx: &Context<Self>) -> Div {
        kit::row()
            .justify_end()
            .child(
                kit::button("link-issues", "Report an issue")
                    .ghost()
                    .on_click(cx.listener(|view, _, _, cx| view.open_url(GITHUB_ISSUES_URL.to_owned(), cx))),
            )
            .child(
                kit::button("app-restart", "Restart app")
                    .disabled(self.lifecycle_job.busy() || self.busy())
                    .on_click(cx.listener(|view, _, _, cx| view.request(PendingConfirmation::RestartApp, cx))),
            )
    }

    fn confirmation(&self, pending: PendingConfirmation, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (title, message, danger) = match pending {
            PendingConfirmation::Service(op) => {
                let message = match op {
                    ServiceOperation::Uninstall => SharedString::from(
                        "The core will continue in user mode (Sidecar). TUN mode requires the service or administrator privileges.",
                    ),
                    ServiceOperation::ContinueWithSidecar => {
                        t!("layout.components.serviceMigration.unavailableMessage")
                    }
                    _ => {
                        SharedString::from("This changes the system service and may ask for administrator permission.")
                    }
                };
                (service_label(op), message, op.is_destructive())
            }
            PendingConfirmation::DownloadCore(core) => (
                t!("settings.modals.clashCore.download.title"),
                format::template(
                    &t!("settings.modals.clashCore.download.message"),
                    &[("{{name}}", core.display_name())],
                )
                .into(),
                false,
            ),
            PendingConfirmation::RestartApp => (
                SharedString::from("Restart app"),
                SharedString::from("Clash Phoenix will close and start again."),
                false,
            ),
        };
        let ok_label = match pending {
            PendingConfirmation::DownloadCore(_) => t!("settings.modals.clashCore.download.confirm"),
            _ => t!("shared.actions.confirm"),
        };
        let view = cx.entity().downgrade();
        kit::confirm_dialog(
            Modal {
                id: "core-confirm",
                focus: &self.confirm_focus,
                title,
                width: 420.,
                busy: self.lifecycle_job.busy(),
            },
            div().child(message),
            ok_label,
            danger,
            move |command, _window, cx| {
                let _ = view.update(cx, |view, cx| match command {
                    ModalAction::Cancel => view.cancel_confirmation(cx),
                    ModalAction::Confirm => view.confirm(cx),
                });
            },
            window,
            cx,
        )
    }
}

fn info_row(label: SharedString, value: String, cx: &Context<CoreSettings>) -> Div {
    kit::row()
        .justify_between()
        .gap_4()
        .text_size(px(style::TEXT_SM))
        .child(
            div()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().min_w_0().truncate().child(value))
}

const fn renderer_name() -> &'static str {
    if cfg!(windows) {
        "GPUI · Direct3D 11"
    } else if cfg!(target_os = "macos") {
        "GPUI · Metal"
    } else {
        "GPUI · wgpu (Vulkan / OpenGL)"
    }
}

fn graphics_info(window: &Window) -> String {
    let mut info = format!(
        "Renderer: {}\nScale: {:.0}%",
        renderer_name(),
        window.scale_factor() * 100.
    );
    if let Some(gpu) = window.gpu_specs() {
        info.push_str(&format!(
            "\nGPU: {}\nDriver: {} {}\nSoftware: {}",
            gpu.device_name, gpu.driver_name, gpu.driver_info, gpu.is_software_emulated
        ));
    }
    info
}

impl Render for CoreSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = match self.section {
            Section::Core => kit::column()
                .child(self.core_card(window, cx))
                .child(self.service_card(cx))
                .child(self.runtime_card(cx))
                .child(self.management_actions(cx)),
            Section::Graphics => self.graphics_card(window, cx),
            Section::Update => self.update_card(cx),
            Section::Service | Section::Uninstall => self.service_card(cx),
            Section::EnableTun => kit::column()
                .child(div().child(t!("layout.components.sysproxyPrivilege.tunMessage")))
                .child(self.service_card(cx)),
        };
        let content = div()
            .id(("core-settings-scroll", self.section as usize))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                kit::column()
                    .pl(px(4.))
                    .pr(px(14.))
                    .when_some(self.load_error.clone().filter(|_| self.state.is_some()), |d, err| {
                        d.child(kit::banner(Tone::Error, None, err, None, cx))
                    })
                    .child(section),
            );
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .text_size(px(style::TEXT_MD))
            .text_color(cx.theme().foreground)
            .child(kit::scroll_frame(content, &self.scroll).size_full())
            .when_some(self.pending, |d, pending| {
                d.child(self.confirmation(pending, window, cx))
            })
    }
}
