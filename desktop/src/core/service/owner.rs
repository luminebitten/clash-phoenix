//! Watches whether the Service still runs our core, and recovers the local state once it does not.

use super::{ACTIVE_SERVICE_SESSION, clear_active_service_session};
use crate::{
    core::{
        CoreManager,
        handle::Handle,
        manager::{CoreFailure, RunningMode},
        notify::NoticeStatus,
        owner_identity::current_owner_credentials,
        proxy_control,
        runstate::{
            OwnerRecoveryReason, OwnerSample, OwnerStep, OwnerWatch, RUN_STATE, RunStateEnv, RunStateStore,
            ServiceHealth,
        },
    },
    process::AsyncHandler,
};
use phoenix_logging::{Type, logging};
use phoenix_service::{OwnerSessionProof, ServiceStatusSnapshot};
use phoenix_task::watch_task;
use std::{
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

pub(super) static OWNER_MONITOR_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(super) async fn capture_generation_before<T>(
    generation: &AtomicU64,
    operation: impl AsyncFnOnce() -> T,
) -> (u64, T) {
    let captured = generation.load(Ordering::Acquire);
    (captured, operation().await)
}

fn session_matches_status(proof: &OwnerSessionProof, is_active: bool, active_generation: Option<u64>) -> bool {
    is_active && active_generation == Some(proof.generation)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OwnerRecoveryPolicy {
    reset_system_proxy: bool,
}

/// The macOS proxy is machine-wide and only the helper may write it, for the session it still
/// honours. Elsewhere a replacement session in the same account manages that account's proxy.
const fn owner_recovery_policy(
    reason: OwnerRecoveryReason,
    is_macos: bool,
    account_active: bool,
) -> OwnerRecoveryPolicy {
    OwnerRecoveryPolicy {
        reset_system_proxy: match reason {
            OwnerRecoveryReason::Displaced => !is_macos && !account_active,
            OwnerRecoveryReason::TransportFailure => !is_macos,
            OwnerRecoveryReason::SameOwnerFailure => true,
        },
    }
}

fn mark_service_unavailable_after_owner_loss<E: RunStateEnv>(store: &RunStateStore<E>, reason: OwnerRecoveryReason) {
    if matches!(reason, OwnerRecoveryReason::TransportFailure) {
        store.observe(ServiceHealth::Unavailable(
            "service control IPC unavailable after sustained transport failure".to_owned(),
        ));
    }
}

/// How often the owner monitor samples Service status.
const OWNER_MONITOR_INTERVAL: Duration = Duration::from_secs(5);
/// Mirrors `OwnerWatch`'s tolerance, for the log line only.
const SUSTAINED_OWNER_SAMPLES: u8 = 3;

static OWNER_MONITOR: LazyLock<watch::Sender<Option<u64>>> = LazyLock::new(|| {
    let (sender, receiver) = watch::channel(None);
    AsyncHandler::spawn(move || {
        watch_task::run(receiver, monitor_owner, |generation| {
            logging!(error, Type::Service, "owner monitor panicked (generation {generation})");
        })
    });
    sender
});

pub(super) fn start_owner_monitor() {
    OWNER_MONITOR.send_modify(|active| {
        *active = Some(OWNER_MONITOR_GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1));
    });
}

async fn monitor_owner(generation: u64, mut updates: watch::Receiver<Option<u64>>) {
    logging!(debug, Type::Service, "owner monitor started (generation {generation})");
    let mut watch = OwnerWatch::new();
    let mut core_restarts = None;
    loop {
        let (step, status) = tokio::select! {
            biased;
            _ = updates.changed() => return,
            result = async {
                tokio::time::sleep(OWNER_MONITOR_INTERVAL).await;
                if owner_monitor_generation() != generation
                    || !matches!(*CoreManager::global().get_running_mode(), RunningMode::Service)
                {
                    return None;
                }
                Some(probe_owner(generation, &mut watch, &mut core_restarts).await)
            } => match result {
                Some(observation) => observation,
                None => return,
            }
        };

        if let OwnerStep::Recover(reason) = step {
            recover_after_owner_loss(generation, reason, status.as_ref()).await;
            return;
        }
    }
}

async fn probe_owner(
    generation: u64,
    watch: &mut OwnerWatch,
    core_restarts: &mut Option<u32>,
) -> (OwnerStep, Option<ServiceStatusSnapshot>) {
    let (sample, status) = read_owner_sample().await;
    if let (OwnerSample::Status { .. }, Some(status)) = (sample, &status) {
        log_core_restarts(core_restarts, status);
    }
    let mut step = watch.observe(sample);
    if matches!(step, OwnerStep::VerifyTransport) {
        if watch.just_became_sustained() {
            logging!(
                warn,
                Type::Service,
                "service owner status unavailable for {SUSTAINED_OWNER_SAMPLES} samples (generation {generation}); \
                 preserving local proxy state while the core endpoint still answers"
            );
        }
        let owner_endpoint_available = Handle::mihomo().get_version().await.is_ok();
        step = watch.resolve_transport(owner_endpoint_available);
    }
    (step, status)
}

/// The Service logs its watchdog restarts where the app cannot read them.
fn log_core_restarts(seen: &mut Option<u32>, status: &ServiceStatusSnapshot) {
    if seen.is_some_and(|seen| status.restart_count > seen) {
        logging!(
            warn,
            Type::Service,
            "service restarted the core ({} restarts so far); last exit: {}",
            status.restart_count,
            status.last_core_exit_reason.as_deref().unwrap_or("unknown")
        );
    }
    *seen = Some(status.restart_count);
}

fn report_service_core_stopped(status: &ServiceStatusSnapshot) {
    let detail = format!(
        "service state {:?}, {} restarts, last exit: {}",
        status.service_state,
        status.restart_count,
        status.last_core_exit_reason.as_deref().unwrap_or("none reported")
    );
    logging!(error, Type::Service, "service core stopped: {detail}");
    CoreManager::global().record_startup_error(CoreFailure::ServiceCoreStopped(detail));
    Handle::notice(NoticeStatus::CoreStartError, "");
}

/// Samples ownership, treating every unusable reply as unreadable.
async fn read_owner_sample() -> (OwnerSample, Option<ServiceStatusSnapshot>) {
    let response = match current_owner_credentials() {
        Ok(credentials) => phoenix_service::get_status(&credentials).await,
        Err(error) => Err(error),
    };

    let response = match response {
        Ok(response) => response,
        Err(error) => {
            logging!(debug, Type::Service, "service owner status was unreadable: {error:#}");
            return (OwnerSample::Unreadable, None);
        }
    };

    if response.code == phoenix_service::ServiceErrorCode::NotActive as u16 {
        return (OwnerSample::NotActive, None);
    }
    if response.code != 0 {
        logging!(
            debug,
            Type::Service,
            "service owner status returned error {}: {}",
            response.code,
            response.message
        );
        return (OwnerSample::Unreadable, None);
    }
    let Some(status) = response.data else {
        logging!(debug, Type::Service, "service owner status omitted data");
        return (OwnerSample::Unreadable, None);
    };

    // Status exposes an active generation only for the authenticated account.
    if !session_matches_active_status(status.is_active, status.active_generation) {
        return (OwnerSample::NotActive, Some(status));
    }

    let sample = OwnerSample::Status {
        is_active: status.is_active,
        desired_core_should_be_running: status.desired_core_should_be_running,
        service_state: status.service_state,
        core_pid: status.core_pid,
    };
    (sample, Some(status))
}

fn session_matches_active_status(is_active: bool, active_generation: Option<u64>) -> bool {
    ACTIVE_SERVICE_SESSION
        .lock()
        .as_ref()
        .is_some_and(|session| session_matches_status(&session.proof, is_active, active_generation))
}

impl CoreManager {
    /// A controlled stop clears the account proxy before the Service can reject a stale session.
    pub(in crate::core) async fn service_session_replaced(&self) -> bool {
        if !matches!(*self.get_running_mode(), RunningMode::Service) {
            return false;
        }
        let (sample, status) = read_owner_sample().await;
        matches!(sample, OwnerSample::NotActive) && status.is_some_and(|status| status.is_active)
    }
}

pub(super) fn cancel_owner_monitors() {
    OWNER_MONITOR.send_modify(|active| {
        OWNER_MONITOR_GENERATION.fetch_add(1, Ordering::AcqRel);
        *active = None;
    });
}

pub(crate) fn owner_monitor_generation() -> u64 {
    OWNER_MONITOR_GENERATION.load(Ordering::Acquire)
}

/// `status` is the sample that led to the recovery, if any; a failed core is reported from it.
pub(super) async fn recover_after_owner_loss(
    generation: u64,
    reason: OwnerRecoveryReason,
    status: Option<&ServiceStatusSnapshot>,
) {
    let manager = CoreManager::global();
    if !matches!(*manager.get_running_mode(), RunningMode::Service) {
        return;
    }
    let Some(recovery_generation) = claim_owner_recovery_generation(&OWNER_MONITOR_GENERATION, generation) else {
        return;
    };
    manager.invalidate_core_readiness();
    let _lifecycle = manager.lifecycle_lock.lock().await;
    if OWNER_MONITOR_GENERATION.load(Ordering::Acquire) != recovery_generation
        || !matches!(*manager.get_running_mode(), RunningMode::Service)
    {
        return;
    }
    recover_while_locked(reason, status.is_some_and(|status| status.is_active)).await;
    // Still under the lifecycle lock, so a later start is the one that clears it.
    if let (OwnerRecoveryReason::SameOwnerFailure, Some(status)) = (reason, status) {
        report_service_core_stopped(status);
    }
}

fn claim_owner_recovery_generation(generation: &AtomicU64, captured_generation: u64) -> Option<u64> {
    let recovery_generation = captured_generation.wrapping_add(1);
    generation
        .compare_exchange(
            captured_generation,
            recovery_generation,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .ok()
        .map(|_| recovery_generation)
}

pub(super) async fn recover_after_owner_loss_while_locked(reason: OwnerRecoveryReason) {
    recover_while_locked(reason, false).await;
}

#[tracing::instrument(skip_all, level = "info", fields(reason = ?reason))]
async fn recover_while_locked(reason: OwnerRecoveryReason, account_active: bool) {
    logging!(
        warn,
        Type::Service,
        "service owner recovery ({reason:?}); stopping the local proxy guard"
    );
    mark_service_unavailable_after_owner_loss(&RUN_STATE, reason);
    proxy_control::stop_guard().await;
    let displaced = matches!(reason, OwnerRecoveryReason::Displaced);
    let policy = owner_recovery_policy(reason, cfg!(target_os = "macos"), account_active);
    // Clear while still in Service mode with the session: on macOS it routes through the helper.
    if policy.reset_system_proxy {
        clear_proxy_after_owner_loss().await;
    }
    clear_active_service_session();
    CoreManager::global().core_stopped();
    // Nothing else tells the user, who has to start the core again.
    if displaced {
        let detail = "the service no longer runs the core that Clash Phoenix started".to_owned();
        CoreManager::global().record_startup_error(CoreFailure::ServiceCoreStopped(detail));
        Handle::notice(NoticeStatus::CoreStartError, "");
        Handle::refresh_clash();
    }
    // A displaced Service may still run TUN for its new owner, and DNS settings are system-wide.
    #[cfg(target_os = "macos")]
    if policy.reset_system_proxy {
        crate::utils::resolve::dns::sync_public_dns().await;
    }
}

async fn clear_proxy_after_owner_loss() {
    use phoenix_task::retry::{RetryError, RetryPolicy, retry};
    let result = retry(
        RetryPolicy::fixed(
            std::num::NonZeroUsize::MIN.saturating_add(2),
            Duration::from_millis(100),
        ),
        |index| async move {
            let attempt = index + 1;
            proxy_control::clear().await.map_err(|error| {
                logging!(
                    warn,
                    Type::Service,
                    "proxy clear attempt {attempt}/3 after owner loss failed: {error:#}"
                );
                RetryError::Retry(error)
            })
        },
    )
    .await;
    if let Err(error) = result {
        // The existing recovery path also waits after its final failed clear.
        tokio::time::sleep(Duration::from_millis(100)).await;
        logging!(
            error,
            Type::Service,
            "failed to clear local proxy after owner loss: {error:#}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::runstate::FakeEnv;

    /// A Run State backed by a scripted environment, so these tests never touch the global.
    fn fake_store() -> RunStateStore<FakeEnv> {
        RunStateStore::new(FakeEnv::new())
    }

    #[test]
    fn mismatched_active_generation_displaces_local_session() {
        let proof = OwnerSessionProof {
            generation: 7,
            token: "11".repeat(32),
        };
        assert!(session_matches_status(&proof, true, Some(7)));
        assert!(!session_matches_status(&proof, true, Some(8)));
        assert!(!session_matches_status(&proof, false, Some(7)));
    }

    #[test]
    fn a_stale_monitor_cannot_displace_a_newer_session() {
        // Sample classification now lives in `core::runstate::owner`; what stays here is the
        // guard that stops a monitor from a previous Core from tearing down the current one.
        let generation = AtomicU64::new(8);
        let newer_proof = OwnerSessionProof {
            generation: 8,
            token: "22".repeat(32),
        };
        let session = parking_lot::Mutex::new(Some(newer_proof.clone()));

        // A monitor started at generation 7 decides it has been displaced and tries to recover.
        if claim_owner_recovery_generation(&generation, 7).is_some() {
            session.lock().take();
        }

        assert_eq!(generation.load(Ordering::Acquire), 8, "the newer generation stands");
        assert_eq!(session.lock().as_ref(), Some(&newer_proof));
    }

    #[test]
    fn macos_recovery_resets_machine_wide_proxy_only_for_its_own_failed_core() {
        for reason in [
            OwnerRecoveryReason::Displaced,
            OwnerRecoveryReason::SameOwnerFailure,
            OwnerRecoveryReason::TransportFailure,
        ] {
            assert_eq!(
                owner_recovery_policy(reason, true, false).reset_system_proxy,
                reason == OwnerRecoveryReason::SameOwnerFailure
            );
            assert!(owner_recovery_policy(reason, false, false).reset_system_proxy);
        }
        assert!(!owner_recovery_policy(OwnerRecoveryReason::Displaced, false, true).reset_system_proxy);
        assert!(owner_recovery_policy(OwnerRecoveryReason::SameOwnerFailure, false, true).reset_system_proxy);

        let generation = AtomicU64::new(7);
        assert_eq!(claim_owner_recovery_generation(&generation, 7), Some(8));
        assert_eq!(generation.load(Ordering::Acquire), 8);
        assert_eq!(claim_owner_recovery_generation(&generation, 7), None);
    }

    #[tokio::test]
    async fn owner_generation_is_captured_before_async_request_runs() {
        let generation = AtomicU64::new(7);
        let (captured, response) = capture_generation_before(&generation, || async {
            generation.store(8, Ordering::Release);
            "not-active"
        })
        .await;

        assert_eq!(captured, 7);
        assert_eq!(response, "not-active");
        assert_eq!(generation.load(Ordering::Acquire), 8);
    }

    #[test]
    fn only_transport_owner_loss_marks_cached_readiness_unavailable() {
        for reason in [OwnerRecoveryReason::Displaced, OwnerRecoveryReason::SameOwnerFailure] {
            let store = fake_store();
            store.observe(ServiceHealth::Ready);
            let generation = store.generation_count();

            mark_service_unavailable_after_owner_loss(&store, reason);

            assert!(store.state().service_usable(), "{reason:?} must not affect readiness");
            assert_eq!(store.state().deciding_health(), Some(&ServiceHealth::Ready));
            assert_eq!(store.generation_count(), generation);
        }

        let store = fake_store();
        store.observe(ServiceHealth::Ready);

        mark_service_unavailable_after_owner_loss(&store, OwnerRecoveryReason::TransportFailure);

        assert!(!store.state().service_usable());
        assert!(matches!(
            store.state().health,
            ServiceHealth::Unavailable(reason) if reason.contains("service control IPC unavailable")
        ));
    }
}
