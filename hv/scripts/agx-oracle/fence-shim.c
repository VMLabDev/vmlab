/*
 * A preload for the dEQP run of hv/scripts/agx-deqp.sh. Mesa's asahi
 * drm-shim answers the syncobj ioctls with stubs, so the export of a sync
 * file gives no descriptor and Mesa's GL driver stops at its first fence.
 * The drm-shim executes nothing, so every fence is already signalled: the
 * export gives a descriptor of /dev/null, which a poll finds ready at once,
 * and the import of one succeeds.
 */
#include <fcntl.h>
#include <stdint.h>

int
drmSyncobjExportSyncFile(int fd, uint32_t handle, int *sync_file_fd)
{
   (void)fd;
   (void)handle;
   *sync_file_fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
   return *sync_file_fd < 0 ? -1 : 0;
}

int
drmSyncobjImportSyncFile(int fd, uint32_t handle, int sync_file_fd)
{
   (void)fd;
   (void)handle;
   (void)sync_file_fd;
   return 0;
}
