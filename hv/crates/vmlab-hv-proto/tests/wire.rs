//! The wire contract with vmlab, pinned.
//!
//! Every message round trips through JSON, and the exact wire shape of
//! representative messages is pinned as string literals: vmlab depends on
//! this crate, but the literals also document the protocol for humans and
//! catch accidental renames. If one of these strings must change, the change
//! is a protocol break and needs a version bump.

use std::path::PathBuf;

#[test]
fn virtual_display_defaults_off_and_preserves_explicit_configuration() {
    use vmlab_hv_proto::machine::VirtualDisplay;
    let mut value = serde_json::to_value(sample_machine()).unwrap();
    assert!(value.get("virtual_display").is_none());
    assert!(
        serde_json::from_value::<MachineDescription>(value.clone())
            .unwrap()
            .virtual_display
            .is_none()
    );
    value["virtual_display"] = serde_json::json!({"pci":{"bus":0,"device":7,"function":0}});
    let machine: MachineDescription = serde_json::from_value(value).unwrap();
    assert_eq!(
        machine.virtual_display.as_ref().unwrap().memory_bytes,
        128 << 20
    );
    round_trip(&machine);
    assert!(VirtualDisplay::valid_memory_bytes(128 << 20));
    for size in [0, 64 << 20, 192 << 20, u64::MAX] {
        assert!(!VirtualDisplay::valid_memory_bytes(size));
    }
}

#[test]
fn macos_launch_serialization_and_description_redaction_are_separate() {
    let description: vmlab_hv_proto::MachineDescription =
        serde_json::from_value(serde_json::json!({
            "name":"macos", "arch":"x86_64","accel":"kvm","vcpus":4,"memory_mib":8192,
            "boot":{"kind":"kernel","kernel":"unused","cmdline":""},
            "disks":[],"nics":[],"ports":[],"serial_log":"unused",
            "applesmc":{"osk":"FAKE".repeat(16)}, "cpu_model":"Skylake-Client-v4",
            "msr_policy":"ignore","tsc_khz":4291934,"invtsc":true,"vmware_cpuid_freq":true,
            "usb_keyboard":true,"smbios_type2":true
        }))
        .unwrap();
    let fake = "FAKE".repeat(16);
    assert!(!format!("{description:?}").contains(&fake));
    let redacted = serde_json::to_string(&description.redacted()).unwrap();
    // `ignore` is the old name of the macOS MSR policy and still parses.
    assert_eq!(
        description.msr_policy,
        vmlab_hv_proto::machine::MsrPolicy::Macos
    );
    assert!(redacted.contains(r#""msr_policy":"macos""#));
    assert!(!redacted.contains(&fake));
    let encoded = serde_json::to_vec(&description).unwrap();
    assert_eq!(
        serde_json::from_slice::<vmlab_hv_proto::MachineDescription>(&encoded).unwrap(),
        description
    );
}

#[test]
fn invalid_smc_sections_do_not_echo_supplied_values() {
    let fake = "FAKE".repeat(16);
    let mut unknown = serde_json::json!({"osk":fake});
    unknown
        .as_object_mut()
        .unwrap()
        .insert(fake.clone(), 0.into());
    for value in [serde_json::Value::String(fake.clone()), unknown] {
        let error = serde_json::from_value::<vmlab_hv_proto::machine::AppleSmc>(value)
            .unwrap_err()
            .to_string();
        assert!(!error.contains(&fake), "SMC input appeared in an error");
        assert!(error.contains("osk"));
    }
}

use serde::Serialize;
use serde::de::DeserializeOwned;
use vmlab_hv_proto::control::{
    Capability, ClientMsg, Command, ErrorCode, Event, Outcome, RunState, ServerMsg, ShutdownReason,
};
use vmlab_hv_proto::machine::{
    Accel, Arch, Audio, AudioDevice, Boot, Disk, DiskFormat, FsShare, GuestFiles,
    MachineDescription, Nic, NicAttachment, PciAddress, SerialPort,
};

/// Assert that `value` serializes to exactly `json` and parses back.
fn wire<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T, json: &str) {
    let encoded = serde_json::to_string(value).unwrap();
    assert_eq!(encoded, json, "wire shape changed");
    assert_eq!(&serde_json::from_str::<T>(json).unwrap(), value);
}

/// Assert that `value` survives a serialize/deserialize round trip.
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let encoded = serde_json::to_string(value).unwrap();
    assert_eq!(&serde_json::from_str::<T>(&encoded).unwrap(), value);
}

#[test]
fn nic_option_rom_wire() {
    let mut nic = Nic {
        model: Default::default(),
        rom: Some("/firmware/virtio-net.rom".into()),
        pci: None,
        mac: "52:54:00:12:34:56".into(),
        mtu: None,
        attachment: NicAttachment::Stream {
            socket: "/switch.sock".into(),
        },
    };
    wire(
        &nic,
        r#"{"rom":"/firmware/virtio-net.rom","mac":"52:54:00:12:34:56","mtu":null,"attachment":{"kind":"stream","socket":"/switch.sock"}}"#,
    );
    nic.rom = None;
    wire(
        &nic,
        r#"{"mac":"52:54:00:12:34:56","mtu":null,"attachment":{"kind":"stream","socket":"/switch.sock"}}"#,
    );
}

#[test]
fn fs_share_socket_and_path_are_alternatives() {
    use vmlab_hv_proto::machine::FsBacking;
    let socket = FsShare {
        pci: None,
        tag: "share0".into(),
        socket: Some("/run/vmlab/web-1/virtiofs.sock".into()),
        path: None,
        read_only: false,
    };
    wire(
        &socket,
        r#"{"tag":"share0","socket":"/run/vmlab/web-1/virtiofs.sock"}"#,
    );
    assert_eq!(
        socket.backing(),
        Some(FsBacking::Socket("/run/vmlab/web-1/virtiofs.sock".into()))
    );
    let path = FsShare {
        pci: Some(PciAddress {
            bus: 0,
            device: 5,
            function: 0,
        }),
        tag: "share0".into(),
        socket: None,
        path: Some("/srv/web-1".into()),
        read_only: false,
    };
    wire(
        &path,
        r#"{"pci":{"bus":0,"device":5,"function":0},"tag":"share0","path":"/srv/web-1"}"#,
    );
    assert_eq!(
        path.backing(),
        Some(FsBacking::Directory("/srv/web-1".into()))
    );
    // Both or neither leave the backing unresolved; the builder rejects them.
    let both = FsShare {
        socket: Some("/sock".into()),
        path: Some("/srv".into()),
        ..path.clone()
    };
    assert!(!both.read_only);
    assert_eq!(both.backing(), None);
    let neither = FsShare {
        socket: None,
        path: None,
        ..path
    };
    assert_eq!(neither.backing(), None);
}

/// `pit_ticks` stays off the wire at KVM's default, so a description written
/// before the field existed means what it meant, and `discard` is the one
/// other keyword.
#[test]
fn pit_ticks_defaults_to_replay_and_names_discard() {
    use vmlab_hv_proto::machine::PitTicks;
    let mut machine = sample_machine();
    assert_eq!(machine.pit_ticks, PitTicks::Replay);
    let mut json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("pit_ticks").is_none());
    let parsed: MachineDescription = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(parsed.pit_ticks, PitTicks::Replay);

    machine.pit_ticks = PitTicks::Discard;
    assert_eq!(
        serde_json::to_value(&machine).unwrap()["pit_ticks"],
        "discard"
    );
    json["pit_ticks"] = "replay".into();
    let parsed: MachineDescription = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(parsed.pit_ticks, PitTicks::Replay);
    json["pit_ticks"] = "catchup".into();
    assert!(serde_json::from_value::<MachineDescription>(json).is_err());
}

/// The type C port with a USB host on its cable (phase macos-m1 MC6p, card
/// #2813): off the wire when absent, so a description written before the
/// field means what it meant.
#[test]
fn apple_typec_host_stays_off_the_wire_when_absent() {
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_typec_host").is_none());
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed.apple_typec_host, None);

    machine.apple_typec_host = Some(1);
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["apple_typec_host"], serde_json::json!(1));
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
}

/// The PMP device name for the CLPC (phase macos-m1 MS5j, card #2915):
/// off the wire when absent, on the private wire when set, and never in a
/// redacted dump, a `Debug` or the snapshot digest's input. "ZZZ" is a
/// placeholder of ours, not the real name, which vmlab never ships.
#[test]
fn apple_pmp_clpc_name_is_a_secret_of_the_private_wire() {
    use vmlab_hv_proto::machine::ApplePmpName;
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_pmp_clpc_name").is_none());
    assert!(!machine.has_secrets());

    machine.apple_pmp_clpc_name = Some(ApplePmpName::new("ZZZ"));
    assert!(machine.has_secrets());
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["apple_pmp_clpc_name"], serde_json::json!("ZZZ"));
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
    assert_eq!(
        parsed.apple_pmp_clpc_name.as_ref().unwrap().bytes(),
        Some(*b"ZZZ")
    );

    let redacted = serde_json::to_string(&machine.redacted()).unwrap();
    assert!(!redacted.contains("ZZZ"), "{redacted}");
    assert!(!format!("{machine:?}").contains("ZZZ"));
    let mut unset = machine.clone();
    unset.apple_pmp_clpc_name = None;
    let mut other = machine.clone();
    other.apple_pmp_clpc_name = Some(ApplePmpName::new("YYY"));
    // The digest tells set from unset, and not one name from another.
    assert_eq!(machine.snapshot_digest(), other.snapshot_digest());
    assert_ne!(machine.snapshot_digest(), unset.snapshot_digest());

    for bad in ["ZZ", "ZZZZ", "Z\u{7f}Z", "Z\u{e9}"] {
        assert_eq!(ApplePmpName::new(bad).bytes(), None, "{bad:?}");
    }
}

/// Card #3267: the value of the display firmware is a secret of the private
/// wire, as the PMP device name is, and its form is checked. The numbers are
/// placeholders of ours, not the real value, which vmlab never ships.
#[test]
fn apple_dcp_interface_is_a_secret_of_the_private_wire() {
    use vmlab_hv_proto::machine::AppleDcpInterface;
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_dcp_interface").is_none());

    machine.apple_dcp_interface = Some(AppleDcpInterface::new("0x12345678"));
    assert!(machine.has_secrets());
    let json = serde_json::to_value(&machine).unwrap();
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
    let value = parsed.apple_dcp_interface.as_ref().unwrap();
    assert_eq!(value.number(), Some(0x1234_5678));

    let redacted = serde_json::to_string(&machine.redacted()).unwrap();
    assert!(!redacted.contains("12345678"), "{redacted}");
    assert!(!format!("{machine:?}").contains("12345678"));
    let mut unset = machine.clone();
    unset.apple_dcp_interface = None;
    let mut other = machine.clone();
    other.apple_dcp_interface = Some(AppleDcpInterface::new("1"));
    // The digest tells set from unset, and not one value from another.
    assert_eq!(machine.snapshot_digest(), other.snapshot_digest());
    assert_ne!(machine.snapshot_digest(), unset.snapshot_digest());

    for bad in ["", "0x", "123456789", "+1", "12 4", "xyz"] {
        assert_eq!(AppleDcpInterface::new(bad).number(), None, "{bad:?}");
    }
}

/// Card #3694: where the data for a session is, off the wire when unset, is
/// no part of the machine that a snapshot holds.
#[test]
fn the_files_of_the_sep_are_no_part_of_a_snapshot() {
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_sep_session").is_none());
    assert!(json.get("template_stores").is_none());
    let digest = machine.snapshot_digest();
    machine.apple_sep_state = Some("sep-state".into());
    machine.apple_sep_session = Some("sep-session".into());
    machine.template_stores = vec!["/var/lib/vmlab/templates".into()];
    let json = serde_json::to_value(&machine).unwrap();
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
    assert_eq!(machine.snapshot_digest(), digest);
}

/// An install for the whole machine has its version in the path of the
/// firmware. A snapshot restores after an update, and one from an install
/// in a home, which had one path for every version, does too.
#[test]
fn a_snapshot_survives_an_update_of_the_install() {
    let with_firmware_in = |folder: &str| {
        let mut machine = sample_machine();
        machine.boot = Boot::Kernel {
            kernel: format!("{folder}/x86_64/vmlinuz").into(),
            initrd: Some(format!("{folder}/x86_64/initramfs").into()),
            cmdline: "quiet".into(),
            dtb: None,
        };
        machine.nics[0].rom = Some(format!("{folder}/firmware/virtio-net.rom").into());
        machine
    };
    let home = "/home/ann/.local/share/vmlab/guest";
    let installed = |folder: &str| {
        let mut machine = with_firmware_in(folder);
        machine.guest_files = Some(GuestFiles {
            folder: folder.into(),
            digest_as: home.into(),
        });
        machine
    };
    let first = installed("/usr/local/lib/vmlab/1.0.0-aaaaaaaa/guest");
    let second = installed("/usr/local/lib/vmlab/1.1.0-bbbbbbbb/guest");
    assert_eq!(first.snapshot_digest(), second.snapshot_digest());
    let before = with_firmware_in(home);
    assert_eq!(first.snapshot_digest(), before.snapshot_digest());

    // A firmware of another place is another machine, as before.
    let mut other = second.clone();
    other.nics[0].rom = Some("/opt/virtio-net.rom".into());
    assert_ne!(other.snapshot_digest(), second.snapshot_digest());

    let json = serde_json::to_value(&before).unwrap();
    assert!(json.get("guest_files").is_none());
    let json = serde_json::to_value(&first).unwrap();
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, first);
}

/// The gate of that port on its USB 2.0 PHY (phase macos-m1 MC6q, card
/// #2840): off the wire when false.
#[test]
fn apple_usb2_phy_gate_stays_off_the_wire_when_false() {
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_usb2_phy_gate").is_none());
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert!(!parsed.apple_usb2_phy_gate);

    machine.apple_usb2_phy_gate = true;
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["apple_usb2_phy_gate"], serde_json::json!(true));
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
}

/// The gate of that port on its eUSB2 repeater (phase macos-m1 MC6s, card
/// #2857): off the wire when false.
#[test]
fn apple_usb2_repeater_gate_stays_off_the_wire_when_false() {
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_usb2_repeater_gate").is_none());

    machine.apple_usb2_repeater_gate = true;
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["apple_usb2_repeater_gate"], serde_json::json!(true));
    let parsed: MachineDescription = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, machine);
}

/// The EPIC endpoints of the display coprocessor (phase macos-m1, card
/// YC4): off the wire when empty, so a description written before the field
/// means what it meant, and each endpoint by the name of m1n1's tracer.
#[test]
fn apple_dcp_endpoints_stay_off_the_wire_when_empty_and_go_by_name() {
    use vmlab_hv_proto::machine::AppleDcpEndpoint;
    let mut machine = sample_machine();
    let json = serde_json::to_value(&machine).unwrap();
    assert!(json.get("apple_dcp_endpoints").is_none());
    let parsed: MachineDescription = serde_json::from_value(json.clone()).unwrap();
    assert!(parsed.apple_dcp_endpoints.is_empty());

    machine.apple_dcp_endpoints = AppleDcpEndpoint::ALL.to_vec();
    let json = serde_json::to_value(&machine).unwrap();
    let names: Vec<&str> = AppleDcpEndpoint::ALL.iter().map(|ep| ep.name()).collect();
    assert_eq!(json["apple_dcp_endpoints"], serde_json::json!(names));
    let parsed: MachineDescription = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(parsed, machine);
    // The numbers rise, none is one the model serves, and no two agree.
    let numbers: Vec<u8> = AppleDcpEndpoint::ALL.iter().map(|ep| ep.number()).collect();
    assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(
        numbers
            .iter()
            .all(|n| ![0x20, 0x23, 0x28, 0x37].contains(n))
    );

    // An endpoint the model serves itself, and a name of no endpoint.
    for name in ["system", "disp0", "dpavserv", "iomfb", "dcp"] {
        let mut json = json.clone();
        json["apple_dcp_endpoints"] = serde_json::json!([name]);
        assert!(serde_json::from_value::<MachineDescription>(json).is_err());
    }
}

fn sample_machine() -> MachineDescription {
    MachineDescription {
        virtual_display: None,
        window_display: None,
        fw_cfg: vec![],
        exit_on_reset: false,
        ksm: false,
        vfio: vec![],
        machine: Default::default(),
        cpu: Default::default(),
        gic: None,
        dcp_callbacks: Vec::new(),
        cpu_model: None,
        invtsc: false,
        tsc_khz: None,
        vmware_cpuid_freq: false,
        msr_policy: Default::default(),
        applesmc: None,
        usb_keyboard: false,
        smbios_type2: false,
        pit_ticks: Default::default(),
        floppy: None,
        balloon: None,
        apple_dcp_endpoints: Vec::new(),
        apple_typec_host: None,
        apple_usb2_phy_gate: false,
        apple_usb2_repeater_gate: false,
        apple_pmp_clpc_name: None,
        apple_dcp_interface: None,
        apple_sep_state: None,
        apple_sep_session: None,
        template_stores: Vec::new(),
        guest_files: None,
        serial_log_port: Default::default(),
        hyperv: vec![],
        display: None,
        tablet: None,
        usb: None,
        tpm: None,
        console_pci: None,
        ahci_pci: None,
        name: "web-1".to_owned(),
        arch: Arch::X86_64,
        accel: Accel::Kvm,
        vcpus: 2,
        memory_mib: 512,
        boot: Boot::Kernel {
            kernel: PathBuf::from("/boot/vmlinuz"),
            initrd: Some(PathBuf::from("/boot/initramfs")),
            cmdline: "console=ttyS0 quiet".to_owned(),
            dtb: None,
        },
        disks: vec![
            Disk {
                channel: None,
                unit: None,
                pci: None,
                bus: Default::default(),
                port: None,
                cdrom: false,
                id: "rootfs".to_owned(),
                path: Some(PathBuf::from("/var/lib/vmlab/web-1/rootfs.squashfs")),
                format: DiskFormat::Raw,
                read_only: true,
                vmstate: false,
                synced_by_maker: false,
            },
            Disk {
                channel: None,
                unit: None,
                pci: None,
                bus: Default::default(),
                port: None,
                cdrom: false,
                id: "scratch".to_owned(),
                path: Some(PathBuf::from("/var/lib/vmlab/web-1/scratch.qcow2")),
                format: DiskFormat::Qcow2,
                read_only: false,
                vmstate: true,
                synced_by_maker: false,
            },
        ],
        nics: vec![Nic {
            model: Default::default(),
            rom: None,
            pci: None,
            mac: "52:54:00:12:34:56".to_owned(),
            mtu: None,
            attachment: NicAttachment::Stream {
                socket: PathBuf::from("/run/vmlab/web-1/switch.sock"),
            },
        }],
        serial_log: PathBuf::from("/var/log/vmlab/web-1.serial.log"),
        ports: vec![SerialPort {
            transport: Default::default(),
            name: "vmlab.agent.0".to_owned(),
            socket: PathBuf::from("/run/vmlab/web-1/agent.sock"),
        }],
        shares: vec![FsShare {
            pci: None,
            tag: "share0".to_owned(),
            socket: Some(PathBuf::from("/run/vmlab/web-1/virtiofs.sock")),
            path: None,
            read_only: false,
        }],
        audio: Some(Audio {
            pci: None,
            device: AudioDevice::Hda,
            microphone: false,
            node_name: "vmlab.lab.web-1".to_owned(),
            node_description: "vmlab lab/web-1".to_owned(),
        }),
        rtc_base: Some("2026-10-30T00:00:00Z".to_owned()),
    }
}

#[test]
fn fw_cfg_sources_are_additive_and_strict() {
    use vmlab_hv_proto::machine::{FwCfgFile, FwCfgSource};
    let mut machine = sample_machine();
    let old = serde_json::to_value(&machine).unwrap();
    assert!(old.get("fw_cfg").is_none());
    assert!(
        serde_json::from_value::<MachineDescription>(old)
            .unwrap()
            .fw_cfg
            .is_empty()
    );
    machine.fw_cfg = vec![
        FwCfgFile {
            name: "opt/vmlab/gop-width".into(),
            source: FwCfgSource::Inline {
                bytes: b"1024".to_vec(),
            },
        },
        FwCfgFile {
            name: "bootsplash.jpg".into(),
            source: FwCfgSource::File {
                path: "/splash.jpg".into(),
            },
        },
    ];
    let value = serde_json::to_value(&machine).unwrap();
    assert_eq!(
        value["fw_cfg"][0],
        serde_json::json!({"name":"opt/vmlab/gop-width","source":{"kind":"inline","bytes":[49,48,50,52]}})
    );
    assert_eq!(
        serde_json::from_value::<MachineDescription>(value).unwrap(),
        machine
    );
    for source in [
        serde_json::json!({"kind":"inline","bytes":[256]}),
        serde_json::json!({"kind":"inline","bytes":[],"path":"/unexpected"}),
        serde_json::json!({"kind":"file"}),
        serde_json::json!({"kind":"unknown","bytes":[]}),
    ] {
        assert!(serde_json::from_value::<FwCfgSource>(source).is_err());
    }
}

#[test]
fn firmware_boot_menu_defaults_off_and_can_be_enabled() {
    let mut value =
        serde_json::json!({"kind":"firmware", "firmware":"seabios", "code":"/bios.bin"});
    let boot: Boot = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(
        boot,
        Boot::Firmware {
            boot_menu: false,
            ..
        }
    ));
    assert!(
        serde_json::to_value(boot)
            .unwrap()
            .get("boot_menu")
            .is_none()
    );
    value["boot_menu"] = true.into();
    let boot: Boot = serde_json::from_value(value).unwrap();
    assert!(matches!(
        boot,
        Boot::Firmware {
            boot_menu: true,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(boot).unwrap()["boot_menu"], true);
}

/// The DCP's callbacks (phase macos-m1, card YC2): absent is the default
/// and stays off the wire, and a list is the tags in their order.
#[test]
fn dcp_callbacks_default_to_none_and_keep_their_order() {
    let mut description = sample_machine();
    let mut value = serde_json::to_value(&description).unwrap();
    assert!(value.get("dcp_callbacks").is_none());
    assert!(
        serde_json::from_value::<MachineDescription>(value.clone())
            .unwrap()
            .dcp_callbacks
            .is_empty()
    );
    value["dcp_callbacks"] = serde_json::json!(["D111", "D120", "D000"]);
    let parsed: MachineDescription = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed.dcp_callbacks, ["D111", "D120", "D000"]);
    description.dcp_callbacks = parsed.dcp_callbacks.clone();
    assert_eq!(serde_json::to_value(&description).unwrap(), value);
    round_trip(&description);
}

#[test]
fn reset_defaults_to_in_place_and_exit_on_reset_is_explicit() {
    let description = sample_machine();
    let mut value = serde_json::to_value(&description).unwrap();
    assert!(value.get("exit_on_reset").is_none());
    assert!(
        !serde_json::from_value::<MachineDescription>(value.clone())
            .unwrap()
            .exit_on_reset
    );
    value["exit_on_reset"] = true.into();
    assert!(
        serde_json::from_value::<MachineDescription>(value)
            .unwrap()
            .exit_on_reset
    );
}

#[test]
fn vfio_assignment_wire_shape_and_omitted_default() {
    use vmlab_hv_proto::machine::{PciAddress, VfioDevice};
    let mut machine = sample_machine();
    assert!(
        serde_json::to_value(&machine)
            .unwrap()
            .get("vfio")
            .is_none()
    );
    machine.vfio.push(VfioDevice {
        host: "0000:65:00.0".into(),
        pci: PciAddress {
            bus: 0,
            device: 6,
            function: 0,
        },
    });
    let encoded = serde_json::to_value(&machine).unwrap();
    assert_eq!(
        encoded["vfio"],
        serde_json::json!([
            {"host": "0000:65:00.0", "pci": {"bus": 0, "device": 6, "function": 0}}
        ])
    );
    assert_eq!(
        serde_json::from_value::<MachineDescription>(encoded).unwrap(),
        machine
    );
}

#[test]
fn display_socket_paths_are_optional_and_pinned() {
    use vmlab_hv_proto::machine::{Display, DisplayDevice, PciAddress};
    wire(
        &Display {
            device: DisplayDevice::VirtioVga,
            gpu: None,
            vram_bytes: 4 << 30,
            render_node: None,
            render_device: None,
            pci: PciAddress {
                bus: 0,
                device: 4,
                function: 0,
            },
            rom: None,
            socket: Some("/run/vm/display.sock".into()),
            vnc_socket: Some("/run/vm/vnc.sock".into()),
        },
        r#"{"device":"virtio-vga","pci":{"bus":0,"device":4,"function":0},"rom":null,"socket":"/run/vm/display.sock","vnc_socket":"/run/vm/vnc.sock"}"#,
    );
    let old: Display = serde_json::from_str(
        r#"{"device":"std-vga","pci":{"bus":0,"device":4,"function":0},"rom":null}"#,
    )
    .unwrap();
    assert!(old.socket.is_none() && old.vnc_socket.is_none());
    assert_eq!(old.vram_bytes, 4 << 30);
    for size in [256 << 20, 4 << 30, 16 << 30, 256 << 30] {
        let mut display = old.clone();
        display.vram_bytes = size;
        let bytes = serde_json::to_vec(&display).unwrap();
        assert_eq!(serde_json::from_slice::<Display>(&bytes).unwrap(), display);
        assert!(vmlab_hv_proto::machine::validate_gpu_vram_bytes(size).is_ok());
    }
    for size in [0, 128 << 20, 3 << 30, 512 << 30, u64::MAX] {
        assert!(vmlab_hv_proto::machine::validate_gpu_vram_bytes(size).is_err());
    }
}

#[test]
fn accelerated_display_wire_is_explicit_and_backward_compatible() {
    use vmlab_hv_proto::machine::{Display, GpuMode};
    for mode in ["virgl", "venus"] {
        let json = format!(
            r#"{{"device":"virtio-vga","gpu":"{mode}","render_node":"/dev/dri/renderD130","pci":{{"bus":0,"device":4,"function":0}},"rom":null}}"#
        );
        let display: Display = serde_json::from_str(&json).unwrap();
        assert_eq!(
            display.gpu,
            Some(if mode == "virgl" {
                GpuMode::Virgl
            } else {
                GpuMode::Venus
            })
        );
        wire(&display, &json);
    }
}

/// The GPU of the Apple M1 (card GZ2 of phase asahi) on the wire: `agx`.
#[test]
fn the_agx_gpu_mode_is_agx_on_the_wire() {
    use vmlab_hv_proto::machine::{Display, GpuMode};
    let json = r#"{"device":"apple-boot-fb","gpu":"agx","render_node":"/dev/dri/renderD129","pci":{"bus":0,"device":0,"function":0},"rom":null}"#;
    let display: Display = serde_json::from_str(json).unwrap();
    assert_eq!(display.gpu, Some(GpuMode::Agx));
    wire(&display, json);
}

/// Card GZ11b of phase asahi: the software Vulkan of an `agx` GPU in place
/// of its render node is `"render_device": "software"`.
#[test]
fn the_software_render_device_is_software_on_the_wire() {
    use vmlab_hv_proto::machine::{Display, RenderDevice};
    let json = r#"{"device":"apple-boot-fb","gpu":"agx","render_device":"software","pci":{"bus":0,"device":0,"function":0},"rom":null}"#;
    let display: Display = serde_json::from_str(json).unwrap();
    assert_eq!(
        (display.render_node.as_ref(), display.render_device),
        (None, Some(RenderDevice::Software))
    );
    wire(&display, json);
}

#[test]
fn pinned_firmware_boot() {
    use vmlab_hv_proto::machine::FirmwareKind;
    wire(
        &Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: "/firmware/bios.bin".into(),
            vars: None,
            secure_boot: false,
            bootorder: vec!["/pci@i0cf8/scsi@2/disk@0,0".into()],
            sbi: None,
        },
        r#"{"kind":"firmware","firmware":"seabios","code":"/firmware/bios.bin","vars":null,"secure_boot":false,"bootorder":["/pci@i0cf8/scsi@2/disk@0,0"]}"#,
    );
    wire(
        &Boot::Firmware {
            firmware: FirmwareKind::Ovmf,
            boot_menu: false,
            code: "/firmware/OVMF_CODE.fd".into(),
            vars: Some("/vm/OVMF_VARS.fd".into()),
            secure_boot: true,
            bootorder: vec![],
            sbi: None,
        },
        r#"{"kind":"firmware","firmware":"ovmf","code":"/firmware/OVMF_CODE.fd","vars":"/vm/OVMF_VARS.fd","secure_boot":true,"bootorder":[]}"#,
    );
}

#[test]
fn q35_devices_and_policy_wire_contract() {
    wire(
        &Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: DiskBus::Ahci,
            port: Some(2),
            cdrom: true,
            id: "cdrom0".into(),
            path: None,
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        },
        r#"{"bus":"ahci","port":2,"cdrom":true,"id":"cdrom0","format":"raw","read_only":true,"vmstate":false}"#,
    );
    use vmlab_hv_proto::machine::*;
    wire(
        &PciAddress {
            bus: 0,
            device: 31,
            function: 2,
        },
        r#"{"bus":0,"device":31,"function":2}"#,
    );
    wire(
        &Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: DiskBus::Ahci,
            port: Some(3),
            cdrom: true,
            id: "installer".into(),
            path: Some("/install.iso".into()),
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        },
        r#"{"bus":"ahci","port":3,"cdrom":true,"id":"installer","path":"/install.iso","format":"raw","read_only":true,"vmstate":false}"#,
    );
    wire(
        &Display {
            device: DisplayDevice::StdVga,
            gpu: None,
            vram_bytes: 4 << 30,
            render_node: None,
            render_device: None,
            pci: PciAddress {
                bus: 0,
                device: 4,
                function: 0,
            },
            rom: None,
            socket: None,
            vnc_socket: None,
        },
        r#"{"device":"std-vga","pci":{"bus":0,"device":4,"function":0},"rom":null}"#,
    );
    wire(&CpuPolicy::Nested, r#""nested""#);
    wire(&Machine::Q35, r#""q35""#);
    wire(
        &vec![
            HyperV::Relaxed,
            HyperV::Vapic,
            HyperV::Spinlocks,
            HyperV::Vpindex,
            HyperV::Runtime,
            HyperV::Synic,
            HyperV::Stimer,
            HyperV::Reset,
            HyperV::Frequencies,
            HyperV::Reenlightenment,
            HyperV::Tlbflush,
            HyperV::Ipi,
            HyperV::Evmbcs,
        ],
        r#"["relaxed","vapic","spinlocks","vpindex","runtime","synic","stimer","reset","frequencies","reenlightenment","tlbflush","ipi","evmbcs"]"#,
    );
    let mut desc = sample_machine();
    desc.machine = Machine::Q35;
    desc.cpu = CpuPolicy::Nested;
    desc.tablet = Some(PciAddress {
        bus: 0,
        device: 5,
        function: 0,
    });
    desc.tpm = Some(Tpm {
        socket: "/vm/swtpm.sock".into(),
    });
    round_trip(&desc);
}

#[test]
fn pinned_client_hello() {
    wire(
        &ClientMsg::Hello { proto_version: 1 },
        r#"{"type":"hello","proto_version":1}"#,
    );
}

#[test]
fn pinned_client_requests() {
    wire(
        &ClientMsg::Request {
            id: 1,
            command: Command::Status,
        },
        r#"{"type":"request","id":1,"command":{"command":"status"}}"#,
    );
    wire(
        &ClientMsg::Request {
            id: 2,
            command: Command::SnapshotSave {
                name: "snap1".to_owned(),
            },
        },
        r#"{"type":"request","id":2,"command":{"command":"snapshot_save","name":"snap1"}}"#,
    );
}

#[test]
fn pinned_server_hello() {
    wire(
        &ServerMsg::Hello {
            proto_version: 1,
            hv_version: "0.1.0".to_owned(),
            capabilities: vec![Capability::Snapshots],
        },
        r#"{"type":"hello","proto_version":1,"hv_version":"0.1.0","capabilities":["snapshots"]}"#,
    );
}

#[test]
fn pinned_server_replies() {
    wire(
        &ServerMsg::Reply {
            id: 1,
            outcome: Outcome::Ok {
                status: Some(RunState::Running),
            },
        },
        r#"{"type":"reply","id":1,"outcome":"ok","status":"running"}"#,
    );
    // A result with nothing to carry omits the status key entirely.
    wire(
        &ServerMsg::Reply {
            id: 2,
            outcome: Outcome::Ok { status: None },
        },
        r#"{"type":"reply","id":2,"outcome":"ok"}"#,
    );
    wire(
        &ServerMsg::Reply {
            id: 3,
            outcome: Outcome::Error {
                code: ErrorCode::NoHandshake,
                message: "handshake required before requests".to_owned(),
            },
        },
        r#"{"type":"reply","id":3,"outcome":"error","code":"no_handshake","message":"handshake required before requests"}"#,
    );
}

#[test]
fn pinned_server_events() {
    wire(
        &ServerMsg::Event {
            event: Event::Shutdown {
                reason: ShutdownReason::GuestShutdown,
            },
        },
        r#"{"type":"event","event":"shutdown","reason":"guest_shutdown"}"#,
    );
    wire(
        &ServerMsg::Event {
            event: Event::Reset,
        },
        r#"{"type":"event","event":"reset"}"#,
    );
}

#[test]
fn pinned_handshake_rejection() {
    // The only id-less server error: a rejected handshake.
    wire(
        &ServerMsg::Error {
            code: ErrorCode::VersionMismatch,
            message: "client protocol version 2, server speaks 1".to_owned(),
        },
        r#"{"type":"error","code":"version_mismatch","message":"client protocol version 2, server speaks 1"}"#,
    );
}

#[test]
fn every_command_round_trips() {
    wire(
        &ClientMsg::Request {
            id: 7,
            command: Command::DeviceAdd {
                id: "usbhost-1-2".to_owned(),
                driver: "usb-host".to_owned(),
                bus: Some("usbx.0".to_owned()),
                hostbus: 1,
                hostaddr: 5,
                hostport: "2.4".to_owned(),
            },
        },
        r#"{"type":"request","id":7,"command":{"command":"device_add","id":"usbhost-1-2","driver":"usb-host","bus":"usbx.0","hostbus":1,"hostaddr":5,"hostport":"2.4"}}"#,
    );
    wire(
        &ClientMsg::Request {
            id: 8,
            command: Command::DeviceDel {
                id: "usbhost-1-2".to_owned(),
            },
        },
        r#"{"type":"request","id":8,"command":{"command":"device_del","id":"usbhost-1-2"}}"#,
    );
    wire(
        &ServerMsg::Event {
            event: Event::DeviceDeleted {
                id: "usbhost-1-2".to_owned(),
            },
        },
        r#"{"type":"event","event":"device_deleted","id":"usbhost-1-2"}"#,
    );
    wire(
        &ClientMsg::Request {
            id: 9,
            command: Command::EjectMedia {
                id: "cd0".to_owned(),
            },
        },
        r#"{"type":"request","id":9,"command":{"command":"eject_media","id":"cd0"}}"#,
    );
    wire(
        &ClientMsg::Request {
            id: 10,
            command: Command::ChangeMedia {
                id: "cd0".to_owned(),
                path: "/isos/next.iso".into(),
            },
        },
        r#"{"type":"request","id":10,"command":{"command":"change_media","id":"cd0","path":"/isos/next.iso"}}"#,
    );
    wire(&Capability::Media, r#""media""#);
    round_trip(&Command::Status);
    round_trip(&Command::Resume);
    round_trip(&Command::Pause);
    round_trip(&Command::Powerdown);
    round_trip(&Command::Quit);
    round_trip(&Command::SnapshotSave {
        name: "before-update".to_owned(),
    });
    round_trip(&Command::SnapshotLoad {
        name: "before-update".to_owned(),
    });
    round_trip(&Command::SnapshotDelete {
        name: "before-update".to_owned(),
    });
}

#[test]
fn every_outcome_round_trips() {
    round_trip(&Outcome::Ok { status: None });
    for status in [
        RunState::Paused,
        RunState::Running,
        RunState::Suspended,
        RunState::ShuttingDown,
    ] {
        round_trip(&Outcome::Ok {
            status: Some(status),
        });
    }
    for code in [
        ErrorCode::NoHandshake,
        ErrorCode::VersionMismatch,
        ErrorCode::InvalidState,
        ErrorCode::Unsupported,
        ErrorCode::SnapshotNotFound,
        ErrorCode::SnapshotIncompatible,
        ErrorCode::Internal,
    ] {
        round_trip(&code);
        round_trip(&Outcome::Error {
            code,
            message: "message".to_owned(),
        });
    }
}

#[test]
fn every_event_round_trips() {
    round_trip(&Event::Reset);
    round_trip(&Event::Stopped);
    round_trip(&Event::Resumed);
    round_trip(&Event::Suspend);
    round_trip(&Event::Wakeup);
    for reason in [
        ShutdownReason::GuestShutdown,
        ShutdownReason::GuestReset,
        ShutdownReason::HostRequest,
        ShutdownReason::GuestPanic,
    ] {
        round_trip(&Event::Shutdown { reason });
        round_trip(&reason);
    }
}

#[test]
fn every_capability_round_trips() {
    for capability in [
        Capability::Snapshots,
        Capability::Display,
        Capability::Input,
        Capability::Hotplug,
        Capability::Media,
    ] {
        round_trip(&capability);
    }
}

#[test]
fn every_run_state_round_trips() {
    for state in [
        RunState::Paused,
        RunState::Running,
        RunState::Suspended,
        RunState::ShuttingDown,
    ] {
        round_trip(&state);
    }
}

#[test]
fn every_client_message_round_trips() {
    round_trip(&ClientMsg::Hello { proto_version: 1 });
    round_trip(&ClientMsg::Hello {
        proto_version: u32::MAX,
    });
    round_trip(&ClientMsg::Request {
        id: 0,
        command: Command::Quit,
    });
    round_trip(&ClientMsg::Request {
        id: u64::MAX,
        command: Command::SnapshotLoad {
            name: "空".to_owned(),
        },
    });
}

#[test]
fn every_server_message_round_trips() {
    round_trip(&ServerMsg::Hello {
        proto_version: 1,
        hv_version: "0.1.0-nightly+abc".to_owned(),
        capabilities: vec![
            Capability::Snapshots,
            Capability::Display,
            Capability::Input,
            Capability::Hotplug,
        ],
    });
    round_trip(&ServerMsg::Reply {
        id: u64::MAX,
        outcome: Outcome::Error {
            code: ErrorCode::SnapshotIncompatible,
            message: "major version 2".to_owned(),
        },
    });
    round_trip(&ServerMsg::Event {
        event: Event::Wakeup,
    });
    round_trip(&ServerMsg::Error {
        code: ErrorCode::VersionMismatch,
        message: "no".to_owned(),
    });
}

#[test]
fn machine_description_round_trips() {
    round_trip(&sample_machine());
}

#[test]
fn pinned_machine_description() {
    wire(
        &sample_machine(),
        concat!(
            r#"{"name":"web-1","arch":"x86_64","accel":"kvm","vcpus":2,"memory_mib":512,"#,
            r#""boot":{"kind":"kernel","kernel":"/boot/vmlinuz","initrd":"/boot/initramfs","cmdline":"console=ttyS0 quiet"},"#,
            r#""disks":[{"id":"rootfs","path":"/var/lib/vmlab/web-1/rootfs.squashfs","format":"raw","read_only":true,"vmstate":false},"#,
            r#"{"id":"scratch","path":"/var/lib/vmlab/web-1/scratch.qcow2","format":"qcow2","read_only":false,"vmstate":true}],"#,
            r#""nics":[{"mac":"52:54:00:12:34:56","mtu":null,"attachment":{"kind":"stream","socket":"/run/vmlab/web-1/switch.sock"}}],"#,
            r#""serial_log":"/var/log/vmlab/web-1.serial.log","#,
            r#""ports":[{"name":"vmlab.agent.0","socket":"/run/vmlab/web-1/agent.sock"}],"#,
            r#""shares":[{"tag":"share0","socket":"/run/vmlab/web-1/virtiofs.sock"}],"#,
            r#""audio":{"device":"hda","microphone":false,"node_name":"vmlab.lab.web-1","node_description":"vmlab lab/web-1"},"#,
            r#""rtc_base":"2026-10-30T00:00:00Z"}"#
        ),
    );
}

#[test]
fn machine_description_defaults_apply() {
    // What vmlab may omit: empty optional collections and a null RTC base.
    let json = concat!(
        r#"{"name":"min","arch":"x86_64","accel":"kvm","vcpus":1,"memory_mib":128,"#,
        r#""boot":{"kind":"kernel","kernel":"/k","initrd":null,"cmdline":""},"#,
        r#""disks":[],"nics":[],"serial_log":"/log","#,
        r#""ports":[]}"#
    );
    let machine: MachineDescription = serde_json::from_str(json).unwrap();
    assert!(machine.shares.is_empty());
    assert!(machine.rtc_base.is_none());
    round_trip(&machine);
}

#[test]
fn machine_description_without_audio_omits_the_section() {
    // The audio section is optional: absent means the machine has no audio.
    let json = concat!(
        r#"{"name":"min","arch":"x86_64","accel":"kvm","vcpus":1,"memory_mib":128,"#,
        r#""boot":{"kind":"kernel","kernel":"/k","initrd":null,"cmdline":""},"#,
        r#""disks":[],"nics":[],"serial_log":"/log","#,
        r#""ports":[]}"#
    );
    let machine: MachineDescription = serde_json::from_str(json).unwrap();
    assert_eq!(machine.audio, None);
    assert!(!serde_json::to_string(&machine).unwrap().contains("audio"));
}

#[test]
fn audio_microphone_defaults_to_off() {
    let json = r#"{"device":"virtio_snd","node_name":"vmlab.lab.web-1","node_description":"vmlab lab/web-1"}"#;
    assert_eq!(
        serde_json::from_str::<Audio>(json).unwrap(),
        Audio {
            pci: None,
            device: AudioDevice::VirtioSnd,
            microphone: false,
            node_name: "vmlab.lab.web-1".to_owned(),
            node_description: "vmlab lab/web-1".to_owned(),
        }
    );
}

/// The sound card of the Apple M1 machine (card #3429).
#[test]
fn the_usb_sound_device_has_its_name_on_the_wire() {
    wire(&AudioDevice::Usb, "\"usb\"");
}

#[test]
fn audio_section_rejects_unknown_fields() {
    let json =
        r#"{"device":"hda","microphone":true,"node_name":"n","node_description":"d","sink":"x"}"#;
    assert!(serde_json::from_str::<Audio>(json).is_err());
}

#[test]
fn machine_description_rejects_unknown_fields() {
    let json = concat!(
        r#"{"name":"min","arch":"x86_64","accel":"kvm","vcpus":1,"memory_mib":128,"#,
        r#""boot":{"kind":"kernel","kernel":"/k","initrd":null,"cmdline":""},"#,
        r#""disks":[],"nics":[],"serial_log":"/log","ports":[],"qemu_args":[]}"#
    );
    assert!(serde_json::from_str::<MachineDescription>(json).is_err());
}
