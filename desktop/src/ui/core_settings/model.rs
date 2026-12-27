use std::time::Duration;

use crate::{
    config::{ClashCore, IVerge},
    core::{
        manager::RunningMode,
        runstate::{PendingAction, RunState, ServiceHealth},
        updater::DownloadEvent,
    },
    feat::{self, CoreStatus},
    ui::{format, locale::t},
};

pub(super) const GITHUB_REPO_URL: &str = "https://github.com/luminebitten/clash-phoenix";
pub(super) const GITHUB_RELEASES_URL: &str = "https://github.com/luminebitten/clash-phoenix/releases";
pub(super) const GITHUB_ISSUES_URL: &str = "https://github.com/luminebitten/clash-phoenix/issues";
pub(super) const DOCS_URL: &str = "https://github.com/luminebitten/clash-phoenix#readme";

pub(super) fn installed_cores(statuses: &[CoreStatus]) -> impl Iterator<Item = ClashCore> + '_ {
    statuses
        .iter()
        .filter(|status| status.installed)
        .map(|status| status.core)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CoreCheck {
    Checking,
    Found(String),
    Failed(String),
}

impl CoreCheck {
    pub(super) fn update_for(&self, status: &CoreStatus, running_version: Option<&str>) -> Option<&str> {
        let Self::Found(latest) = self else {
            return None;
        };
        // Upgrade replaces the file and compares its -v output. The controller can report a different build.
        let version = status.version.as_deref().or(running_version);
        (status.installed && !version.is_some_and(|v| feat::is_latest_core(status.core, v, latest)))
            .then_some(latest.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CoreConfigSnapshot {
    pub(super) selected_core: ClashCore,
    pub(super) auto_check_update: bool,
}

impl Default for CoreConfigSnapshot {
    fn default() -> Self {
        Self {
            selected_core: ClashCore::BUNDLED,
            auto_check_update: true,
        }
    }
}

impl CoreConfigSnapshot {
    pub(super) fn from_verge(verge: &IVerge) -> Self {
        Self {
            selected_core: verge.get_valid_clash_core(),
            auto_check_update: verge.auto_check_update.unwrap_or(true),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DownloadProgress {
    pub(super) downloaded: u64,
    pub(super) total: u64,
    pub(super) finished: bool,
    pub(super) installing: bool,
}

impl DownloadProgress {
    pub(super) const fn apply(&mut self, event: &DownloadEvent) {
        match event {
            DownloadEvent::Started { content_length } => {
                self.downloaded = 0;
                self.total = match *content_length {
                    Some(length) => length,
                    None => 0,
                };
                self.finished = false;
                self.installing = false;
            }
            DownloadEvent::Progress { chunk_length } => {
                self.downloaded = self.downloaded.saturating_add(*chunk_length as u64);
            }
            DownloadEvent::Finished => {
                self.finished = true;
                if self.total == 0 {
                    self.total = self.downloaded;
                }
            }
            DownloadEvent::Installing => {
                self.installing = true;
            }
        }
    }

    pub(super) const fn is_determinate(self) -> bool {
        self.total > 0 && !self.installing
    }

    pub(super) fn percent(self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        let ratio = (self.downloaded as f64 / self.total as f64) * 100.0;
        (ratio as f32).clamp(0.0, 100.0)
    }

    pub(super) fn summary_label(self) -> String {
        if self.installing {
            return t!("settings.modals.update.installing").to_string();
        }
        if self.total > 0 {
            format!(
                "{} / {} ({:.0}%)",
                format::file_size(self.downloaded),
                format::file_size(self.total),
                self.percent()
            )
        } else if self.downloaded > 0 {
            format!(
                "{} · {}",
                t!("shared.labels.downloaded"),
                format::file_size(self.downloaded)
            )
        } else {
            t!("settings.modals.update.connecting").to_string()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum AppUpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
    },
    Downloading {
        version: String,
        progress: DownloadProgress,
    },
    Error(String),
}

impl AppUpdateStatus {
    pub(super) const fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. })
    }

    pub(super) const fn is_installing(&self) -> bool {
        matches!(self, Self::Downloading { progress, .. } if progress.installing)
    }

    pub(super) const fn is_downloading(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServiceOperation {
    Install,
    Reinstall,
    Repair,
    Uninstall,
    ContinueWithSidecar,
    RestartCore,
}

impl ServiceOperation {
    pub(super) const fn is_destructive(self) -> bool {
        matches!(self, Self::Uninstall)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingConfirmation {
    Service(ServiceOperation),
    DownloadCore(ClashCore),
    RestartApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectoryKind {
    AppConf,
    Core,
    Logs,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RuntimeDiagnosticsSnapshot {
    pub(super) diagnostic_text: String,
    pub(super) app_dir: String,
    pub(super) uptime_label: String,
    pub(super) is_admin: bool,
    pub(super) fields: Vec<(String, String)>,
}

/// Mirrors `RunStateStore::allow_sidecar_for_session` so UI affordances match backend policy.
pub(super) const fn can_continue_with_sidecar(state: &RunState) -> bool {
    if state.op_in_flight {
        return false;
    }
    match state.pending {
        Some(PendingAction::Install) => {
            matches!(state.mode, RunningMode::NotRunning | RunningMode::Sidecar)
        }
        Some(_) => false,
        None => {
            !state.sidecar_allowed
                && !matches!(state.mode, RunningMode::Service)
                && matches!(
                    state.health,
                    ServiceHealth::NotInstalled | ServiceHealth::VersionMismatch | ServiceHealth::Unavailable(_)
                )
        }
    }
}

pub(super) const fn can_uninstall_service(state: &RunState) -> bool {
    !state.op_in_flight
        && matches!(
            state.health,
            ServiceHealth::Ready | ServiceHealth::VersionMismatch | ServiceHealth::Unavailable(_)
        )
}

pub(super) const fn primary_service_action(state: &RunState) -> Option<ServiceOperation> {
    if state.op_in_flight {
        return None;
    }
    if let Some(pending) = state.pending {
        return Some(match pending {
            PendingAction::Install => ServiceOperation::Install,
            PendingAction::Reinstall => ServiceOperation::Reinstall,
            PendingAction::ForceReinstall => ServiceOperation::Repair,
            PendingAction::Uninstall => ServiceOperation::Uninstall,
        });
    }
    match &state.health {
        ServiceHealth::NotInstalled => Some(ServiceOperation::Install),
        ServiceHealth::VersionMismatch => Some(ServiceOperation::Reinstall),
        ServiceHealth::Unavailable(_) => Some(ServiceOperation::Repair),
        ServiceHealth::Ready if !matches!(state.mode, RunningMode::Service) => Some(ServiceOperation::RestartCore),
        ServiceHealth::Ready | ServiceHealth::Unknown => None,
    }
}

pub(super) fn parse_diagnostic_lines(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                return None;
            }
            Some((key.to_owned(), value.to_owned()))
        })
        .collect()
}

pub(super) fn format_uptime(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;

    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

pub(super) fn release_tag_url(version: &str) -> String {
    let clean = version.trim().trim_start_matches('v');
    format!("{GITHUB_RELEASES_URL}/tag/v{clean}")
}

#[cfg(test)]
mod tests {
    use super::{
        CoreCheck, CoreConfigSnapshot, DownloadProgress, ServiceOperation, can_continue_with_sidecar,
        can_uninstall_service, format_uptime, installed_cores, parse_diagnostic_lines, primary_service_action,
        release_tag_url,
    };
    use crate::core::{
        manager::RunningMode,
        runstate::{PendingAction, RunState, ServiceHealth},
        updater::DownloadEvent,
    };
    use crate::{
        config::{ClashCore, IVerge},
        feat::CoreStatus,
    };
    use std::time::Duration;

    fn run_state(health: ServiceHealth, mode: RunningMode) -> RunState {
        RunState {
            health,
            pending: None,
            sidecar_allowed: false,
            mode,
            is_admin: false,
            op_in_flight: false,
        }
    }

    #[test]
    fn download_progress_tracks_events_and_transitions() {
        let mut progress = DownloadProgress::default();
        assert!(!progress.is_determinate());

        progress.apply(&DownloadEvent::Started {
            content_length: Some(1_000),
        });
        assert!(progress.is_determinate());
        assert_eq!(progress.downloaded, 0);
        assert_eq!(progress.total, 1_000);

        progress.apply(&DownloadEvent::Progress { chunk_length: 250 });
        progress.apply(&DownloadEvent::Progress { chunk_length: 250 });
        assert_eq!(progress.downloaded, 500);
        assert!((progress.percent() - 50.0).abs() < 0.01);

        progress.apply(&DownloadEvent::Finished);
        assert!(progress.finished);

        progress.apply(&DownloadEvent::Installing);
        assert!(progress.installing);
        assert!(!progress.is_determinate());
    }

    #[test]
    fn service_affordances_follow_run_state_contract() {
        let absent = run_state(ServiceHealth::NotInstalled, RunningMode::NotRunning);
        assert!(can_continue_with_sidecar(&absent));
        assert!(!can_uninstall_service(&absent));
        assert_eq!(primary_service_action(&absent), Some(ServiceOperation::Install));

        let ready_sidecar = run_state(ServiceHealth::Ready, RunningMode::Sidecar);
        assert!(!can_continue_with_sidecar(&ready_sidecar));
        assert!(can_uninstall_service(&ready_sidecar));
        assert_eq!(
            primary_service_action(&ready_sidecar),
            Some(ServiceOperation::RestartCore)
        );

        let ready_service = run_state(ServiceHealth::Ready, RunningMode::Service);
        assert!(!can_continue_with_sidecar(&ready_service));
        assert!(can_uninstall_service(&ready_service));
        assert_eq!(primary_service_action(&ready_service), None);

        let mut mismatch = run_state(ServiceHealth::VersionMismatch, RunningMode::NotRunning);
        assert!(can_continue_with_sidecar(&mismatch));
        assert!(can_uninstall_service(&mismatch));
        assert_eq!(primary_service_action(&mismatch), Some(ServiceOperation::Reinstall));

        mismatch.sidecar_allowed = true;
        assert!(!can_continue_with_sidecar(&mismatch));

        let mut pending_install = run_state(ServiceHealth::NotInstalled, RunningMode::Sidecar);
        pending_install.pending = Some(PendingAction::Install);
        assert!(can_continue_with_sidecar(&pending_install));
        assert_eq!(
            primary_service_action(&pending_install),
            Some(ServiceOperation::Install)
        );

        let mut in_flight = run_state(ServiceHealth::Unavailable("boom".into()), RunningMode::NotRunning);
        in_flight.op_in_flight = true;
        assert!(!can_continue_with_sidecar(&in_flight));
        assert!(!can_uninstall_service(&in_flight));
        assert_eq!(primary_service_action(&in_flight), None);
    }

    #[test]
    fn core_settings_follow_the_configured_core_and_its_fallback() {
        let mut verge = IVerge::default();
        for core in ClashCore::ALL {
            verge.clash_core = Some(core.id().into());
            assert_eq!(CoreConfigSnapshot::from_verge(&verge).selected_core, core);
        }
        verge.clash_core = Some("unknown".into());
        assert_eq!(CoreConfigSnapshot::from_verge(&verge).selected_core, ClashCore::BUNDLED);
    }

    #[test]
    fn checks_include_installed_cores_even_when_the_version_probe_failed() {
        let statuses = [
            CoreStatus {
                core: ClashCore::Mihomo,
                installed: true,
                version: Some("v1.19.36".into()),
            },
            CoreStatus {
                core: ClashCore::ClashRs,
                installed: false,
                version: None,
            },
            CoreStatus {
                core: ClashCore::Meow,
                installed: true,
                version: None,
            },
        ];
        assert_eq!(
            installed_cores(&statuses).collect::<Vec<_>>(),
            [ClashCore::Mihomo, ClashCore::Meow]
        );
        let found = CoreCheck::Found("0.33.3".into());
        assert_eq!(found.update_for(&statuses[1], None), None);
        assert_eq!(found.update_for(&statuses[2], None), Some("0.33.3"));
    }

    #[test]
    fn only_a_different_build_offers_an_update() {
        let status = CoreStatus {
            core: ClashCore::MeowAlpha,
            installed: true,
            version: Some("0.33.3-alpha+d92890d".into()),
        };
        assert_eq!(CoreCheck::Checking.update_for(&status, None), None);
        assert_eq!(CoreCheck::Failed("offline".into()).update_for(&status, None), None);
        let current = CoreCheck::Found("alpha+d92890d".into());
        assert_eq!(current.update_for(&status, Some("0.33.3")), None);
        assert_eq!(
            CoreCheck::Found("alpha+badc0de".into()).update_for(&status, None),
            Some("alpha+badc0de")
        );
    }

    #[test]
    fn formatting_and_parsing_helpers_handle_expected_inputs() {
        assert_eq!(format_uptime(Duration::from_secs(42)), "42s");
        assert_eq!(format_uptime(Duration::from_secs(125)), "2m 5s");
        assert_eq!(format_uptime(Duration::from_secs(7_260)), "2h 1m");
        assert_eq!(format_uptime(Duration::from_secs(90_060)), "1d 1h 1m");

        assert_eq!(
            release_tag_url("v2.7.0"),
            "https://github.com/luminebitten/clash-phoenix/releases/tag/v2.7.0"
        );

        let parsed = parse_diagnostic_lines("System Name: Windows\nSystem Arch: x86_64\nmalformed\nEmpty:   \n");
        assert_eq!(
            parsed,
            vec![
                ("System Name".to_owned(), "Windows".to_owned()),
                ("System Arch".to_owned(), "x86_64".to_owned()),
            ]
        );
    }
}
