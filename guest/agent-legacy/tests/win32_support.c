/* The Win32 port and service lifecycle (src/win32_support.h) run on the
 * host against a fake registry, a fake mutex namespace and stub service
 * calls. Compiled and run by src/labd/legacy_agent_tests.rs. */
#define _XOPEN_SOURCE 600
#include <assert.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

/* ---- the Win32 surface the header uses ------------------------------ */

typedef unsigned long DWORD;
typedef unsigned char BYTE;
typedef long LONG;
typedef int BOOL;
typedef void *HANDLE;
typedef struct fake_key *HKEY;
typedef void *SERVICE_STATUS_HANDLE;
#define WINAPI
#define FALSE 0
#define TRUE 1
#define _stricmp strcasecmp

#define ERROR_SUCCESS 0L
#define ERROR_FILE_NOT_FOUND 2L
#define ERROR_ACCESS_DENIED 5L
#define ERROR_ALREADY_EXISTS 183L
#define ERROR_MORE_DATA 234L
#define REG_SZ 1UL
#define REG_BINARY 3UL
#define REG_DWORD 4UL
#define KEY_READ 0x20019UL
#define KEY_WRITE 0x20006UL
#define SYNCHRONIZE 0x100000UL
#define EWX_REBOOT 2U
#define EWX_FORCE 4U
#define DETACHED_PROCESS 8UL
#define SERVICE_WIN32_OWN_PROCESS 0x10UL
#define SERVICE_STOPPED 1UL
#define SERVICE_STOP_PENDING 3UL
#define SERVICE_RUNNING 4UL
#define SERVICE_ACCEPT_STOP 1UL
#define SERVICE_ACCEPT_SHUTDOWN 4UL
#define SERVICE_CONTROL_STOP 1UL
#define SERVICE_CONTROL_INTERROGATE 4UL
#define SERVICE_CONTROL_SHUTDOWN 5UL

typedef struct {
    DWORD dwServiceType, dwCurrentState, dwControlsAccepted, dwWin32ExitCode,
        dwServiceSpecificExitCode, dwCheckPoint, dwWaitHint;
} SERVICE_STATUS;
typedef struct {
    DWORD cb;
} STARTUPINFOA;
typedef struct {
    HANDLE hProcess, hThread;
} PROCESS_INFORMATION;

/* A registry of keys by full path; a key exists when a node has its path
 * or a path below it. */
struct value {
    char name[32];
    DWORD type, len;
    BYTE data[96];
};
struct node {
    int used;
    char path[160];
    struct value values[4];
};
struct fake_key {
    char path[160];
};
static struct node reg[32];
static struct fake_key hklm, handles[256];
static int nhandles;
#define HKEY_LOCAL_MACHINE (&hklm)

static void join(char *dst, const char *root, const char *sub)
{
    sprintf(dst, "%s%s%s", root, root[0] ? "\\" : "", sub);
}

static int below(const char *path, const char *key)
{
    size_t n = strlen(key);
    return n == 0 || (strncmp(path, key, n) == 0 && (path[n] == 0 || path[n] == '\\'));
}

static struct node *node_at(const char *path, int create)
{
    int i;
    for (i = 0; i < 32; i++)
        if (reg[i].used && strcmp(reg[i].path, path) == 0)
            return &reg[i];
    if (!create)
        return NULL;
    for (i = 0; i < 32; i++)
        if (!reg[i].used) {
            memset(&reg[i], 0, sizeof reg[i]);
            reg[i].used = 1;
            strcpy(reg[i].path, path);
            return &reg[i];
        }
    assert(!"registry full");
    return NULL;
}

static struct value *value_at(struct node *n, const char *name, int create)
{
    int i;
    for (i = 0; n && i < 4; i++)
        if (n->values[i].name[0] && strcmp(n->values[i].name, name) == 0)
            return &n->values[i];
    for (i = 0; create && i < 4; i++)
        if (!n->values[i].name[0]) {
            strcpy(n->values[i].name, name);
            return &n->values[i];
        }
    return NULL;
}

static void put(const char *path, const char *name, DWORD type, const void *data, DWORD len)
{
    struct value *v = value_at(node_at(path, 1), name, 1);
    v->type = type;
    v->len = len;
    memcpy(v->data, data, len);
}

static void put_sz(const char *path, const char *name, const char *s)
{
    put(path, name, REG_SZ, s, (DWORD)strlen(s) + 1);
}

static struct value *get(const char *path, const char *name)
{
    return value_at(node_at(path, 0), name, 0);
}

static int key_exists(const char *path)
{
    int i;
    for (i = 0; i < 32; i++)
        if (reg[i].used && below(reg[i].path, path))
            return 1;
    return 0;
}

static LONG RegOpenKeyExA(HKEY root, const char *sub, DWORD opt, DWORD sam, HKEY *out)
{
    (void)opt;
    (void)sam;
    assert(nhandles < 256);
    join(handles[nhandles].path, root->path, sub);
    if (!key_exists(handles[nhandles].path))
        return ERROR_FILE_NOT_FOUND;
    *out = &handles[nhandles++];
    return ERROR_SUCCESS;
}

static LONG RegCreateKeyExA(HKEY root, const char *sub, DWORD r, char *cls, DWORD opt, DWORD sam,
                            void *sec, HKEY *out, DWORD *disp)
{
    (void)r;
    (void)cls;
    (void)opt;
    (void)sam;
    (void)sec;
    (void)disp;
    assert(nhandles < 256);
    join(handles[nhandles].path, root->path, sub);
    node_at(handles[nhandles].path, 1);
    *out = &handles[nhandles++];
    return ERROR_SUCCESS;
}

static LONG RegCloseKey(HKEY key)
{
    (void)key;
    return ERROR_SUCCESS;
}

static LONG RegFlushKey(HKEY key)
{
    (void)key;
    return ERROR_SUCCESS;
}

/* Immediate children in the order their first node was made. */
static LONG RegEnumKeyA(HKEY key, DWORD index, char *name, DWORD cap)
{
    char seen[32][64];
    DWORD n = 0, k;
    int i;
    size_t skip = strlen(key->path) + (key->path[0] ? 1 : 0);
    for (i = 0; i < 32; i++) {
        const char *rest, *end;
        if (!reg[i].used || !below(reg[i].path, key->path) || strlen(reg[i].path) <= skip)
            continue;
        rest = reg[i].path + skip;
        end = strchr(rest, '\\');
        if (!end)
            end = rest + strlen(rest);
        for (k = 0; k < n; k++)
            if (strlen(seen[k]) == (size_t)(end - rest) && strncmp(seen[k], rest, end - rest) == 0)
                break;
        if (k < n)
            continue;
        memcpy(seen[n], rest, end - rest);
        seen[n][end - rest] = 0;
        if (n++ == index) {
            assert(strlen(seen[index]) < cap);
            strcpy(name, seen[index]);
            return ERROR_SUCCESS;
        }
    }
    return 259; /* ERROR_NO_MORE_ITEMS */
}

static LONG RegQueryValueExA(HKEY key, const char *name, DWORD *r, DWORD *type, BYTE *data,
                             DWORD *len)
{
    struct value *v = get(key->path, name);
    assert(!r);
    if (!v)
        return ERROR_FILE_NOT_FOUND;
    *type = v->type;
    if (*len < v->len) {
        *len = v->len;
        return ERROR_MORE_DATA;
    }
    memcpy(data, v->data, v->len);
    *len = v->len;
    return ERROR_SUCCESS;
}

static LONG RegSetValueExA(HKEY key, const char *name, DWORD r, DWORD type, const BYTE *data,
                           DWORD len)
{
    (void)r;
    put(key->path, name, type, data, len);
    return ERROR_SUCCESS;
}

static LONG RegDeleteValueA(HKEY key, const char *name)
{
    struct value *v = get(key->path, name);
    if (!v)
        return ERROR_FILE_NOT_FOUND;
    memset(v, 0, sizeof *v);
    return ERROR_SUCCESS;
}

static LONG RegDeleteKeyA(HKEY root, const char *sub)
{
    char path[160];
    int i, gone = 0;
    join(path, root->path, sub);
    for (i = 0; i < 32; i++)
        if (reg[i].used && below(reg[i].path, path)) {
            reg[i].used = 0;
            gone = 1;
        }
    return gone ? ERROR_SUCCESS : ERROR_FILE_NOT_FOUND;
}

static int reboots;
static BOOL ExitWindowsEx(unsigned flags, DWORD reason)
{
    assert(flags == (EWX_REBOOT | EWX_FORCE) && reason == 0);
    reboots++;
    return TRUE;
}

/* One named mutex namespace, and the handles it hands out. */
static char mutex_held[96];
static DWORD last_error;
static int mutex_token;

static DWORD GetLastError(void)
{
    return last_error;
}

static HANDLE CreateMutexA(void *sec, BOOL owner, const char *name)
{
    (void)sec;
    assert(!owner);
    last_error = strcmp(mutex_held, name) == 0 ? (DWORD)ERROR_ALREADY_EXISTS : 0;
    strcpy(mutex_held, name);
    return &mutex_token;
}

static HANDLE OpenMutexA(DWORD access, BOOL inherit, const char *name)
{
    assert(access == SYNCHRONIZE && !inherit);
    return strcmp(mutex_held, name) == 0 ? &mutex_token : NULL;
}

static int closed_handles;
static BOOL CloseHandle(HANDLE h)
{
    (void)h;
    closed_handles++;
    return TRUE;
}

static int started;
static BOOL CreateProcessA(const char *app, char *cmd, void *psec, void *tsec, BOOL inherit,
                           DWORD flags, void *env, const char *cwd, STARTUPINFOA *si,
                           PROCESS_INFORMATION *pi)
{
    (void)psec;
    (void)tsec;
    (void)env;
    (void)cwd;
    assert(!app && !inherit && flags == DETACHED_PROCESS && si->cb == sizeof *si);
    assert(strcmp(cmd, "\"C:\\VMLAB\\VMLABAGT.EXE\"") == 0);
    pi->hProcess = pi->hThread = &mutex_token;
    started++;
    return TRUE;
}

static LONG InterlockedExchange(LONG *target, LONG value)
{
    LONG old = *target;
    *target = value;
    return old;
}

static int events_set, waits;
static BOOL SetEvent(HANDLE h)
{
    (void)h;
    events_set++;
    return TRUE;
}

static DWORD WaitForSingleObject(HANDLE h, DWORD ms)
{
    (void)h;
    (void)ms;
    waits++;
    return 0;
}

static void Sleep(DWORD ms)
{
    (void)ms;
    waits++;
}

/* ---- what plat_win32.c gives the header ----------------------------- */

static char port_name[64] = "COM1";
static DWORD port_error;
static int is_win9x;
static SERVICE_STATUS_HANDLE status_handle;
static DWORD statuses[8];
static int nstatuses;

static BOOL fake_set_status(SERVICE_STATUS_HANDLE h, SERVICE_STATUS *st)
{
    (void)h;
    assert(nstatuses < 8);
    statuses[nstatuses++] = st->dwCurrentState;
    if (st->dwCurrentState == SERVICE_STOP_PENDING)
        assert(st->dwWaitHint > 0);
    return TRUE;
}
static BOOL (*set_status)(SERVICE_STATUS_HANDLE, SERVICE_STATUS *) = fake_set_status;

static void fmt(char *dst, size_t cap, const char *f, ...)
{
    va_list ap;
    va_start(ap, f);
    vsnprintf(dst, cap, f, ap);
    va_end(ap);
}

static void plat_log(const char *msg)
{
    (void)msg;
}

/* The port: refused with `refusal` for `refusals` opens, then open. */
static int opens, closes, port_is_open, refusals;
static DWORD refusal;
static int (*on_run)(void);

static int port_open(const char *spec, char *err, int errcap)
{
    (void)spec;
    opens++;
    if (refusals > 0) {
        refusals--;
        port_error = refusal;
        fmt(err, (size_t)errcap, "open: error %lu", refusal);
        return -1;
    }
    port_is_open = 1;
    return 0;
}

static void port_close(void)
{
    closes++;
    port_is_open = 0;
}

static int agent_run(void)
{
    return on_run();
}

#include "../src/win32_support.h"

typedef unsigned int UINT;
typedef int CRITICAL_SECTION;
#define INVALID_HANDLE_VALUE ((HANDLE)-1)
#define WAIT_OBJECT_0 0
#define EnterCriticalSection(lock) assert(++*(lock) == 1)
#define LeaveCriticalSection(lock) assert(--*(lock) == 0)
#define DeleteCriticalSection(lock) assert(*(lock) == 0)
#include "../src/win32_proc.h"

/* ---- the checks ----------------------------------------------------- */

static void reset(void)
{
    memset(reg, 0, sizeof reg);
    nhandles = 0;
    reboots = 0;
    mutex_held[0] = 0;
    started = 0;
    opens = closes = port_is_open = refusals = 0;
    nstatuses = 0;
    stop_flag = 0;
    stop_event = NULL;
    events_set = waits = 0;
    strcpy(port_name, "COM1");
}

/* N5: a value is read for what it is, never past what was stored. */
static void check_typed_values(void)
{
    static const char key[] = "Enum\\Root\\*PNP0500\\0000";
    char filled[64], buf[64];
    DWORD d, one = 1;
    BYTE two[2] = {1, 0};
    HKEY h;
    reset();
    memset(filled, 'C', sizeof filled);
    put(key, "Full", REG_SZ, filled, sizeof filled);
    put(key, "Short", REG_SZ, "COM1", 4);
    put(key, "Binary", REG_BINARY, "COM1", 5);
    put(key, "Number", REG_DWORD, &one, sizeof one);
    assert(RegOpenKeyExA(HKEY_LOCAL_MACHINE, key, 0, KEY_READ, &h) == ERROR_SUCCESS);
    memset(buf, 'x', sizeof buf);
    assert(reg_sz(h, "Full", buf, sizeof buf) == -1 && buf[0] == 0);
    memset(buf, 'x', sizeof buf);
    assert(reg_sz(h, "Short", buf, sizeof buf) == 0 && strcmp(buf, "COM1") == 0);
    assert(reg_sz(h, "Binary", buf, sizeof buf) == -1 && buf[0] == 0);
    assert(reg_sz(h, "Number", buf, sizeof buf) == -1 && buf[0] == 0);
    assert(reg_sz(h, "Missing", buf, sizeof buf) == -1 && buf[0] == 0);
    assert(reg_dword(h, "Number", &d) == 0 && d == 1);
    put(key, "Number", REG_BINARY, &one, sizeof one);
    assert(reg_dword(h, "Number", &d) == -1 && d == 0);
    put(key, "Number", REG_DWORD, two, sizeof two);
    assert(reg_dword(h, "Number", &d) == -1 && d == 0);
    put(key, "Number", REG_SZ, "1", 2);
    assert(reg_dword(h, "Number", &d) == -1 && d == 0);
}

/* N5: a port whose PortName is not a string, or runs to the end of the
 * buffer unterminated, is not the agent's port. */
static void check_enumeration_needs_a_string(void)
{
    static const char dev[] = "Enum\\BIOS\\*PNP0500\\0D";
    static const char cls[] = "System\\CurrentControlSet\\Services\\Class\\Ports\\0000";
    char name[64];
    reset();
    memset(name, 'x', sizeof name);
    memcpy(name, "COM1", 4);
    put(dev, "PortName", REG_SZ, name, sizeof name);
    put_sz(dev, "Driver", "Ports\\0000");
    put_sz(cls, "Enumerator", "serenum.vxd");
    stop_enumerating_port();
    assert(get(cls, "Enumerator"));
    put(dev, "PortName", REG_BINARY, "COM1", 5);
    stop_enumerating_port();
    assert(get(cls, "Enumerator"));
    put(dev, "PortName", REG_SZ, "COM1", 4);
    stop_enumerating_port();
    assert(!get(cls, "Enumerator"));
}

/* N4: only a mouse on the agent's port is removed, and a refusal with no
 * such mouse is contention: no deletion, no restart. */
static void check_reclaim_only_the_agents_port(void)
{
    static const char com2[] = "Enum\\Root\\*PNP0F0C\\0000";
    static const char com1[] = "Enum\\Root\\*PNP0F0C\\0001";
    DWORD *marker;
    reset();
    put_sz(com2, "Driver", "Mouse\\0000");
    put_sz("System\\CurrentControlSet\\Services\\Class\\Mouse\\0000", "AttachedTo", "COM2");
    assert(reclaim_port_from_serial_mouse() == 0);
    assert(reboots == 0 && key_exists(com2) && !key_exists("Software\\vmlab"));

    put_sz(com1, "Driver", "Mouse\\0001");
    put_sz("System\\CurrentControlSet\\Services\\Class\\Mouse\\0001", "AttachedTo", "com1");
    assert(reclaim_port_from_serial_mouse() == 1);
    assert(reboots == 1 && key_exists(com2) && !key_exists(com1));
    marker = (DWORD *)get("Software\\vmlab", "PortReclaimed")->data;
    assert(*marker == 1);

    /* Once per installation. */
    put_sz(com1, "PortName", "COM1");
    assert(reclaim_port_from_serial_mouse() == 0 && reboots == 1 && key_exists(com1));

    /* A mouse naming no port is the one Setup's probe found (#678). */
    reset();
    put_sz(com2, "Driver", "Mouse\\0000");
    assert(reclaim_port_from_serial_mouse() == 1 && reboots == 1 && !key_exists(com2));

    /* The agent on another port leaves a COM1 mouse alone. */
    reset();
    strcpy(port_name, "\\\\.\\COM3");
    put_sz(com1, "PortName", "COM1");
    assert(reclaim_port_from_serial_mouse() == 0 && reboots == 0 && key_exists(com1));
}

static int never_run(void)
{
    assert(!"a second agent served");
    return -1;
}

/* N4 and N8: a second agent on the same port exits at once, before any
 * open, so it can neither spin on the port nor take the first agent for
 * a serial mouse; a 9x reinstall starts no second agent. */
static void check_one_agent_per_port(void)
{
    static const char com1[] = "Enum\\Root\\*PNP0F0C\\0000";
    reset();
    is_win9x = 1;
    put_sz(com1, "PortName", "COM1");
    assert(claim_port_instance() == 0);
    refusals = 100;
    refusal = ERROR_ACCESS_DENIED;
    on_run = never_run;
    serve();
    assert(opens == 0 && reboots == 0 && key_exists(com1));

    /* Another port is another agent's to claim. */
    strcpy(port_name, "COM2");
    assert(claim_port_instance() == 0);

    reset();
    assert(install_9x("C:\\VMLAB\\VMLABAGT.EXE") == 0 && started == 1);
    assert(get("Software\\Microsoft\\Windows\\CurrentVersion\\RunServices", "vmlab-agent"));
    assert(claim_port_instance() == 0);
    assert(install_9x("C:\\VMLAB\\VMLABAGT.EXE") == 0 && started == 1);
}

/* N9: the SCM's stop is a request; the loop's thread closes the port and
 * agent_run ends the commands (port_read fails once a stop is asked). */
static int stopped_mid_run(void)
{
    assert(port_is_open);
    handler(SERVICE_CONTROL_INTERROGATE);
    assert(!stop_requested() && nstatuses == 0);
    handler(SERVICE_CONTROL_STOP);
    assert(stop_requested() && events_set == 1);
    assert(nstatuses == 1 && statuses[0] == SERVICE_STOP_PENDING);
    assert(port_is_open && closes == 0);
    return -1;
}

static int shut_down_mid_wait(void)
{
    handler(SERVICE_CONTROL_SHUTDOWN);
    return -1;
}

static void check_stop_on_the_loop_thread(void)
{
    reset();
    is_win9x = 0;
    stop_event = &mutex_token;
    on_run = stopped_mid_run;
    serve();
    assert(opens == 1 && closes == 1 && !port_is_open && waits == 0);

    /* A stop while the port is refused ends the retry too. */
    reset();
    is_win9x = 0;
    refusals = 1;
    refusal = ERROR_ACCESS_DENIED;
    handler(SERVICE_CONTROL_SHUTDOWN);
    serve();
    assert(opens == 0 && closes == 0);
    reset();
    on_run = shut_down_mid_wait;
    serve();
    assert(opens == 1 && closes == 1 && stop_requested());
}

/* N17: simulate a writer still inside WriteFile by delaying its exit
 * until after proc_free returns. Also cover a writer that left first. */
static void check_proc_free(int writer_first)
{
    struct plat_proc *p = calloc(1, sizeof *p);
    assert(p);
    p->wake = p->writer = p->in_w = &mutex_token;
    p->process = p->out_r = p->err_r = p->job = &mutex_token;
    closed_handles = events_set = waits = 0;
    if (writer_first) {
        writer_exit(p);
        assert(closed_handles == 0);
    }
    proc_free(p);
    assert(waits == 0 && events_set == 1);
    if (!writer_first) {
        /* The wake event and stdin pipe must still be live. */
        assert(closed_handles == 5 && p->quit);
        writer_exit(p);
    }
    assert(closed_handles == 7);
}

int main(void)
{
    check_proc_free(0);
    check_proc_free(1);
    check_typed_values();
    check_enumeration_needs_a_string();
    check_reclaim_only_the_agents_port();
    check_one_agent_per_port();
    check_stop_on_the_loop_thread();
    printf("win32 support: ok\n");
    return 0;
}
