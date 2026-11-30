//! The host processes every machine takes beside its hypervisor, as the
//! seam's [`Process`]: the swtpm a TPM speaks to, a virtiofsd a container
//! volume is served by, and the hypervisor process itself.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::Process;
use crate::qemu::Proc;

/// Start the host's swtpm on `ctrl_sock` and wait for it to bind: the
/// hypervisor connects at startup and fails hard if it is not there yet
/// (HV-D17).
pub(super) async fn start_host_swtpm(
    machine: &str,
    state_dir: &Path,
    ctrl_sock: &Path,
    log: &Path,
) -> Result<Arc<dyn Process>> {
    let proc = crate::qemu::process::spawn_swtpm(machine, state_dir, ctrl_sock, log).await?;
    // swtpm binds its control socket a moment after exec; the hypervisor
    // connects at startup, so racing it means a hard boot failure.
    for _ in 0..50 {
        if ctrl_sock.exists() {
            return Ok(host_process(proc));
        }
        if !proc.is_running() {
            bail!(
                "{machine}: swtpm exited before binding its socket: {}",
                proc.exit_status().unwrap_or_default()
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    proc.kill().await;
    bail!(
        "{machine}: swtpm never bound {} — the guest would boot with no TPM",
        ctrl_sock.display()
    )
}

/// One virtiofsd on this host, which the hypervisor connects to over
/// vhost-user.
pub(super) async fn start_host_virtiofsd(
    machine: &str,
    socket: &Path,
    shared_dir: &Path,
    readonly: bool,
    log: &Path,
) -> Result<Arc<dyn Process>> {
    let proc = crate::qemu::virtiofsd::spawn(machine, socket, shared_dir, readonly, log)
        .await
        .with_context(|| format!("{machine}: starting virtiofsd for {}", shared_dir.display()))?;
    Ok(host_process(proc))
}

/// Present a spawned host process as the seam's [`Process`].
pub(super) fn host_process(proc: Arc<Proc>) -> Arc<dyn Process> {
    Arc::new(HostProcess(proc))
}

struct HostProcess(Arc<Proc>);

#[async_trait::async_trait]
impl Process for HostProcess {
    fn is_running(&self) -> bool {
        self.0.is_running()
    }

    fn exit_status(&self) -> Option<String> {
        self.0.exit_status()
    }

    async fn wait_exit(&self, timeout: Duration) -> Result<String> {
        self.0.wait_exit(timeout).await
    }

    async fn kill(&self) {
        self.0.kill().await;
    }

    fn pid(&self) -> Option<u32> {
        self.0.pid()
    }
}
