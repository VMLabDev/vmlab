//! What a command that starts machines says about WSL
//! (`docs/plans/windows-install/DESIGN.md`, H3 and H7).

use std::time::Duration;

use tokio::time::{Instant, sleep, timeout, timeout_at};

use crate::proto::client::{LabClient, SupClient};
use crate::proto::{LabRequest, SupRequest};
use crate::status::{AtWindows, LabStatus};
use crate::wsl::hold::LEASE;

/// How long a command waits for the answer of Windows about its ports.
const PORTS: Duration = Duration::from_secs(10);

/// Tells the user what is wrong in WSL, after a command that starts machines of
/// this lab. Nothing when this is not WSL, or when a daemon does not answer: the
/// command has done its work.
pub async fn say_warnings(lab: &LabClient) {
    if !crate::wsl::is_wsl() {
        return;
    }
    for warning in taken_ports(lab).await {
        eprintln!("WARNING: {warning}");
    }
    let ask = async {
        let client = SupClient::connect(&crate::paths::supervisor_socket())
            .await
            .ok()?;
        let answer = client.send(SupRequest::WslWarnings {}).await.ok()?;
        serde_json::from_value::<Vec<String>>(answer).ok()
    };
    for warning in timeout(LEASE, ask).await.ok().flatten().unwrap_or_default() {
        eprintln!("WARNING: {warning}");
    }
}

/// The forwards of this lab that a program of Windows has.
async fn taken_ports(lab: &LabClient) -> Vec<String> {
    let end = Instant::now() + PORTS;
    loop {
        let status = lab.send(LabRequest::Status {});
        let Ok(Ok(status)) = timeout_at(end, status).await else {
            return Vec::new();
        };
        let Ok(status) = serde_json::from_value::<LabStatus>(status) else {
            return Vec::new();
        };
        let in_state = |state| {
            let forwards = status.forwards.iter();
            forwards.filter(move |forward| forward.windows == Some(state))
        };
        if in_state(AtWindows::Asking).next().is_none() || Instant::now() > end {
            return in_state(AtWindows::Taken)
                .map(|forward| crate::wsl::ports::warning(&status.lab, forward.host_port))
                .collect();
        }
        sleep(Duration::from_millis(200)).await;
    }
}
