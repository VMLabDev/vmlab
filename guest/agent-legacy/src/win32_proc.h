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
    /* Set by the writer as it leaves; `detached` by proc_free when the
     * writer outlived its wait, handing the struct over for it to free. */
    int writer_done;
    int detached;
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

/* What proc_free and a detached writer both release: everything but the
 * child's process and output handles, which proc_free closes itself. */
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

/* The writer's last touch of `p`. Once it has set writer_done and seen no
 * hand-over, proc_free owns the struct; after a hand-over it is the
 * writer's to free. */
static void writer_exit(struct plat_proc *p)
{
    int detached;
    EnterCriticalSection(&p->lock);
    p->writer_done = 1;
    detached = p->detached;
    LeaveCriticalSection(&p->lock);
    if (detached)
        free_writer_side(p);
}

/* The writer can be stuck in WriteFile past its wait — a grandchild that
 * inherited the child's stdin and never reads it keeps the pipe open after
 * the child is gone. Freeing under it would be a use after free, so the
 * struct is then handed to the writer, which frees it whenever its write
 * returns (or leaks it, if never). */
void proc_free(struct plat_proc *p)
{
    int handed_over = 0;
    EnterCriticalSection(&p->lock);
    p->quit = 1;
    LeaveCriticalSection(&p->lock);
    SetEvent(p->wake);
    CloseHandle(p->out_r);
    CloseHandle(p->err_r);
    if (p->job)
        CloseHandle(p->job);
    CloseHandle(p->process);
    if (WaitForSingleObject(p->writer, 2000) != WAIT_OBJECT_0) {
        EnterCriticalSection(&p->lock);
        if (!p->writer_done) {
            p->detached = 1;
            handed_over = 1;
        }
        LeaveCriticalSection(&p->lock);
    }
    CloseHandle(p->writer);
    if (handed_over) {
        plat_log("stdin writer still blocked; it frees the exec when its write returns");
        return;
    }
    free_writer_side(p);
}
