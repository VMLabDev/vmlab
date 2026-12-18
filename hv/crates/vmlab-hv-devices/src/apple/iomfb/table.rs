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

const fn m(
    tag: &'static str,
    name: &'static str,
    object: Object,
    input: u32,
    output: u32,
) -> Method {
    Method {
        tag,
        name,
        object,
        input,
        output,
    }
}

/// How many calls and callbacks T2 names at 13.5.
pub const CALLS: usize = 53;
pub const CALLBACKS: usize = 74;

/// The methods of 13.5, the calls first, each half in the order of its
/// tags.
pub const METHODS: [Method; CALLS + CALLBACKS] = [
    m("A000", "late_init_signal", Object::UpPipeAp, 0x4, 0x4),
    m("A029", "setup_video_limits", Object::UpPipeAp, 0x0, 0x0),
    m("A034", "update_notify_clients_dcp", Object::UpPipeAp, 0x68, 0x0),
    m("A035", "is_hilo", Object::UpPipeAp, 0x0, 0x4),
    m("A036", "apt_supported", Object::UpPipeAp, 0x0, 0x4),
    m("A037", "get_dfb_info", Object::UpPipeAp, 0x2c, 0x2c),
    m("A038", "get_dfb_compression_info", Object::UpPipeAp, 0x8, 0x8),
    m("A102", "test_control", Object::UpPipe2, 0xc, 0x8),
    m("A103", "get_config_frame_size", Object::UpPipe2, 0xc, 0x8),
    m("A104", "set_config_frame_size", Object::UpPipe2, 0x8, 0x0),
    m("A105", "program_config_frame_size", Object::UpPipe2, 0x0, 0x0),
    m("A130", "init_ca_pmu", Object::UpPipe2, 0x0, 0x4),
    m("A131", "pmu_service_matched", Object::UpPipe2, 0x0, 0x4),
    m("A132", "backlight_service_matched", Object::UpPipe2, 0x0, 0x4),
    m("A352", "applyProperty", Object::UnifiedPipeline2, 0x8, 0x4),
    m("A353", "get_system_type", Object::UnifiedPipeline2, 0x0, 0x4),
    m("A373", "set_create_DFB", Object::UnifiedPipeline2, 0x0, 0x0),
    m("A374", "vi_set_temperature_hint", Object::UnifiedPipeline2, 0x0, 0x4),
    m("A401", "start_signal", Object::Framebuffer, 0x0, 0x4),
    m("A407", "swap_start", Object::Framebuffer, 0x18, 0x18),
    m("A408", "swap_submit_dcp", Object::Framebuffer, 0x1884, 0xc),
    m("A410", "set_display_device", Object::Framebuffer, 0x4, 0x4),
    m("A411", "is_main_display", Object::Framebuffer, 0x0, 0x4),
    m("A412", "set_digital_out_mode", Object::Framebuffer, 0x8, 0x4),
    m("A413", "get_digital_out_state", Object::Framebuffer, 0x8, 0x8),
    m("A414", "get_display_area", Object::Framebuffer, 0xc, 0xc),
    m("A419", "get_gamma_table", Object::Framebuffer, 0xc10, 0xc10),
    m("A422", "set_matrix", Object::Framebuffer, 0x50, 0x4),
    m("A423", "set_contrast", Object::Framebuffer, 0x8, 0x8),
    m("A426", "get_color_remap_mode", Object::Framebuffer, 0x8, 0x8),
    m("A427", "setBrightnessCorrection", Object::Framebuffer, 0x4, 0x4),
    m("A437", "set_block_dcp", Object::Framebuffer, 0x106c, 0x4),
    m("A438", "get_block_dcp", Object::Framebuffer, 0x5c, 0x1004),
    m("A440", "swap_set_color_matrix", Object::Framebuffer, 0x84, 0x7c),
    m("A441", "set_parameter_dcp", Object::Framebuffer, 0x28, 0x4),
    m("A442", "display_width", Object::Framebuffer, 0x0, 0x4),
    m("A443", "display_height", Object::Framebuffer, 0x0, 0x4),
    m("A444", "get_display_size", Object::Framebuffer, 0x4, 0x8),
    m("A445", "do_create_default_frame_buffer", Object::Framebuffer, 0x0, 0x4),
    m("A446", "printRegs", Object::Framebuffer, 0x0, 0x0),
    m("A449", "enable_disable_video_power_savings", Object::Framebuffer, 0x4, 0x4),
    m("A456", "first_client_open", Object::Framebuffer, 0x0, 0x0),
    m("A457", "last_client_close_dcp", Object::Framebuffer, 0x4, 0x4),
    m("A458", "writeDebugInfo", Object::Framebuffer, 0x8, 0x4),
    m("A459", "flush_debug_flags", Object::Framebuffer, 0x4, 0x0),
    m("A460", "io_fence_notify", Object::Framebuffer, 0x14, 0x4),
    m("A463", "setDisplayRefreshProperties", Object::Framebuffer, 0x0, 0x4),
    m("A466", "flush_supportsPower", Object::Framebuffer, 0x4, 0x0),
    m("A467", "abort_swaps_dcp", Object::Framebuffer, 0x14, 0x14),
    m("A468", "remove_gain_maps", Object::Framebuffer, 0x14, 0x14),
    m("A470", "update_dfb", Object::Framebuffer, 0x230, 0x4),
    m("A472", "setPowerState", Object::Framebuffer, 0xc, 0x8),
    m("A473", "isKeepOnScreen", Object::Framebuffer, 0x0, 0x4),
    m("D000", "did_boot_signal", Object::UpPipeAp, 0x0, 0x4),
    m("D001", "did_power_on_signal", Object::UpPipeAp, 0x0, 0x4),
    m("D002", "will_power_off_signal", Object::UpPipeAp, 0x0, 0x0),
    m("D003", "rt_bandwidth_setup_ap", Object::UpPipeAp, 0x4, 0x3c),
    m("D006", "set_frame_sync_props", Object::UpPipeAp, 0x20, 0x1c),
    m("D100", "match_pmu_service", Object::UnifiedPipeline2, 0x0, 0x0),
    m("D101", "UNK_get_some_field", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D102", "set_number_property", Object::UnifiedPipeline2, 0x44, 0x0),
    m("D103", "trigger_user_cal_loader", Object::UnifiedPipeline2, 0x0, 0x0),
    m("D104", "set_boolean_property", Object::UnifiedPipeline2, 0x44, 0x0),
    m("D107", "removeProperty", Object::UnifiedPipeline2, 0x40, 0x0),
    m("D108", "create_provider_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D109", "create_product_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D110", "create_PMU_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D111", "create_iomfb_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D112", "create_backlight_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D113", "create_nvram_service", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D114", "get_tiling_state", Object::UnifiedPipeline2, 0x10, 0x8),
    m("D115", "set_tiling_state", Object::UnifiedPipeline2, 0x10, 0x4),
    m("D116", "set_idle_caching_state_ap", Object::UnifiedPipeline2, 0x8, 0x0),
    m("D120", "start_hardware_boot", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D121", "is_dark_boot", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D122", "is_waking_from_hibernate", Object::UnifiedPipeline2, 0x0, 0x4),
    m("D124", "read_edt_data", Object::UnifiedPipeline2, 0x64, 0x24),
    m("D126", "setDCPAVPropStart", Object::UnifiedPipeline2, 0x4, 0x4),
    m("D127", "setDCPAVPropChunk", Object::UnifiedPipeline2, 0x1008, 0x4),
    m("D128", "setDCPAVPropEnd", Object::UnifiedPipeline2, 0x40, 0x4),
    m("D129", "allocate_badwidth", Object::UnifiedPipeline2, 0x1c, 0x14),
    m("D201", "map_buf", Object::UpPipe2, 0xc, 0x14),
    m("D202", "unmap_buf", Object::UpPipe2, 0x1c, 0x0),
    m("D206", "match_pmu_service_2", Object::UpPipe2, 0x0, 0x4),
    m("D207", "match_backlight_service", Object::UpPipe2, 0x0, 0x4),
    m("D208", "update_backlight_factor_prop", Object::UpPipe2, 0x4, 0x0),
    m("D209", "get_calendar_time_ms", Object::UpPipe2, 0x0, 0x8),
    m("D300", "pr_publish", Object::PropRelay, 0x10, 0x0),
    m("D400", "get_property", Object::ServiceRelay, 0x4c, 0x204),
    m("D401", "sr_get_uint_prop", Object::ServiceRelay, 0x50, 0xc),
    m("D404", "sr_set_uint_prop", Object::ServiceRelay, 0x48, 0x0),
    m("D406", "set_fx_prop", Object::ServiceRelay, 0x48, 0x0),
    m("D408", "sr_getClockFrequency", Object::ServiceRelay, 0x8, 0x8),
    m("D411", "sr_mapDeviceMemoryWithIndex", Object::ServiceRelay, 0x10, 0x1c),
    m("D413", "sr_setProperty_dict", Object::ServiceRelay, 0x1048, 0x4),
    m("D414", "sr_setProperty_int", Object::ServiceRelay, 0x50, 0x4),
    m("D415", "sr_setProperty_bool", Object::ServiceRelay, 0x4c, 0x4),
    m("D451", "allocate_buffer", Object::MemDescRelay, 0x14, 0x1c),
    m("D452", "map_physical", Object::MemDescRelay, 0x18, 0x14),
    m("D453", "withAddressRange", Object::MemDescRelay, 0x20, 0x10),
    m("D454", "prepare", Object::MemDescRelay, 0x8, 0x4),
    m("D455", "complete", Object::MemDescRelay, 0x8, 0x4),
    m("D456", "release_descriptor", Object::MemDescRelay, 0x4, 0x4),
    m("D552", "setProperty_dict", Object::Framebuffer, 0x1044, 0x4),
    m("D561", "setProperty_dict", Object::Framebuffer, 0x1044, 0x4),
    m("D563", "setProperty_int", Object::Framebuffer, 0x4c, 0x4),
    m("D565", "setProperty_bool", Object::Framebuffer, 0x48, 0x4),
    m("D567", "setProperty_str", Object::Framebuffer, 0x80, 0x4),
    m("D574", "powerUpDART", Object::Framebuffer, 0x4, 0x4),
    m("D575", "get_dot_pitch", Object::Framebuffer, 0x4, 0x8),
    m("D576", "hotPlug_notify_gated", Object::Framebuffer, 0x54, 0x4c),
    m("D577", "powerstate_notify", Object::Framebuffer, 0x4, 0x0),
    m("D578", "idle_fence_create", Object::Framebuffer, 0x4, 0x4),
    m("D579", "idle_fence_complete", Object::Framebuffer, 0x0, 0x0),
    m("D581", "swap_complete_head_of_line", Object::Framebuffer, 0xc, 0x0),
    m("D582", "create_default_fb_surface", Object::Framebuffer, 0x8, 0x4),
    m("D583", "serializeDebugInfoCb", Object::Framebuffer, 0x18, 0x4),
    m("D584", "clear_default_surface", Object::Framebuffer, 0x0, 0x0),
    m("D588", "resize_default_fb_surface_gated", Object::Framebuffer, 0x0, 0x0),
    m("D589", "swap_complete_ap_gated", Object::Framebuffer, 0x6f0, 0x0),
    m("D591", "swap_complete_intent_gated", Object::Framebuffer, 0x14, 0x0),
    m("D592", "abort_swap_ap_gated", Object::Framebuffer, 0x4, 0x0),
    m("D593", "enable_backlight_message_ap_gated", Object::Framebuffer, 0x4, 0x0),
    m("D594", "setSystemConsoleMode", Object::Framebuffer, 0x4, 0x0),
    m("D596", "isDFBAllocated", Object::Framebuffer, 0x0, 0x4),
    m("D597", "preserveContents", Object::Framebuffer, 0x0, 0x4),
    m("D598", "find_swap_function_gated", Object::Framebuffer, 0x0, 0x0),
];

/// The method of a tag.
pub fn method(tag: &str) -> Option<&'static Method> {
    METHODS
        .binary_search_by(|method| method.tag.cmp(tag))
        .ok()
        .map(|at| &METHODS[at])
}

/// The name of a tag, for a log line: `?` outside the table.
pub fn name(tag: &str) -> &'static str {
    method(tag).map_or("?", |method| method.name)
}
