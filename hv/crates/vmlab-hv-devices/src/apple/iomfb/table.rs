//! The whole IOMFB table of 13.5 (phase macos-m1, card YC1 of MC16): every
//! call of the AP and every callback of the DCP that a text names, with the
//! object of the firmware that owns it and the lengths of its input and its
//! output.
//!
//! Source: T2, m1n1 v1.9.9 (MIT), `proxyclient/m1n1/fw/dcp/ipc.py` at its
//! version 13.5: the tags, the names as that file writes them, and the
//! sizes of the argument layouts it declares, computed by loading the
//! module. Read for facts, nothing copied. The file pads each side of a
//! packet to four bytes, so a length here is a multiple of four.
//!
//! The table names and measures. It gives no meaning: the model's answers
//! are in `iomfb.rs`, and a call that is here and has no answer there gets
//! zeros and a log line with its name (KX1).

/// The object of the firmware that owns a method, as T2 groups them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    /// `UPPipeAP_H13P`.
    UpPipeAp,
    /// `UnifiedPipeline2`.
    UnifiedPipeline2,
    /// `UPPipe2`.
    UpPipe2,
    /// `IOMobileFramebufferAP`.
    Framebuffer,
    /// `ServiceRelay`.
    ServiceRelay,
    /// `PropRelay`.
    PropRelay,
    /// `MemDescRelay`.
    MemDescRelay,
}

/// One call (`A`) or callback (`D`) of the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Method {
    pub tag: &'static str,
    pub name: &'static str,
    pub object: Object,
    /// The length of the input, in bytes.
    pub input: u32,
    /// The length of the output, in bytes.
    pub output: u32,
}

impl Method {
    /// A call of the AP: its tag starts with `A`.
    pub fn is_call(&self) -> bool {
        self.tag.starts_with('A')
    }

    /// Whether a packet's lengths are the table's.
    pub fn agrees(&self, input: u64, output: u64) -> bool {
        u64::from(self.input) == input && u64::from(self.output) == output
    }
}

/// How many calls and callbacks T2 names at 13.5.
pub const CALLS: usize = 53;
pub const CALLBACKS: usize = 74;

/// A row of the table: the tag, the name, the object, the length of the
/// input and the length of the output.
type Row = (&'static str, &'static str, Object, u32, u32);

use Object::{
    Framebuffer as Fb, MemDescRelay as Mem, PropRelay as Prop, ServiceRelay as Srv,
    UnifiedPipeline2 as Up2, UpPipe2 as Pipe2, UpPipeAp as PipeAp,
};

#[rustfmt::skip]
const ROWS: [Row; CALLS + CALLBACKS] = [
    ("A000", "late_init_signal", PipeAp, 0x4, 0x4),
    ("A029", "setup_video_limits", PipeAp, 0x0, 0x0),
    ("A034", "update_notify_clients_dcp", PipeAp, 0x68, 0x0),
    ("A035", "is_hilo", PipeAp, 0x0, 0x4),
    ("A036", "apt_supported", PipeAp, 0x0, 0x4),
    ("A037", "get_dfb_info", PipeAp, 0x2c, 0x2c),
    ("A038", "get_dfb_compression_info", PipeAp, 0x8, 0x8),
    ("A102", "test_control", Pipe2, 0xc, 0x8),
    ("A103", "get_config_frame_size", Pipe2, 0xc, 0x8),
    ("A104", "set_config_frame_size", Pipe2, 0x8, 0x0),
    ("A105", "program_config_frame_size", Pipe2, 0x0, 0x0),
    ("A130", "init_ca_pmu", Pipe2, 0x0, 0x4),
    ("A131", "pmu_service_matched", Pipe2, 0x0, 0x4),
    ("A132", "backlight_service_matched", Pipe2, 0x0, 0x4),
    ("A352", "applyProperty", Up2, 0x8, 0x4),
    ("A353", "get_system_type", Up2, 0x0, 0x4),
    ("A373", "set_create_DFB", Up2, 0x0, 0x0),
    ("A374", "vi_set_temperature_hint", Up2, 0x0, 0x4),
    ("A401", "start_signal", Fb, 0x0, 0x4),
    ("A407", "swap_start", Fb, 0x18, 0x18),
    ("A408", "swap_submit_dcp", Fb, 0x1884, 0xc),
    ("A410", "set_display_device", Fb, 0x4, 0x4),
    ("A411", "is_main_display", Fb, 0x0, 0x4),
    ("A412", "set_digital_out_mode", Fb, 0x8, 0x4),
    ("A413", "get_digital_out_state", Fb, 0x8, 0x8),
    ("A414", "get_display_area", Fb, 0xc, 0xc),
    ("A419", "get_gamma_table", Fb, 0xc10, 0xc10),
    ("A422", "set_matrix", Fb, 0x50, 0x4),
    ("A423", "set_contrast", Fb, 0x8, 0x8),
    ("A426", "get_color_remap_mode", Fb, 0x8, 0x8),
    ("A427", "setBrightnessCorrection", Fb, 0x4, 0x4),
    ("A437", "set_block_dcp", Fb, 0x106c, 0x4),
    ("A438", "get_block_dcp", Fb, 0x5c, 0x1004),
    ("A440", "swap_set_color_matrix", Fb, 0x84, 0x7c),
    ("A441", "set_parameter_dcp", Fb, 0x28, 0x4),
    ("A442", "display_width", Fb, 0x0, 0x4),
    ("A443", "display_height", Fb, 0x0, 0x4),
    ("A444", "get_display_size", Fb, 0x4, 0x8),
    ("A445", "do_create_default_frame_buffer", Fb, 0x0, 0x4),
    ("A446", "printRegs", Fb, 0x0, 0x0),
    ("A449", "enable_disable_video_power_savings", Fb, 0x4, 0x4),
    ("A456", "first_client_open", Fb, 0x0, 0x0),
    ("A457", "last_client_close_dcp", Fb, 0x4, 0x4),
    ("A458", "writeDebugInfo", Fb, 0x8, 0x4),
    ("A459", "flush_debug_flags", Fb, 0x4, 0x0),
    ("A460", "io_fence_notify", Fb, 0x14, 0x4),
    ("A463", "setDisplayRefreshProperties", Fb, 0x0, 0x4),
    ("A466", "flush_supportsPower", Fb, 0x4, 0x0),
    ("A467", "abort_swaps_dcp", Fb, 0x14, 0x14),
    ("A468", "remove_gain_maps", Fb, 0x14, 0x14),
    ("A470", "update_dfb", Fb, 0x230, 0x4),
    ("A472", "setPowerState", Fb, 0xc, 0x8),
    ("A473", "isKeepOnScreen", Fb, 0x0, 0x4),
    ("D000", "did_boot_signal", PipeAp, 0x0, 0x4),
    ("D001", "did_power_on_signal", PipeAp, 0x0, 0x4),
    ("D002", "will_power_off_signal", PipeAp, 0x0, 0x0),
    ("D003", "rt_bandwidth_setup_ap", PipeAp, 0x4, 0x3c),
    ("D006", "set_frame_sync_props", PipeAp, 0x20, 0x1c),
    ("D100", "match_pmu_service", Up2, 0x0, 0x0),
    ("D101", "UNK_get_some_field", Up2, 0x0, 0x4),
    ("D102", "set_number_property", Up2, 0x44, 0x0),
    ("D103", "trigger_user_cal_loader", Up2, 0x0, 0x0),
    ("D104", "set_boolean_property", Up2, 0x44, 0x0),
    ("D107", "removeProperty", Up2, 0x40, 0x0),
    ("D108", "create_provider_service", Up2, 0x0, 0x4),
    ("D109", "create_product_service", Up2, 0x0, 0x4),
    ("D110", "create_PMU_service", Up2, 0x0, 0x4),
    ("D111", "create_iomfb_service", Up2, 0x0, 0x4),
    ("D112", "create_backlight_service", Up2, 0x0, 0x4),
    ("D113", "create_nvram_service", Up2, 0x0, 0x4),
    ("D114", "get_tiling_state", Up2, 0x10, 0x8),
    ("D115", "set_tiling_state", Up2, 0x10, 0x4),
    ("D116", "set_idle_caching_state_ap", Up2, 0x8, 0x0),
    ("D120", "start_hardware_boot", Up2, 0x0, 0x4),
    ("D121", "is_dark_boot", Up2, 0x0, 0x4),
    ("D122", "is_waking_from_hibernate", Up2, 0x0, 0x4),
    ("D124", "read_edt_data", Up2, 0x64, 0x24),
    ("D126", "setDCPAVPropStart", Up2, 0x4, 0x4),
    ("D127", "setDCPAVPropChunk", Up2, 0x1008, 0x4),
    ("D128", "setDCPAVPropEnd", Up2, 0x40, 0x4),
    ("D129", "allocate_badwidth", Up2, 0x1c, 0x14),
    ("D201", "map_buf", Pipe2, 0xc, 0x14),
    ("D202", "unmap_buf", Pipe2, 0x1c, 0x0),
    ("D206", "match_pmu_service_2", Pipe2, 0x0, 0x4),
    ("D207", "match_backlight_service", Pipe2, 0x0, 0x4),
    ("D208", "update_backlight_factor_prop", Pipe2, 0x4, 0x0),
    ("D209", "get_calendar_time_ms", Pipe2, 0x0, 0x8),
    ("D300", "pr_publish", Prop, 0x10, 0x0),
    ("D400", "get_property", Srv, 0x4c, 0x204),
    ("D401", "sr_get_uint_prop", Srv, 0x50, 0xc),
    ("D404", "sr_set_uint_prop", Srv, 0x48, 0x0),
    ("D406", "set_fx_prop", Srv, 0x48, 0x0),
    ("D408", "sr_getClockFrequency", Srv, 0x8, 0x8),
    ("D411", "sr_mapDeviceMemoryWithIndex", Srv, 0x10, 0x1c),
    ("D413", "sr_setProperty_dict", Srv, 0x1048, 0x4),
    ("D414", "sr_setProperty_int", Srv, 0x50, 0x4),
    ("D415", "sr_setProperty_bool", Srv, 0x4c, 0x4),
    ("D451", "allocate_buffer", Mem, 0x14, 0x1c),
    ("D452", "map_physical", Mem, 0x18, 0x14),
    ("D453", "withAddressRange", Mem, 0x20, 0x10),
    ("D454", "prepare", Mem, 0x8, 0x4),
    ("D455", "complete", Mem, 0x8, 0x4),
    ("D456", "release_descriptor", Mem, 0x4, 0x4),
    ("D552", "setProperty_dict", Fb, 0x1044, 0x4),
    ("D561", "setProperty_dict", Fb, 0x1044, 0x4),
    ("D563", "setProperty_int", Fb, 0x4c, 0x4),
    ("D565", "setProperty_bool", Fb, 0x48, 0x4),
    ("D567", "setProperty_str", Fb, 0x80, 0x4),
    ("D574", "powerUpDART", Fb, 0x4, 0x4),
    ("D575", "get_dot_pitch", Fb, 0x4, 0x8),
    ("D576", "hotPlug_notify_gated", Fb, 0x54, 0x4c),
    ("D577", "powerstate_notify", Fb, 0x4, 0x0),
    ("D578", "idle_fence_create", Fb, 0x4, 0x4),
    ("D579", "idle_fence_complete", Fb, 0x0, 0x0),
    ("D581", "swap_complete_head_of_line", Fb, 0xc, 0x0),
    ("D582", "create_default_fb_surface", Fb, 0x8, 0x4),
    ("D583", "serializeDebugInfoCb", Fb, 0x18, 0x4),
    ("D584", "clear_default_surface", Fb, 0x0, 0x0),
    ("D588", "resize_default_fb_surface_gated", Fb, 0x0, 0x0),
    ("D589", "swap_complete_ap_gated", Fb, 0x6f0, 0x0),
    ("D591", "swap_complete_intent_gated", Fb, 0x14, 0x0),
    ("D592", "abort_swap_ap_gated", Fb, 0x4, 0x0),
    ("D593", "enable_backlight_message_ap_gated", Fb, 0x4, 0x0),
    ("D594", "setSystemConsoleMode", Fb, 0x4, 0x0),
    ("D596", "isDFBAllocated", Fb, 0x0, 0x4),
    ("D597", "preserveContents", Fb, 0x0, 0x4),
    ("D598", "find_swap_function_gated", Fb, 0x0, 0x0),
];

/// The methods of 13.5, the calls first, each half in the order of its
/// tags.
pub static METHODS: [Method; CALLS + CALLBACKS] = methods(ROWS);

const fn methods<const N: usize>(rows: [Row; N]) -> [Method; N] {
    let mut methods = [Method {
        tag: "",
        name: "",
        object: PipeAp,
        input: 0,
        output: 0,
    }; N];
    let mut n = 0;
    while n < N {
        let (tag, name, object, input, output) = rows[n];
        methods[n] = Method {
            tag,
            name,
            object,
            input,
            output,
        };
        n += 1;
    }
    methods
}

/// The methods of 27.3.1 (card #3267), by the names of 13.5: those that our
/// boots have shown (mark TR), a call by the lengths that the driver sent and a
/// callback by the driver's answer to it. A call that is not here is answered
/// with zeros, and a warning names it.
#[rustfmt::skip]
pub static METHODS_27_3_1: [Method; 58] = methods([
    ("A000", "late_init_signal", PipeAp, 0x4, 0x4),
    ("A027", "setup_video_limits", PipeAp, 0x0, 0x0),
    ("A103", "get_config_frame_size", Pipe2, 0xc, 0x8),
    ("A104", "set_config_frame_size", Pipe2, 0x8, 0x0),
    ("A105", "program_config_frame_size", Pipe2, 0x0, 0x0),
    ("A136", "pmu_service_matched", Pipe2, 0x0, 0x4),
    ("A390", "set_create_DFB", Up2, 0x0, 0x0),
    ("A451", "start_signal", Fb, 0x0, 0x4),
    ("A456", "swap_start", Fb, 0x10, 0x8),
    ("A457", "swap_submit_dcp", Fb, 0x1e80, 0xc),
    ("A461", "set_display_device", Fb, 0x4, 0x4),
    ("A462", "is_main_display", Fb, 0x0, 0x4),
    ("A463", "set_digital_out_mode", Fb, 0x8, 0x4),
    ("A464", "get_digital_out_state", Fb, 0x8, 0x8),
    ("A503", "get_display_size", Fb, 0x4, 0x8),
    ("A504", "do_create_default_frame_buffer", Fb, 0x0, 0x4),
    ("A516", "first_client_open", Fb, 0x0, 0x0),
    ("A517", "last_client_close_dcp", Fb, 0x4, 0x4),
    ("A520", "io_fence_notify", Fb, 0x14, 0x4),
    ("A526", "setDisplayRefreshProperties", Fb, 0x0, 0x4),
    ("A529", "flush_supportsPower", Fb, 0x4, 0x0),
    ("A531", "abort_swaps_dcp", Fb, 0xc, 0xc),
    ("A532", "remove_gain_maps", Fb, 0xc, 0xc),
    ("A535", "setPowerState", Fb, 0x10, 0x8),
    ("A536", "isKeepOnScreen", Fb, 0x0, 0x4),
    ("D100", "match_pmu_service", Up2, 0x0, 0x4),
    ("D102", "set_number_property", Up2, 0x44, 0x0),
    ("D104", "set_boolean_property", Up2, 0x44, 0x0),
    ("D106", "removeProperty", Up2, 0x40, 0x0),
    ("D107", "create_provider_service", Up2, 0x0, 0x4),
    ("D108", "create_product_service", Up2, 0x0, 0x4),
    ("D109", "create_PMU_service", Up2, 0x0, 0x4),
    ("D110", "create_iomfb_service", Up2, 0x0, 0x4),
    ("D111", "create_backlight_service", Up2, 0x0, 0x4),
    ("D112", "create_nvram_service", Up2, 0x0, 0x4),
    ("D120", "start_hardware_boot", Up2, 0x0, 0x4),
    ("D121", "is_dark_boot", Up2, 0x0, 0x4),
    ("D122", "is_waking_from_hibernate", Up2, 0x0, 0x4),
    ("D126", "setDCPAVPropStart", Up2, 0x4, 0x4),
    ("D127", "setDCPAVPropChunk", Up2, 0x1008, 0x4),
    ("D128", "setDCPAVPropEnd", Up2, 0x40, 0x4),
    ("D206", "match_pmu_service_2", Pipe2, 0x0, 0x4),
    ("D207", "match_backlight_service", Pipe2, 0x0, 0x4),
    ("D300", "pr_publish", Prop, 0x10, 0x0),
    ("D404", "sr_set_uint_prop", Srv, 0x48, 0x0),
    ("D406", "set_fx_prop", Srv, 0x48, 0x0),
    ("D413", "sr_setProperty_dict", Srv, 0x1048, 0x4),
    ("D414", "sr_setProperty_int", Srv, 0x50, 0x4),
    ("D415", "sr_setProperty_bool", Srv, 0x4c, 0x4),
    ("D552", "setProperty_dict", Fb, 0x1044, 0x4),
    ("D561", "setProperty_dict", Fb, 0x1044, 0x4),
    ("D563", "setProperty_int", Fb, 0x4c, 0x4),
    ("D565", "setProperty_bool", Fb, 0x48, 0x4),
    ("D567", "setProperty_str", Fb, 0x80, 0x4),
    ("D572", "powerUpDART", Fb, 0x4, 0x4),
    ("D575", "hotPlug_notify_gated", Fb, 0x58, 0x4c),
    ("D576", "powerstate_notify", Fb, 0x4, 0x0),
    ("D594", "swap_complete_ap_gated", Fb, 0x730, 0x0),
]);
