use crate::core::manager::CORE_TERM_GRACE;
use crate::core::process::{process_identity, terminate_process_if_identity};
use crate::core::runtime::{
    cleanup_core_socket, is_core_socket_reachable, read_core_runtime_record, remove_core_runtime_record,
};
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{info, warn};

static STARTUP_RECONCILED: AtomicBool = AtomicBool::new(cfg!(feature = "test"));

pub(super) fn ensure_startup_reconciled() -> Result<()> {
    anyhow::ensure!(
        STARTUP_RECONCILED.load(Ordering::Acquire),
        "core startup reconciliation has not completed"
    );
    Ok(())
}

/// Call once no core of an earlier service runs any more; `core` is the process ID of the last one.
async fn finish_reconciliation(core: Option<u32>) {
    // A core that the app runs itself still needs its record, and must not start until this one is dealt with.
    #[cfg(windows)]
    match crate::execution::CoreExecutionGuard::acquire() {
        Ok(_reservation) => crate::core::manager::restore_adapter_dns(core).await,
        Err(error) => info!("Leaving the DNS servers of the network adapters alone: {error:#}"),
    }
    #[cfg(not(windows))]
    let _ = core;
    STARTUP_RECONCILED.store(true, Ordering::Release);
}

pub async fn reconcile_service_startup() -> Result<()> {
    STARTUP_RECONCILED.store(false, Ordering::Release);
    info!("Running service startup reconciliation");

    let Some(record) = read_core_runtime_record().await? else {
        finish_reconciliation(None).await;
        return Ok(());
    };

    let current_identity = process_identity(record.pid)?;
    let socket_reachable = is_core_socket_reachable(&record.ipc_path).await;

    if current_identity.as_ref() == Some(&record.identity) {
        warn!(
            "Found verified previous core process {} during startup; stopping it before supervision resumes",
            record.pid
        );
        terminate_process_if_identity(record.pid, &record.identity, CORE_TERM_GRACE).await?;
        cleanup_core_socket(&record.ipc_path).await;
        remove_core_runtime_record().await;
        finish_reconciliation(Some(record.pid)).await;
        return Ok(());
    }

    // Another process may have the ID by now, and children of its own.
    let core = current_identity.is_none().then_some(record.pid);
    if let Some(current_identity) = current_identity {
        warn!(
            "Runtime PID {} now belongs to a different process ({:?}); refusing to terminate it",
            record.pid, current_identity
        );
    }
    if !socket_reachable {
        info!("Cleaning stale core socket from dead process: {}", record.ipc_path);
        cleanup_core_socket(&record.ipc_path).await;
    } else {
        warn!(
            "Core runtime PID {} is dead but socket {} is reachable; leaving socket untouched",
            record.pid, record.ipc_path
        );
    }

    remove_core_runtime_record().await;
    finish_reconciliation(core).await;
    Ok(())
}
