//! Card #3578: the GPU over the sleep of the machine, with the renderer.

use super::*;
use crate::apple::agx::render_tests::{LINEAR, STRIDE, node, open, read, triangle_scene, write};
use crate::apple::agx::vulkan::VulkanRenderer;

/// The size of the picture of [`triangle_scene`] that the test looks at.
const ROWS: usize = 32;
const UNDRAWN: u8 = 0xee;

/// The AP's side of a warm start: each group of the endpoint map answered with
/// its own bits, which names the endpoints that it keeps.
pub(super) fn warm_start(asc: &mut Asc) {
    start_cpu(asc);
    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    for _ in 0..2 {
        for (ep, msg) in poll(asc) {
            if (ep, kind(msg)) == (EP_MGMT, MGMT_EPMAP) {
                let more = if msg & EPMAP_LAST != 0 { 0 } else { EPMAP_MORE };
                send(asc, EP_MGMT, msg | more);
            }
        }
    }
    assert_eq!(asc.rtkit().phase(), Phase::Running);
}

/// Both jobs of the scene's render, and the picture that they leave in a
/// target that was filled with [`UNDRAWN`].
fn draw(asc: &mut Asc, scene: &Scene) -> Vec<u8> {
    let len = STRIDE as usize * ROWS;
    write(scene, LINEAR, &vec![UNDRAWN; len]);
    // The driver has queued the same commands again.
    for ring in [fuzzing::FRAG_RING_STATE, fuzzing::VTX_RING_STATE] {
        scene.kwrite32(ring + queue_info::GPU_DONEPTR, 0);
        scene.kwrite32(ring + queue_info::GPU_RPTR, 0);
    }
    for (pipe, info, slot) in [
        (pipe::FRAGMENT, fuzzing::FRAG_INFO, fuzzing::FRAG_SLOT),
        (pipe::VERTEX, fuzzing::VTX_INFO, fuzzing::VTX_SLOT),
    ] {
        let which = scene.kick(pipe, info, 2, slot);
        doorbell(asc, which);
    }
    let stamps = [fuzzing::VTX_SLOT, fuzzing::FRAG_SLOT].map(|s| stamp(scene, fuzzing::STAMPS, s));
    let logged = &asc.agx_function().unwrap().logged;
    assert_eq!(
        stamps,
        [fuzzing::VTX_VALUE, fuzzing::FRAG_VALUE],
        "{logged:?}"
    );
    for slot in [fuzzing::VTX_SLOT, fuzzing::FRAG_SLOT] {
        for stamps in [fuzzing::STAMPS, fuzzing::FW_STAMPS] {
            scene.kwrite32(stamps + 4 * u64::from(slot), 0);
        }
    }
    read(scene, LINEAR, len)
}

/// The same render gives the same picture before the sleep and after the
/// wake, though `ps_gfx` was off and the renderer lost all it had.
#[test]
fn a_render_draws_the_same_picture_before_a_sleep_and_after_the_wake() {
    let scene = triangle_scene(
        &[[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]],
        false,
        [0, 0, 32, 32],
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let firmware = Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS)
        .with_renderer(Box::new(renderer));
    let mut asc = gpu_of(&scene.memory, firmware);
    start_cpu(&mut asc);
    let magic = GuestAddress(REGIONS.handoff + handoff::MAGIC_AP);
    scene.memory.write_obj(MAGIC, magic).unwrap();
    boot_rtkit(&mut asc);
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        let start = (u64::from(ep) << 32) | STARTEP_FLAG;
        send(&mut asc, EP_MGMT, with_kind(MGMT_STARTEP, start));
    }
    let init = (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1));
    send(&mut asc, EP_FIRMWARE, init);
    put_device_control(&scene.memory, device_control::INITIALIZE);
    doorbell(&mut asc, DOORBELL_DEVCTRL);

    let before = draw(&mut asc, &scene);
    let drawn = before.iter().filter(|byte| **byte != UNDRAWN).count();
    assert!(drawn > 0 && drawn < before.len(), "{drawn} bytes drawn");
    assert_eq!(draw(&mut asc, &scene), before);

    for (kind, state) in [
        (MGMT_SET_AP_PWR_STATE, PWR_IDLE),
        (MGMT_SET_IOP_PWR_STATE, PWR_IDLE),
    ] {
        send(&mut asc, EP_MGMT, with_kind(kind, u64::from(state)));
    }
    poll(&mut asc);
    asc.write(asc::CPU_CTRL, &0u32.to_le_bytes());
    asc.power(false);
    asc.power(true);
    warm_start(&mut asc);

    assert_eq!(draw(&mut asc, &scene), before);
}
