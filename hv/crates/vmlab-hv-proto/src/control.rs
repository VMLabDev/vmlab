//! Control protocol messages.

use serde::{Deserialize, Serialize};

/// What a client sends: the handshake first, then requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello { proto_version: u32 },
    Request { id: u64, command: Command },
}

/// What the server sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Hello {
        proto_version: u32,
        hv_version: String,
        #[serde(default)]
        capabilities: Vec<Capability>,
    },
    Reply {
        id: u64,
        #[serde(flatten)]
        outcome: Outcome,
    },
    Event {
        #[serde(flatten)]
        event: Event,
    },
    /// A protocol-level failure that is not a reply to any request: a
    /// rejected handshake. Sent without an id (there is no request id to
    /// echo), then the connection is closed.
    Error { code: ErrorCode, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    Debug {
        request: crate::debug::DebugRequest,
    },
    Status,
    /// Guest RAM to keep, in MiB, as in the machine description.
    SetBalloonTarget {
        target_mib: u64,
    },
    /// Read the last sample and request the next one.
    BalloonStats,
    Resume,
    Pause,
    /// ACPI power button press; the guest decides what to do.
    Powerdown,
    /// Stop the machine immediately and exit the process.
    Quit,
    /// Replace the stderr filter and recorder RIP selection; keep both rings enabled.
    SetLogFilter {
        filter: String,
    },
    /// Write a diagnostic report beside the control socket; emit its path.
    DumpDiagnostics,
    /// Install one pre-created TAP per queue pair on the NIC with this MAC.
    /// SCM_RIGHTS carries TAPs first, then one vhost-net fd per pair when enabled.
    NetAttach {
        mac: String,
        queue_pairs: u16,
        vhost: bool,
    },
    /// Hot-plug a device. The fields carry what vmlab passes QEMU's
    /// `usb-host` today: `driver` selects the device model, `bus` names the
    /// controller root hub (`usbx.0`), and `hostbus`/`hostaddr`/`hostport`
    /// pin the host device (address plus physical port path). On the apple
    /// machine the driver `typec-adapter` with the id `typec0` or `typec1`
    /// plugs the USB network adapter of that type C port back after a
    /// `device_del` of the same id, which unplugged it; the host fields are
    /// then unused.
    DeviceAdd {
        id: String,
        driver: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bus: Option<String>,
        #[serde(default)]
        hostbus: u32,
        #[serde(default)]
        hostaddr: u32,
        #[serde(default)]
        hostport: String,
    },
    /// Unplug the device with id `id`; the server confirms with a
    /// `device_deleted` event once the device is back on the host.
    DeviceDel {
        id: String,
    },
    /// Remove the medium from the CD-ROM with disk id `id`, even while the
    /// guest locks it, and leave the tray closed and the drive empty. The
    /// guest sees a media change. `device_not_found` when no CD-ROM has that
    /// id; an already empty drive is success.
    EjectMedia {
        id: String,
    },
    /// Put the read-only raw image at `path` into the CD-ROM with disk id
    /// `id`, in place of the medium it holds, even while the guest locks
    /// it, and leave the tray closed. The guest sees a media change and
    /// then reads the new medium. `device_not_found` when no CD-ROM has
    /// that id, `invalid_argument` when the image does not open as a
    /// CD-ROM medium; the drive keeps its medium then.
    ChangeMedia {
        id: String,
        path: std::path::PathBuf,
    },
    SnapshotSave {
        name: String,
    },
    SnapshotLoad {
        name: String,
    },
    SnapshotDelete {
        name: String,
    },
    /// An unrecognized command. The server replies `unsupported` without
    /// passing it to the machine's command handler.
    #[serde(other)]
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    BalloonStats {
        target_mib: u64,
        actual_bytes: u64,
        released_bytes: u64,
        /// VIRTIO_BALLOON_S_* tags and their driver-supplied values.
        stats: Vec<(u16, u64)>,
    },
    Debug {
        response: crate::debug::DebugResponse,
    },
    Ok {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<RunState>,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Built, vCPUs not yet started (`--paused`) or paused by command.
    Paused,
    Running,
    /// Guest entered S3.
    Suspended,
    ShuttingDown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// A request arrived before the handshake.
    NoHandshake,
    VersionMismatch,
    /// The command is not valid in the current run state.
    InvalidState,
    /// A request parameter is malformed; the existing setting is unchanged.
    InvalidArgument,
    /// The machine lacks the capability the command needs.
    Unsupported,
    /// No hot-plugged device, or no CD-ROM for `eject_media` or
    /// `change_media`, carries the
    /// id the command named.
    DeviceNotFound,
    SnapshotNotFound,
    /// The snapshot's device state has an incompatible major version.
    SnapshotIncompatible,
    Internal,
    /// A newer peer's error code, preserved for the generic error message.
    #[serde(untagged)]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Balloon,
    Debug,
    Diagnostics,
    Snapshots,
    Display,
    Input,
    Hotplug,
    /// The control socket accepts TAP and optional vhost-net descriptors.
    NetFds,
    /// The machine has a CD-ROM that `eject_media` can empty and
    /// `change_media` can fill.
    Media,
    /// An optional feature this build cannot use.
    #[serde(untagged)]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// RAM remaining after subtracting the pages held by the balloon.
    BalloonChanged {
        actual_bytes: u64,
    },
    DebugStopped {
        stop: crate::debug::DebugStop,
    },
    /// The process's final reason, after worker and device cleanup.
    Exiting {
        reason: ProcessExitReason,
        code: u8,
        #[serde(default)]
        error_chain: Vec<String>,
    },
    DiagnosticsDumped {
        path: String,
    },
    Shutdown {
        reason: ShutdownReason,
    },
    Reset,
    Stopped,
    Resumed,
    Suspend,
    Wakeup,
    /// A hot-plugged device left the machine: after `device_del`, or when
    /// the host device itself was unplugged. QEMU's DEVICE_DELETED.
    DeviceDeleted {
        id: String,
    },
    /// An event consumers ignore, retaining its wire name for logging.
    #[serde(untagged)]
    Unknown {
        #[serde(rename = "event", deserialize_with = "unknown_event_name")]
        name: String,
    },
}

fn unknown_event_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let name = String::deserialize(d)?;
    // A malformed known event must not fall through to the unknown variant.
    // Unit variants decode without payload, so only data variants need guarding.
    if matches!(
        name.as_str(),
        "exiting" | "diagnostics_dumped" | "shutdown" | "device_deleted" | "debug_stopped"
    ) {
        return Err(serde::de::Error::custom("malformed known event"));
    }
    Ok(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownReason {
    GuestShutdown,
    GuestReset,
    HostRequest,
    GuestPanic,
}

/// Process outcomes. Guest reset is a clean shutdown under the launch contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProcessExitReason {
    GuestPoweroff,
    GuestReset,
    Quit,
    HostSignal { signal: i32 },
    StartupError,
    RuntimeError,
    Panic,
    GuestPanic,
    FatalSignal { signal: i32 },
}

impl ProcessExitReason {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::GuestPoweroff | Self::GuestReset | Self::Quit => 0,
            Self::RuntimeError => 1,
            Self::StartupError => 2,
            Self::Panic => 3,
            Self::GuestPanic => 4,
            Self::HostSignal { signal } | Self::FatalSignal { signal } => (128 + signal) as u8,
        }
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn exit_codes_follow_the_launch_contract() {
        for reason in [
            ProcessExitReason::GuestPoweroff,
            ProcessExitReason::GuestReset,
            ProcessExitReason::Quit,
        ] {
            assert_eq!(reason.exit_code(), 0);
        }
        assert_eq!(ProcessExitReason::RuntimeError.exit_code(), 1);
        assert_eq!(ProcessExitReason::StartupError.exit_code(), 2);
        assert_eq!(ProcessExitReason::Panic.exit_code(), 3);
        assert_eq!(ProcessExitReason::GuestPanic.exit_code(), 4);
        assert_eq!(
            ProcessExitReason::HostSignal { signal: 15 }.exit_code(),
            143
        );
        assert_eq!(
            ProcessExitReason::FatalSignal { signal: 11 }.exit_code(),
            139
        );
    }

    #[test]
    fn additive_diagnostic_messages_round_trip() {
        for command in [
            Command::SetLogFilter {
                filter: "info,vmlab_hv_devices=debug".into(),
            },
            Command::DumpDiagnostics,
        ] {
            let wire = serde_json::to_string(&ClientMsg::Request {
                id: 7,
                command: command.clone(),
            })
            .unwrap();
            assert_eq!(
                serde_json::from_str::<ClientMsg>(&wire).unwrap(),
                ClientMsg::Request { id: 7, command }
            );
        }
        let event = Event::Exiting {
            reason: ProcessExitReason::RuntimeError,
            code: 1,
            error_chain: vec!["KVM_RUN failed".into()],
        };
        let wire = serde_json::to_string(&event).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&wire).unwrap(), event);
    }
}
