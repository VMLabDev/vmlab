// VioGpuCommand::FailPacket of the kernel driver (card #2561, finding N5 of
// docs/reviews/win3d-driver.md), compiled on the build host. The function
// comes out of kmd-fail-dma-without-bugcheck.patch (fail_packet.inc), in a
// class with the members it uses and a control queue that records the NOP.
#include <cstdio>
#include <cstdlib>
#include <cstring>

typedef long LONG;
typedef unsigned int UINT;
typedef unsigned char BOOLEAN;
#define TRUE 1
#define FALSE 0
#define TRACE_LEVEL_ERROR 2
#define DbgPrint(level, args) ((void)0)

static LONG InterlockedExchange(volatile LONG *target, LONG value)
{
    LONG old = *target;
    *target = value;
    return old;
}

struct VIOGPU_DMA_RETIREMENT
{
    void *Next;
    void *Packet;
    unsigned Length;
    unsigned Failed;
};

struct VioGpuCommand;

struct CtrlQueue
{
    int nops = 0;
    UINT answer = 0;
    unsigned failedAtNop = 0;
    void (*cb)(void *) = nullptr;
    void *ctx = nullptr;
    BOOLEAN fenced = FALSE;
    UINT SubmitNop(void (*complete_cb)(void *), void *complete_ctx, BOOLEAN isFenced);
};

struct VioGpuAdapter
{
    CtrlQueue ctrlQueue;
};

struct VioGpuCommand
{
    VioGpuAdapter *m_pAdapter;
    UINT m_FenceId = 7;
    UINT m_NodeOrdinal = 0;
    UINT m_EngineOrdinal = 0;
    VIOGPU_DMA_RETIREMENT Retirement = {};
    static void RunningCbDone(void *) {}
    void FailPacket(UINT packetType, UINT ret);
};

UINT CtrlQueue::SubmitNop(void (*complete_cb)(void *), void *complete_ctx, BOOLEAN isFenced)
{
    nops++;
    cb = complete_cb;
    ctx = complete_ctx;
    fenced = isFenced;
    // What the interrupt routine would see when this NOP completes.
    failedAtNop = static_cast<VioGpuCommand *>(complete_ctx)->Retirement.Failed;
    return answer;
}

#include "fail_packet.inc"

static void check(bool ok, const char *what)
{
    if (!ok)
    {
        std::printf("FAIL %s\n", what);
        std::exit(1);
    }
}

int main(int argc, char **argv)
{
    const bool nopFails = argc > 1 && !std::strcmp(argv[1], "nop-fails");
    VioGpuAdapter adapter;
    adapter.ctrlQueue.answer = nopFails ? static_cast<UINT>(-1) : 0;
    VioGpuCommand cmd;
    cmd.m_pAdapter = &adapter;

    cmd.FailPacket(1 /* VIOGPU_CMD_SUBMIT */, 0xC000009A);

    check(adapter.ctrlQueue.nops == 1, "one NOP takes the packet's place");
    check(adapter.ctrlQueue.failedAtNop == 1, "the DMA is marked failed before the NOP is queued");
    check(adapter.ctrlQueue.cb == VioGpuCommand::RunningCbDone, "the NOP completes as a packet of the DMA");
    check(adapter.ctrlQueue.ctx == &cmd, "of this command");
    check(adapter.ctrlQueue.fenced == TRUE, "fenced");
    check(cmd.Retirement.Failed == 1, "the DMA stays failed");
    std::puts("ok");
    return 0;
}
