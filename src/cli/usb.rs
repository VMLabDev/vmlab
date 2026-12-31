//! `vmlab usb` — host USB passthrough (PRD §5.2.1): list what the host has
//! plugged in and who holds it, attach a device to a running VM, detach it.

use anyhow::{Result, bail};
use serde_json::Value;

use super::daemon::remote;
use super::emit;
use super::lab::{lab_client_for, rt, split_vm_ref};
use crate::proto::client::SupClient;
use crate::proto::{LabRequest, SupRequest};
use crate::usb::{Attachment, Listed};

#[derive(clap::Subcommand)]
pub enum UsbCmd {
    /// List the host's USB devices (hubs hidden) and the VM holding each
    List {
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Attach a USB device to a running VM
    ///
    /// SELECTOR is `<vid>:<pid>`, `<vid>:<pid>@<serial>` or
    /// `port:<bus>-<port>` — `vmlab usb list` shows each. The device leaves
    /// the host while attached and the VM needs `usb = true`.
    /// Use `typec0` or `typec1` to plug back a configured Apple M1 USB
    /// network adapter with its original MAC address.
    Attach {
        /// The VM, as `[lab/]vm`
        vm: String,
        selector: String,
        /// Attach a HID keyboard or mouse, which the host is probably using, or
        /// a disk the host has mounted
        #[arg(long)]
        force: bool,
        /// Emit the attachment as JSON
        #[arg(long)]
        json: bool,
    },
    /// Unplug a USB device from a VM
    ///
    /// Use `typec0` or `typec1` to unplug an Apple M1 USB network adapter.
    Detach {
        /// The VM, as `[lab/]vm`
        vm: String,
        /// The device, as for `attach`
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        selector: Option<String>,
        /// Detach every device the VM holds
        #[arg(long)]
        all: bool,
        /// Emit what was detached as JSON
        #[arg(long)]
        json: bool,
    },
}

pub fn cmd_usb(cmd: UsbCmd) -> Result<()> {
    match cmd {
        UsbCmd::List { json } => cmd_list(json),
        UsbCmd::Attach {
            vm,
            selector,
            force,
            json,
        } => cmd_attach(&vm, selector, force, json),
        UsbCmd::Detach {
            vm,
            selector,
            all,
            json,
        } => cmd_detach(&vm, selector, all, json),
    }
}

/// The listing comes from the supervisor, which asks every running lab who
/// holds what. With no supervisor there are no labs, so nothing is held and
/// the host's own sysfs is the whole answer — a read-only query does not
/// start one.
fn cmd_list(json: bool) -> Result<()> {
    rt()?.block_on(async {
        let listed = match SupClient::connect(&crate::paths::supervisor_socket()).await {
            Ok(client) => client.send(SupRequest::UsbList {}).await.map_err(remote)?,
            Err(_) => {
                let host = crate::usb::scan(std::path::Path::new(crate::usb::SYSFS_ROOT))?;
                serde_json::to_value(crate::usb::listing(host, &[]))?
            }
        };
        emit(json, &listed, render_list)
    })
}

pub(crate) fn render_list(listed: &Value) -> String {
    let rows: Vec<Listed> = serde_json::from_value(listed.clone()).unwrap_or_default();
    if rows.is_empty() {
        return "no USB devices on this host\n".into();
    }
    let cells: Vec<[String; 6]> = rows
        .iter()
        .map(|l| {
            let d = &l.device;
            let name = [d.manufacturer.as_deref(), d.product.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            [
                d.port.clone(),
                d.id(),
                d.serial.clone().unwrap_or_else(|| "-".into()),
                d.speed_name().to_string(),
                l.attached_to.clone().unwrap_or_else(|| "-".into()),
                name,
            ]
        })
        .collect();
    let head = ["PORT", "ID", "SERIAL", "SPEED", "ATTACHED TO", "DEVICE"];
    let width = |i: usize| {
        cells
            .iter()
            .map(|c| c[i].len())
            .chain([head[i].len()])
            .max()
            .unwrap_or(0)
    };
    let w: Vec<usize> = (0..5).map(width).collect();
    let line = |c: [&str; 6]| {
        format!(
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {:<w4$}  {}\n",
            c[0],
            c[1],
            c[2],
            c[3],
            c[4],
            c[5],
            w0 = w[0],
            w1 = w[1],
            w2 = w[2],
            w3 = w[3],
            w4 = w[4],
        )
    };
    let mut out = line(head);
    for c in &cells {
        out.push_str(&line([&c[0], &c[1], &c[2], &c[3], &c[4], &c[5]]));
    }
    out
}

fn cmd_attach(vm_ref: &str, selector: String, force: bool, json: bool) -> Result<()> {
    if let Some(port) = typec_port(&selector) {
        if force {
            bail!("--force is only for host USB devices");
        }
        return cmd_typec(vm_ref, port, true, json);
    }
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(vm_ref)?;
        let (lab, client) = lab_client_for(lab).await?;
        let reply = client
            .send(LabRequest::MachineUsbAttach {
                machine,
                selector,
                force,
            })
            .await
            .map_err(remote)?;
        emit(json, &reply, |v| {
            match serde_json::from_value::<Attachment>(v.clone()) {
                Ok(a) => format!("attached {} to {lab}/{}\n", a.device.describe(), a.machine),
                Err(_) => format!("{v}\n"),
            }
        })
    })
}

fn cmd_detach(vm_ref: &str, selector: Option<String>, all: bool, json: bool) -> Result<()> {
    if selector.is_none() && !all {
        bail!("name the device to detach, or pass --all");
    }
    if let Some(port) = selector.as_deref().and_then(typec_port) {
        return cmd_typec(vm_ref, port, false, json);
    }
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(vm_ref)?;
        let (lab, client) = lab_client_for(lab).await?;
        let reply = client
            .send(LabRequest::MachineUsbDetach {
                machine: machine.clone(),
                selector,
                all,
            })
            .await
            .map_err(remote)?;
        emit(json, &reply, |v| {
            let gone: Vec<Attachment> = serde_json::from_value(v.clone()).unwrap_or_default();
            if gone.is_empty() {
                return format!("{lab}/{machine} holds no USB devices\n");
            }
            gone.iter()
                .map(|a| {
                    format!(
                        "detached {} from {lab}/{}\n",
                        a.device.describe(),
                        a.machine
                    )
                })
                .collect()
        })
    })
}

pub(super) fn typec_port(selector: &str) -> Option<u8> {
    match selector {
        "typec0" => Some(0),
        "typec1" => Some(1),
        _ => None,
    }
}

fn typec_request(machine: String, port: u8, plugged: bool) -> LabRequest {
    LabRequest::MachineTypecPlug {
        machine,
        port,
        plugged,
    }
}

fn cmd_typec(vm_ref: &str, port: u8, plugged: bool, json: bool) -> Result<()> {
    let (lab, machine) = split_vm_ref(vm_ref)?;
    rt()?.block_on(async {
        let (lab, client) = lab_client_for(lab).await?;
        let reply = client
            .send(typec_request(machine.clone(), port, plugged))
            .await
            .map_err(remote)?;
        let action = if plugged { "plugged in" } else { "unplugged" };
        emit(json, &reply, |_| {
            format!("{action} adapter typec{port} on {lab}/{machine}\n")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn apple_adapter_selectors_route_usb_attach_and_detach() {
        for (verb, selector, expected_port, plugged) in [
            ("attach", "typec0", 0, true),
            ("detach", "typec1", 1, false),
        ] {
            let cli = crate::cli::Cli::try_parse_from(["vmlab", "usb", verb, "lab/mac", selector])
                .unwrap();
            let crate::cli::Command::Usb { cmd } = cli.command else {
                panic!("expected a USB command");
            };
            let (vm, selector) = match cmd {
                UsbCmd::Attach { vm, selector, .. } if plugged => (vm, selector),
                UsbCmd::Detach {
                    vm,
                    selector: Some(selector),
                    ..
                } if !plugged => (vm, selector),
                _ => panic!("expected USB {verb}"),
            };
            let (lab, machine) = split_vm_ref(&vm).unwrap();
            assert_eq!(lab.as_deref(), Some("lab"));
            let request = typec_request(machine, typec_port(&selector).unwrap(), plugged);
            assert_eq!(
                serde_json::to_value(request).unwrap(),
                serde_json::json!({
                    "cmd": "machine.typec_plug",
                    "args": {"machine": "mac", "port": expected_port, "plugged": plugged},
                })
            );
        }
        assert_eq!(typec_port("port:1-2"), None);
    }

    #[test]
    fn the_listing_table_names_the_holder() {
        let listed = serde_json::json!([
            {"port": "1-2.4", "bus": 1, "devnum": 15, "vendor_id": "046d",
             "product_id": "c547", "manufacturer": "Logitech", "product": "USB Receiver",
             "speed": "12", "class": 0, "attached_to": "lab1/dc01"},
            {"port": "1-9", "bus": 1, "devnum": 6, "vendor_id": "0781",
             "product_id": "5581", "serial": "BB22", "speed": "5000", "class": 0},
        ]);
        let out = render_list(&listed);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("PORT"), "{out}");
        assert!(
            lines[1].contains("046d:c547")
                && lines[1].contains("lab1/dc01")
                && lines[1].contains("Logitech USB Receiver"),
            "{out}"
        );
        assert!(
            lines[2].contains("BB22") && lines[2].contains("super"),
            "{out}"
        );
        assert_eq!(
            render_list(&serde_json::json!([])),
            "no USB devices on this host\n"
        );
    }
}
