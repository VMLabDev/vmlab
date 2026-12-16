// The waits of the kernel driver for the host (card #2561, finding N4 of
// docs/reviews/win3d-driver.md), compiled on the build host against stubs of
// the two kernel waits. scripts/test_kmd_waits.py takes viogpu_wait.h out of
// kmd-leave-waits-for-the-host.patch, and with -DOLD_DRIVER the loop that the
// patch removes from EscapeResourceBusy (old_loop.inc).
//
// The stubs model a host that never finishes the work (busy stays 1) and a
// thread that is told to end: an alertable wait returns STATUS_USER_APC, a
// wait that is not alertable cannot be interrupted. A loop that is still
// waiting after 1000 waits prints still-waiting and exits 3.
#include <cstdio>
#include <cstdlib>
#include <cstring>

typedef long LONG;
typedef unsigned long ULONG;
typedef long NTSTATUS;
typedef unsigned char BOOLEAN;
#define TRUE 1
#define FALSE 0
enum KPROCESSOR_MODE { KernelMode, UserMode };
enum { UserRequest = 6 };
#define STATUS_SUCCESS 0L
#define STATUS_USER_APC 0xC0L
union LARGE_INTEGER { long long QuadPart; };
struct KEVENT { int unused; };
typedef KEVENT *PKEVENT;

static int waits;
static int clearAt;
static volatile LONG *busyWord;
static BOOLEAN lastAlertable = 2;
static KPROCESSOR_MODE lastMode;

NTSTATUS KeWaitForSingleObject(void *, int, KPROCESSOR_MODE mode, BOOLEAN alertable, LARGE_INTEGER *)
{
    lastMode = mode;
    lastAlertable = alertable;
    if (++waits > 1000)
    {
        std::puts("still-waiting");
        std::exit(3);
    }
    if (clearAt && waits >= clearAt)
        *busyWord = 0;
    return alertable ? STATUS_USER_APC : STATUS_SUCCESS;
}

NTSTATUS KeDelayExecutionThread(KPROCESSOR_MODE, BOOLEAN, LARGE_INTEGER *)
{
    return STATUS_SUCCESS;
}

#ifdef OLD_DRIVER
struct Request
{
    ULONG Wait;
    ULONG IsBusy;
};

static NTSTATUS EscapeResourceBusy(Request *resBusy, volatile LONG &m_busy, KEVENT &m_busyNotification)
{
#include "old_loop.inc"
    return STATUS_SUCCESS;
}
#else
#include "viogpu_wait.h"
#endif

[[maybe_unused]] static void check(bool ok, const char *what)
{
    if (!ok)
    {
        std::printf("FAIL %s\n", what);
        std::exit(1);
    }
}

int main(int argc, char **argv)
{
    const char *which = argc > 1 ? argv[1] : "";
    volatile LONG busy = 1;
    KEVENT idle = {};
    busyWord = &busy;
#ifdef OLD_DRIVER
    (void)which;
    Request req = { 1, 0 };
    EscapeResourceBusy(&req, busy, idle);
    std::puts("returned");
    return 0;
#else
    if (!std::strcmp(which, "escape"))
    {
        // The program's thread is told to end while the host never answers.
        NTSTATUS status = VioGpuWaitUntilIdle(&busy, &idle, UserMode);
        check(status == STATUS_USER_APC, "the escape returns the APC status");
        check(waits == 1, "after one wait");
        check(lastMode == UserMode && lastAlertable == TRUE, "a user-mode alertable wait");
        check(busy == 1, "busy unchanged");
    }
    else if (!std::strcmp(which, "destroy"))
    {
        // The allocation is freed next: only idle ends the wait.
        clearAt = 3;
        NTSTATUS status = VioGpuWaitUntilIdle(&busy, &idle, KernelMode);
        check(status == STATUS_SUCCESS, "the destroy wait succeeds");
        check(waits == 3, "it waits until the work is done");
        check(lastMode == KernelMode && lastAlertable == FALSE, "a kernel wait that is not alertable");
    }
    else if (!std::strcmp(which, "idle"))
    {
        busy = 0;
        check(VioGpuWaitUntilIdle(&busy, &idle, UserMode) == STATUS_SUCCESS, "idle returns at once");
        check(waits == 0, "without a wait");
    }
    else if (!std::strcmp(which, "limit"))
    {
        check(!VioGpuCtrlWaitExpired(0, 1), "a default wait goes on after 5 s");
        check(!VioGpuCtrlWaitExpired(0, VIOGPU_CTRL_WAIT_LIMIT_INTERVALS - 1), "and up to the limit");
        check(VioGpuCtrlWaitExpired(0, VIOGPU_CTRL_WAIT_LIMIT_INTERVALS), "it gives up at the limit");
        check(VIOGPU_CTRL_WAIT_LIMIT_INTERVALS * 5 == 60, "the limit is 60 s");
        check(VioGpuCtrlWaitExpired(5000, 1), "a caller's own limit ends at its first timeout");
    }
    else
    {
        check(false, "known case");
    }
    std::puts("ok");
    return 0;
#endif
}
