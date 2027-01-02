//! What a command that starts machines says about WSL
//! (`docs/plans/windows-install/DESIGN.md`, H3 and H7).

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::{Instant, sleep, timeout, timeout_at};

use crate::config::model::{Lab, Proto};
use crate::proto::client::{LabClient, SupClient};
use crate::proto::{LabRequest, SupRequest};
use crate::status::{AtWindows, ForwardStatus, LabStatus};
use crate::wsl::hold::LEASE;

/// How long a command waits for the answer of Windows about its ports.
const PORTS: Duration = Duration::from_secs(10);

/// Tells the user what is wrong in WSL, after a command that starts machines of
/// this lab. Nothing when this is not WSL, or when a daemon does not answer: the
/// command has done its work. `file` is for the forwards that are not open yet.
pub async fn say_warnings(lab: &LabClient, file: Option<&Lab>) {
    if !crate::wsl::is_wsl() {
        return;
    }
    if let Some(status) = known_status(lab).await {
        let fixed = file.map(fixed_ports).unwrap_or_default();
        for port in taken_ports(&status, fixed).await {
            eprintln!("WARNING: {}", crate::wsl::ports::warning(&status.lab, port));
        }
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

/// The status of the lab, when it is known for each open forward who has its port at
/// Windows, or when that takes too long.
async fn known_status(lab: &LabClient) -> Option<LabStatus> {
    let end = Instant::now() + PORTS;
    loop {
        let status = timeout_at(end, lab.send(LabRequest::Status {})).await;
        let status: LabStatus = serde_json::from_value(status.ok()?.ok()?).ok()?;
        let is_asking = |forward: &ForwardStatus| forward.windows == Some(AtWindows::Asking);
        if !status.forwards.iter().any(is_asking) || Instant::now() > end {
            return Some(status);
        }
        sleep(Duration::from_millis(200)).await;
    }
}

/// The ports of this lab that a program of Windows has: of its open forwards, and of
/// these, which the lab file names.
async fn taken_ports(status: &LabStatus, fixed: BTreeSet<u16>) -> BTreeSet<u16> {
    let forwards = status.forwards.iter();
    let open: BTreeSet<u16> = forwards
        .clone()
        .flat_map(|forward| [Some(forward.host_port), forward.declared_port])
        .flatten()
        .collect();
    let mut asked = tokio::task::JoinSet::new();
    for port in fixed.difference(&open).copied() {
        asked.spawn(async move { crate::wsl::ports::has_program(port).await.then_some(port) });
    }
    forwards
        .filter(|forward| forward.windows == Some(AtWindows::Taken))
        .map(|forward| forward.host_port)
        .chain(asked.join_all().await.into_iter().flatten())
        .collect()
}

/// The TCP ports of this host that the lab file names.
fn fixed_ports(lab: &Lab) -> BTreeSet<u16> {
    let forwards = lab.segments.iter().flat_map(|segment| &segment.forwards);
    let forwards = forwards.map(|forward| (forward.host_port, forward.proto));
    let containers = lab.containers.iter().flat_map(|container| &container.ports);
    let containers = containers.map(|port| (port.host_port, port.proto));
    forwards
        .chain(containers)
        .filter(|(_, proto)| *proto != Proto::Udp)
        .filter_map(|(port, _)| port)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h7_the_fixed_tcp_ports_of_the_lab_file_are_known() {
        let file = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "a" {
    segment "lan" {
        subnet = "10.0.0.0/24"
        nat = true
        forward { host_port = 8080 to = "web:80" }
        forward { host_port = 5353 to = "web:53" proto = "udp" }
        forward { to = "web:22" }
    }
    container "web" {
        image = "nginx"
        nic { segment = "lan" }
        port { host = 8443 container = 443 }
    }
}
"#,
            "vmlab.wcl",
            std::path::Path::new("/lab"),
        );
        let ports = fixed_ports(&file.unwrap().lab);
        assert_eq!(ports, BTreeSet::from([8080, 8443]));
    }
}
