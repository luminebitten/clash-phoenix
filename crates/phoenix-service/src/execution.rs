//! Cooperative exclusion between Service supervision and local Sidecar execution.
#[cfg(unix)]
use anyhow::bail;
use anyhow::{Context as _, Result};
#[cfg(unix)]
use std::fs::{File, OpenOptions};
#[cfg(any(unix, test))]
use std::path::Path;
#[cfg(any(unix, feature = "client"))]
use std::path::PathBuf;

#[derive(Debug)]
pub struct CoreExecutionGuard {
    #[cfg(unix)]
    _file: File,
    #[cfg(windows)]
    _reservation: windows_lock::Reservation,
}

#[cfg(unix)]
impl Drop for CoreExecutionGuard {
    fn drop(&mut self) {
        // fork can briefly inherit this open file description before exec closes it.
        let _ = self._file.unlock();
    }
}

impl CoreExecutionGuard {
    pub fn acquire() -> Result<Self> {
        #[cfg(unix)]
        return Self::acquire_at(&coordination_path());
        #[cfg(windows)]
        {
            Self::acquire_windows_at(windows_lock::NAME, windows_fallback::require_no_core_process)
        }
    }

    #[cfg(windows)]
    fn acquire_windows_at(name: &str, require_cores_absent: impl FnOnce() -> Result<()>) -> Result<Self> {
        let reservation =
            windows_lock::Reservation::try_acquire(name)?.context("another Service or Sidecar owns core execution")?;
        require_cores_absent()?;
        Ok(Self {
            _reservation: reservation,
        })
    }

    #[cfg(any(unix, test))]
    fn acquire_at(path: &Path) -> Result<Self> {
        #[cfg(windows)]
        {
            Self::acquire_windows_at(&test_coordination_name(path), || Ok(()))
        }
        #[cfg(unix)]
        {
            let file = open_coordination_file(path)?;
            match file.try_lock() {
                Ok(()) => Ok(Self { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => bail!("another Service or Sidecar owns core execution"),
                Err(std::fs::TryLockError::Error(error)) => Err(error).context("could not reserve core execution"),
            }
        }
    }

    /// Keep the reservation until the OS confirms exit, even if killing or event delivery fails.
    pub fn release_after_exit(
        self,
        pid: u32,
        mut terminated: tokio::sync::oneshot::Receiver<()>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut events_open = true;
            while !process_has_exited(pid) {
                tokio::select! {
                    result = &mut terminated, if events_open => {
                        if result.is_ok() { break; }
                        events_open = false;
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
                }
            }
            drop(self);
        })
    }

    pub fn is_held() -> Result<bool> {
        #[cfg(windows)]
        {
            Ok(windows_lock::Reservation::try_acquire(windows_lock::NAME)?.is_none())
        }
        #[cfg(unix)]
        {
            let file = open_coordination_file(&coordination_path())?;
            match file.try_lock() {
                Ok(()) => {
                    file.unlock()?;
                    Ok(false)
                }
                Err(std::fs::TryLockError::WouldBlock) => Ok(true),
                Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
            }
        }
    }
}

#[cfg(all(windows, test))]
fn test_coordination_name(path: &Path) -> String {
    use sha2::{Digest as _, Sha256};
    let digest: String = Sha256::digest(path.as_os_str().as_encoded_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(r"Global\clash-phoenix-execution-test-{digest}")
}

#[cfg(unix)]
fn process_has_exited(pid: u32) -> bool {
    (unsafe { platform_lib::kill(pid as i32, 0) }) == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(platform_lib::ESRCH)
}

#[cfg(windows)]
fn process_has_exited(pid: u32) -> bool {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject},
    };
    let raw = unsafe { OpenProcess(SYNCHRONIZATION_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    (unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) }) == WAIT_OBJECT_0
}

#[cfg(unix)]
fn coordination_path() -> PathBuf {
    let root = PathBuf::from("/tmp");
    // Core execution is exclusive system-wide between the Service and any Sidecar.
    #[cfg(feature = "test")]
    let name = "clash-phoenix-service.core-execution-test.lock";
    #[cfg(not(feature = "test"))]
    let name = "clash-phoenix-service.core-execution.lock";
    root.join(name)
}

#[cfg(unix)]
fn open_coordination_file(path: &Path) -> Result<File> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o444)
        .open(path)
    {
        Ok(file) => {
            file.set_permissions(std::fs::Permissions::from_mode(0o444))?;
            Ok(file)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(platform_lib::O_NOFOLLOW | platform_lib::O_NONBLOCK)
                .open(path)?;
            anyhow::ensure!(file.metadata()?.is_file(), "coordination entry is not a regular file");
            Ok(file)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(feature = "client")]
pub async fn check_sidecar_available() -> Result<()> {
    // GUI lifecycle requests can retry for minutes; occupancy checks need their own deadline.
    let inspection = tokio::time::timeout(std::time::Duration::from_secs(1), crate::inspect_installation(&[])).await;
    let ipc_failed = match inspection {
        Ok(Ok(status)) => {
            anyhow::ensure!(
                status
                    .protocol
                    .supports_client(crate::ProtocolVersion::current(), crate::MIN_REQUIRED_SERVICE_REVISION),
                "service upgrade is required before Sidecar handoff"
            );
            anyhow::ensure!(
                !status.core_busy,
                "the service has an active or recovering core session"
            );
            false
        }
        Ok(Err(_)) | Err(_) => true,
    };
    tokio::task::spawn_blocking(move || -> Result<()> {
        #[cfg(windows)]
        {
            if ipc_failed {
                windows_fallback::require_stopped_service()?;
            }
            windows_fallback::require_no_core_process()?;
        }
        #[cfg(unix)]
        {
            let mut command = std::process::Command::new("ps");
            command.args(["-axo", "comm="]);
            let output = command.output().context("could not inspect remaining cores")?;
            anyhow::ensure!(output.status.success(), "could not inspect remaining cores");
            require_no_unix_core_processes(&String::from_utf8_lossy(&output.stdout), ipc_failed)?;
        }
        Ok(())
    })
    .await
    .context("core process inspection failed")?
}

#[cfg(all(unix, feature = "client"))]
fn require_no_unix_core_processes(processes: &str, include_service: bool) -> Result<()> {
    // A residual helper outranks a core so the refusal stays repairable in any ps order.
    let mut remaining_core = None;
    for process in processes.lines() {
        let executable = Path::new(process.trim());
        let name = executable.file_name().and_then(|name| name.to_str()).unwrap_or("");
        // Linux cuts the reported name to 15 bytes.
        if crate::CORE_NAMES
            .iter()
            .any(|core| name == *core || name == &core[..core.len().min(15)])
        {
            remaining_core.get_or_insert(name);
        }
        if include_service && ["clash-phoenix-service", "clash-phoenix-s"].contains(&name) {
            return Err(ResidualServiceError {
                process: executable.to_path_buf(),
            }
            .into());
        }
    }
    if let Some(name) = remaining_core {
        bail!("process {name} remains after IPC failure; refusing a second core");
    }
    Ok(())
}

/// A Service helper still runs without answering IPC; only reinstalling the Service replaces it.
#[cfg(feature = "client")]
#[derive(Debug)]
pub struct ResidualServiceError {
    process: PathBuf,
}

#[cfg(feature = "client")]
impl std::fmt::Display for ResidualServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "service process {} is running without IPC; reinstall the service to replace it",
            self.process.display()
        )
    }
}

#[cfg(feature = "client")]
impl std::error::Error for ResidualServiceError {}

#[cfg(feature = "client")]
pub async fn reserve_sidecar() -> Result<CoreExecutionGuard> {
    check_sidecar_available().await?;
    CoreExecutionGuard::acquire()
}

#[cfg(windows)]
#[path = "execution_windows.rs"]
mod windows_fallback;
#[cfg(windows)]
pub(crate) use windows_fallback::windows_processes;

#[cfg(windows)]
#[path = "execution_windows_lock.rs"]
mod windows_lock;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn child_reservation_holder() -> Result<()> {
        if let Some(path) = std::env::var_os("CLASH_PHOENIX_TEST_HOLD_LOCK") {
            let path = Path::new(&path);
            let _guard = CoreExecutionGuard::acquire_at(path)?;
            std::fs::write(path.with_extension("ready"), b"ready")?;
            loop {
                std::thread::park();
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn terminated_process_releases_mutex_but_cannot_bypass_core_check() -> Result<()> {
        use std::os::windows::io::{FromRawHandle as _, OwnedHandle};
        use windows_sys::Win32::System::Threading::OpenMutexW;
        let path = std::env::temp_dir().join(format!("execution-crash-{}", std::process::id()));
        let ready = path.with_extension("ready");
        let mut keep_mutex_alive = None;
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "execution::tests::child_reservation_holder"])
            .env("CLASH_PHOENIX_TEST_HOLD_LOCK", &path)
            .spawn()?;
        let result = (|| -> Result<()> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !ready.exists() {
                anyhow::ensure!(
                    std::time::Instant::now() < deadline && child.try_wait()?.is_none(),
                    "child did not reserve execution"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(CoreExecutionGuard::acquire_at(&path).is_err());
            let wide: Vec<u16> = test_coordination_name(&path).encode_utf16().chain(Some(0)).collect();
            let handle = unsafe { OpenMutexW(0x00100000, 0, wide.as_ptr()) };
            anyhow::ensure!(!handle.is_null(), "could not retain mutex for abandonment test");
            keep_mutex_alive = Some(unsafe { OwnedHandle::from_raw_handle(handle) });
            Ok(())
        })();
        let _ = child.kill();
        child.wait()?;
        result?;
        let checked = std::cell::Cell::new(false);
        let refused = CoreExecutionGuard::acquire_windows_at(&test_coordination_name(&path), || {
            checked.set(true);
            anyhow::bail!("residual core is still running");
        });
        assert!(checked.get());
        assert!(refused.unwrap_err().to_string().contains("residual core"));
        drop(CoreExecutionGuard::acquire_at(&path)?);
        drop(keep_mutex_alive);
        std::fs::remove_file(ready)?;
        Ok(())
    }

    #[tokio::test]
    async fn termination_event_releases_reservation_even_when_pid_still_exists() -> Result<()> {
        let path = std::env::temp_dir().join(format!("execution-reused-pid-test-{}", std::process::id()));
        let guard = CoreExecutionGuard::acquire_at(&path).context("initial reservation")?;
        let (terminated, receiver) = tokio::sync::oneshot::channel();
        let waiter = guard.release_after_exit(std::process::id(), receiver);
        assert!(CoreExecutionGuard::acquire_at(&path).is_err());
        terminated
            .send(())
            .map_err(|_| anyhow::anyhow!("exit observer dropped"))?;
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter).await??;
        drop(CoreExecutionGuard::acquire_at(&path).context("reservation after termination event")?);
        #[cfg(unix)]
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[cfg(all(unix, feature = "client"))]
    #[test]
    fn linux_comm_matches_only_phoenix_even_when_truncated() {
        for ipc_failed in [false, true] {
            for core in crate::CORE_NAMES {
                assert!(require_no_unix_core_processes(core, ipc_failed).is_err(), "{core}");
                let comm = &core[..core.len().min(15)];
                assert!(require_no_unix_core_processes(comm, ipc_failed).is_err(), "{comm}");
            }
            assert!(
                require_no_unix_core_processes("clash-verge-ser\nverge-mihomo\nverge-mihomo-al", ipc_failed).is_ok()
            );
        }
        assert!(require_no_unix_core_processes(&"clash-phoenix-service"[..15], true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn fifo_coordination_entry_does_not_block() -> Result<()> {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::env::temp_dir().join(format!("execution-fifo-test-{}", std::process::id()));
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        anyhow::ensure!(unsafe { platform_lib::mkfifo(name.as_ptr(), 0o600) } == 0);
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "execution::tests::child_lock_probe"])
            .env("CLASH_PHOENIX_TEST_LOCK", &path)
            .spawn()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let result = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        if result.is_none() {
            child.kill()?;
            child.wait()?;
        }
        std::fs::remove_file(path)?;
        assert!(
            result.is_some_and(|status| status.success()),
            "opening a FIFO must fail without waiting for a writer"
        );
        Ok(())
    }
    #[cfg(all(target_os = "macos", feature = "client"))]
    #[test]
    fn any_residual_helper_blocks_the_fallback_repairably() -> Result<()> {
        for residual in [
            "/Library/PrivilegedHelperTools/io.github.georg1ewifey.clash-phoenix.service.bundle/Contents/MacOS/clash-phoenix-service".to_owned(),
            "clash-phoenix-service".into(),
            "/tmp/clash-phoenix-service".into(),
        ] {
            let refusal = require_no_unix_core_processes(&residual, true).expect_err("residual helper must block");
            assert!(
                refusal.downcast_ref::<ResidualServiceError>().is_some(),
                "a residual helper must stay repairable: {residual}"
            );
        }
        for residual in [
            "/tmp/phoenix-mihomo\nclash-phoenix-service".to_owned(),
            "/Library/Application Support/clash-phoenix-service/cores/phoenix-mihomo".to_owned(),
        ] {
            assert!(
                require_no_unix_core_processes(&residual, true).is_err(),
                "residual state must remain blocked: {residual}"
            );
        }
        assert!(require_no_unix_core_processes("clash-phoenix-service", false).is_ok());
        Ok(())
    }

    #[test]
    fn child_lock_probe() -> Result<()> {
        if let Some(path) = std::env::var_os("CLASH_PHOENIX_TEST_LOCK") {
            assert!(CoreExecutionGuard::acquire_at(Path::new(&path)).is_err());
        }
        Ok(())
    }

    #[test]
    fn reservation_excludes_other_processes_until_drop() -> Result<()> {
        let root = std::env::temp_dir().join(format!("execution-lock-test-{}", std::process::id()));
        let first = CoreExecutionGuard::acquire_at(&root)?;
        assert!(CoreExecutionGuard::acquire_at(&root).is_err());
        let child = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "execution::tests::child_lock_probe"])
            .env("CLASH_PHOENIX_TEST_LOCK", &root)
            .status()?;
        assert!(child.success());
        drop(first);
        drop(CoreExecutionGuard::acquire_at(&root)?);
        #[cfg(unix)]
        std::fs::remove_file(root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reservation_survives_stop_request_until_process_exit() -> Result<()> {
        let root = std::env::temp_dir().join(format!("execution-exit-test-{}", std::process::id()));
        let mut child = std::process::Command::new("sleep").arg("30").spawn()?;
        let guard = CoreExecutionGuard::acquire_at(&root)?;
        let (_sender, receiver) = tokio::sync::oneshot::channel();
        let waiter = guard.release_after_exit(child.id(), receiver);
        assert!(CoreExecutionGuard::acquire_at(&root).is_err());
        child.kill()?;
        child.wait()?;
        tokio::time::timeout(std::time::Duration::from_secs(2), waiter).await??;
        drop(CoreExecutionGuard::acquire_at(&root)?);
        std::fs::remove_file(root)?;
        Ok(())
    }
}
