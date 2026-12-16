/* Win32 exec lifetime, shared with the host test in tests/win32_support.c. */
typedef BOOL (WINAPI *TerminateExecJobFn)(HANDLE, UINT);

struct plat_proc {
    HANDLE process;
    HANDLE job;
    TerminateExecJobFn terminate_job;
    HANDLE in_w;  /* our end of the child's stdin */
    HANDLE out_r; /* our end of the child's stdout */
    HANDLE err_r;
    int out_closed;
    int err_closed;
    /* stdin writer thread */
    HANDLE writer;
    LONG released; /* zero until either the loop or the writer leaves */
    CRITICAL_SECTION lock;
    HANDLE wake;
    char *pending;
    long pending_len;
    long pending_cap;
    int in_eof;
    int quit;
    unsigned long consumed;
    int exited;
    long code;
};

static void free_writer_side(struct plat_proc *p)
{
    if (p->wake)
        CloseHandle(p->wake);
    DeleteCriticalSection(&p->lock);
    if (p->in_w != INVALID_HANDLE_VALUE)
        CloseHandle(p->in_w);
    free(p->pending);
    free(p);
}

/* The loop and writer each release once, after their last access to p.
 * The second release owns all remaining resources. A grandchild holding
 * stdin open can keep the writer in WriteFile indefinitely. */
static void release_proc(struct plat_proc *p)
{
    if (InterlockedExchange(&p->released, 1))
        free_writer_side(p);
}

void proc_free(struct plat_proc *p)
{
    EnterCriticalSection(&p->lock);
    p->quit = 1;
    LeaveCriticalSection(&p->lock);
    SetEvent(p->wake);
    CloseHandle(p->out_r);
    CloseHandle(p->err_r);
    if (p->job)
        CloseHandle(p->job);
    CloseHandle(p->process);
    CloseHandle(p->writer);
    release_proc(p);
}
