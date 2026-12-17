// Run the actual UploadCursor and callback with a deterministic control queue.
#include <cassert>
#include <cstdlib>
#include <new>

#define PAGED_CODE() ((void)0)
enum { FALSE, TRUE, NotificationEvent, IO_NO_INCREMENT, Executive, KernelMode, POINTER_SIZE };
using LONG = long;
struct LARGE_INTEGER { long long QuadPart; };
struct KEVENT { bool signaled; };
using PKEVENT = KEVENT *;
void KeInitializeEvent(PKEVENT e, int, bool value) { e->signaled = value; }
void KeClearEvent(PKEVENT e) { e->signaled = false; }
void KeSetEvent(PKEVENT e, int, int) { e->signaled = true; }
LONG InterlockedDecrement(volatile LONG *refs) { return --*refs; }

enum Pool { NonPagedPoolNx };
int live;
bool failAllocation;
void *operator new(std::size_t size, Pool) noexcept
{
    if (failAllocation)
        return nullptr;
    ++live;
    return std::malloc(size);
}
void operator delete(void *p) noexcept { --live; std::free(p); }
void operator delete(void *p, std::size_t) noexcept { ::operator delete(p); }

struct Completion
{
    void (*done)(void *);
    void *ctx;
    void finish() { done(ctx); }
} pending[2];

enum Mode { Timeout, Late, Immediate, Reject } mode;
struct Queue
{
    void TransferToHost2D(int, int, int, int, int, int) {}
    int SubmitNop(void (*done)(void *), void *ctx)
    {
        if (mode == Reject)
            return 1;
        if (mode == Immediate)
            done(ctx);
        else
            pending[mode] = {done, ctx};
        return 0;
    }
};

int waits;
void KeWaitForSingleObject(PKEVENT e, int, int, int, LARGE_INTEGER *timeout)
{
    ++waits;
    assert(timeout->QuadPart == -2500000);
    if (mode == Timeout)
        return;
    if (mode == Late)
    {
        pending[0].finish();
        if (e->signaled)
            std::exit(3); // The old no-op woke the current upload.
        pending[1].finish();
    }
    assert(e->signaled);
}

struct Buffer { int GetId() { return 1; } };
struct VioGpuAdapter
{
    Buffer buffer;
    Buffer *m_pCursorBuf = &buffer;
    Queue ctrlQueue;
    KEVENT m_CursorUploaded{};
    int sent = 0;
    void SendCursor(bool define) { assert(define); ++sent; }
    void UploadCursor();
};

#include "upload.inc"

int main()
{
    VioGpuAdapter adapter;
    mode = Timeout;
    adapter.UploadCursor();
    mode = Late;
    adapter.UploadCursor();
    assert(live == 0 && waits == 2);
    mode = Immediate;
    adapter.UploadCursor();
    assert(live == 0 && waits == 3);
    mode = Reject;
    adapter.UploadCursor();
    assert(live == 0 && waits == 3);
    mode = Timeout;
    adapter.UploadCursor();
    assert(live == 1);
    pending[0].finish(); // reset cancellation after timeout
    assert(live == 0);
    failAllocation = true;
    adapter.UploadCursor();
    assert(live == 0 && waits == 4 && adapter.sent == 6);
}
