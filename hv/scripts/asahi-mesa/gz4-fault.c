/*
 * The fault program of asahi GZ4 (hv/docs/plans/phase-asahi/GS1-GPU.md):
 * one compute job through the Asahi UAPI whose control stream is at an
 * address of its VM that nothing maps. It creates a VM and a queue,
 * submits the job with a syncobj to signal, waits for it with no time
 * limit, and prints the status of the job's fence: an error when the GPU
 * faulted and the kernel failed the job. The UAPI's structures come from
 * Mesa's copy of the kernel header (include/drm-uapi/asahi_drm.h) at
 * build time. Written for this repo (C1, D3); it copies nothing of Mesa.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#include <linux/sync_file.h>

#include "drm-uapi/asahi_drm.h"

/* An address of the user half that the program never binds. */
#define UNMAPPED 0x10000000ull
#define PAGE_MASK 0x3fffull

static int fail(const char *what)
{
	printf("gz4-fault: %s failed: %s\n", what, strerror(errno));
	return 1;
}

int main(void)
{
	int fd = open("/dev/dri/renderD128", O_RDWR | O_CLOEXEC);
	if (fd < 0)
		return fail("open");

	struct drm_asahi_params_global params;
	memset(&params, 0, sizeof(params));
	struct drm_asahi_get_params get = {
		.param_group = 0,
		.pointer = (uintptr_t)&params,
		.size = sizeof(params),
	};
	if (ioctl(fd, DRM_IOCTL_ASAHI_GET_PARAMS, &get))
		return fail("GET_PARAMS");

	/* The kernel's part of the VM at its top, as small as allowed. */
	uint64_t end = params.vm_end & ~PAGE_MASK;
	uint64_t start = (end - params.vm_kernel_min_size) & ~PAGE_MASK;
	struct drm_asahi_vm_create vm = {
		.kernel_start = start,
		.kernel_end = end,
	};
	if (ioctl(fd, DRM_IOCTL_ASAHI_VM_CREATE, &vm))
		return fail("VM_CREATE");
	if (UNMAPPED < params.vm_start || UNMAPPED >= start) {
		printf("gz4-fault: the address %#llx is not of the user half\n", UNMAPPED);
		return 1;
	}

	struct drm_asahi_queue_create queue = {
		.vm_id = vm.vm_id,
		.priority = DRM_ASAHI_PRIORITY_MEDIUM,
	};
	if (ioctl(fd, DRM_IOCTL_ASAHI_QUEUE_CREATE, &queue))
		return fail("QUEUE_CREATE");

	struct drm_syncobj_create syncobj = { 0 };
	if (ioctl(fd, DRM_IOCTL_SYNCOBJ_CREATE, &syncobj))
		return fail("SYNCOBJ_CREATE");

	struct {
		struct drm_asahi_cmd_header header;
		struct drm_asahi_cmd_compute compute;
	} cmd;
	memset(&cmd, 0, sizeof(cmd));
	cmd.header.cmd_type = DRM_ASAHI_CMD_COMPUTE;
	cmd.header.size = sizeof(cmd.compute);
	cmd.header.vdm_barrier = DRM_ASAHI_BARRIER_NONE;
	cmd.header.cdm_barrier = DRM_ASAHI_BARRIER_NONE;
	cmd.compute.cdm_ctrl_stream_base = UNMAPPED;
	cmd.compute.cdm_ctrl_stream_end = UNMAPPED + 0x100;

	struct drm_asahi_sync out = {
		.sync_type = DRM_ASAHI_SYNC_SYNCOBJ,
		.handle = syncobj.handle,
	};
	struct drm_asahi_submit submit = {
		.syncs = (uintptr_t)&out,
		.cmdbuf = (uintptr_t)&cmd,
		.queue_id = queue.queue_id,
		.out_sync_count = 1,
		.cmdbuf_size = sizeof(cmd),
	};
	if (ioctl(fd, DRM_IOCTL_ASAHI_SUBMIT, &submit))
		return fail("SUBMIT");
	printf("gz4-fault: a compute job with its stream at %#llx is submitted\n", UNMAPPED);
	fflush(stdout);

	struct drm_syncobj_wait wait = {
		.handles = (uintptr_t)&syncobj.handle,
		.timeout_nsec = INT64_MAX,
		.count_handles = 1,
		.flags = DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
	};
	if (ioctl(fd, DRM_IOCTL_SYNCOBJ_WAIT, &wait))
		return fail("SYNCOBJ_WAIT");

	struct drm_syncobj_handle handle = {
		.handle = syncobj.handle,
		.flags = DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE,
		.fd = -1,
	};
	if (ioctl(fd, DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &handle))
		return fail("SYNCOBJ_HANDLE_TO_FD");
	struct sync_file_info info;
	memset(&info, 0, sizeof(info));
	if (ioctl(handle.fd, SYNC_IOC_FILE_INFO, &info))
		return fail("SYNC_IOC_FILE_INFO");
	printf("gz4-fault: the job's fence: status %d\n", info.status);

	close(handle.fd);
	struct drm_asahi_queue_destroy destroy = { .queue_id = queue.queue_id };
	if (ioctl(fd, DRM_IOCTL_ASAHI_QUEUE_DESTROY, &destroy))
		return fail("QUEUE_DESTROY");
	close(fd);
	printf("gz4-fault: done\n");
	return 0;
}
