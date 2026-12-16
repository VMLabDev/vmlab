/* The Win32 adapter's port and service lifecycle, kept apart from the API
 * calls that need a real Windows so the host can test it against stub
 * registry, mutex and service calls (tests/win32_support.c). plat_win32.c
 * includes it once, after `fmt`, `plat_log`, `port_name`, `port_error`,
 * `is_win9x`, `status_handle` and `set_status` are declared.
 *
 * What it owns:
 *  - typed registry reads: a value of the wrong type, or a string that does
 *    not fit with its terminator, is absent, never a C string;
 *  - one agent per port, named by a mutex, so a second start (a 9x
 *    reinstall, a second RunServices entry) leaves the running agent alone
 *    and is never taken for a device that holds the port;
 *  - the serial mouse reclaim of Windows 95, for a mouse on the agent's port
 *    only;
 *  - the serve loop and the stop request the NT service handler makes: the
 *    loop's own thread closes the port and ends the running commands. */
#ifndef VMLAB_WIN32_SUPPORT_H
#define VMLAB_WIN32_SUPPORT_H

/* ---- typed registry reads ------------------------------------------- */

/* A REG_SZ value into `dst`, terminated within `cap`. Windows stores what
 * the writer gave it, which need not end in a NUL, and a value can have any
 * type whatever its name. 0, or -1 with `dst` empty. */
static int reg_sz(HKEY key, const char *name, char *dst, DWORD cap)
{
    DWORD type = 0, len = cap;
    if (cap == 0)
        return -1;
    dst[0] = 0;
    if (RegQueryValueExA(key, name, NULL, &type, (BYTE *)dst, &len) != ERROR_SUCCESS ||
        type != REG_SZ || len > cap)
        goto absent;
    if (len == 0)
        return 0;
    if (dst[len - 1] != 0) {
        if (len == cap)
            goto absent; /* no room for the terminator: cut short */
        dst[len] = 0;
    }
    return 0;
absent:
    dst[0] = 0;
    return -1;
}

/* A REG_DWORD value: 0, or -1 with `*out` zero. */
static int reg_dword(HKEY key, const char *name, DWORD *out)
{
    DWORD type = 0, len = sizeof *out;
    *out = 0;
    if (RegQueryValueExA(key, name, NULL, &type, (BYTE *)out, &len) != ERROR_SUCCESS ||
        type != REG_DWORD || len != sizeof *out) {
        *out = 0;
        return -1;
    }
    return 0;
}

/* The agent's port as the registry names it: "COM1", without "\\.\". */
static const char *port_label(void)
{
    return strncmp(port_name, "\\\\.\\", 4) == 0 ? port_name + 4 : port_name;
}

/* ---- one agent per port --------------------------------------------- */

/* A kernel object name holds no backslash. */
static void instance_name(char *dst, size_t cap)
{
    char *s;
    fmt(dst, cap, "vmlab-agent-legacy-%s", port_label());
    for (s = dst; *s; s++)
        if (*s == '\\')
            *s = '_';
}

/* Claim the port for this process for its lifetime. 0 when claimed (or the
 * system made no mutex, which leaves serving as it was), -1 when another
 * agent already serves this port. */
static HANDLE port_instance;

static int claim_port_instance(void)
{
    char name[96];
    HANDLE h;
    instance_name(name, sizeof name);
    h = CreateMutexA(NULL, FALSE, name);
    if (h && GetLastError() == ERROR_ALREADY_EXISTS) {
        CloseHandle(h);
        return -1;
    }
    port_instance = h;
    return 0;
}

/* 1 when an agent serves the port now. */
static int port_instance_running(void)
{
    char name[96];
    HANDLE h;
    instance_name(name, sizeof name);
    h = OpenMutexA(SYNCHRONIZE, FALSE, name);
    if (!h)
        return 0;
    CloseHandle(h);
    return 1;
}

/* ---- the serial mouse of Windows 95 Setup --------------------------- */

#define SERIAL_MOUSE_KEY "Enum\\Root\\*PNP0F0C"
#define MAX_RECLAIMED 8

/* 1 when `key` names the agent's port, 0 when it names another, -1 when it
 * names none. Setup records a serial mouse's port in its class key
 * (AttachedTo); PortName is read too, the name a serial device gives. */
static int names_port(HKEY key)
{
    static const char *const values[] = {"AttachedTo", "PortName"};
    char v[64];
    int i, named = -1;
    for (i = 0; i < 2; i++) {
        if (reg_sz(key, values[i], v, sizeof v) != 0 || !v[0])
            continue;
        if (_stricmp(v, port_label()) == 0)
            return 1;
        named = 0;
    }
    return named;
}

/* Whether the serial mouse instance `inst` (under SERIAL_MOUSE_KEY) sits on
 * the agent's port: the instance or its driver's class key names it. A
 * mouse that names no port is taken as the one Setup's probe found on the
 * agent channel, which is how the template builds meet it. */
static int mouse_on_agent_port(HKEY mice, const char *inst)
{
    char driver[128], path[320];
    HKEY key, cls;
    int on;
    if (RegOpenKeyExA(mice, inst, 0, KEY_READ, &key) != ERROR_SUCCESS)
        return 0;
    on = names_port(key);
    if (on < 0 && reg_sz(key, "Driver", driver, sizeof driver) == 0 && driver[0]) {
        fmt(path, sizeof path, "System\\CurrentControlSet\\Services\\Class\\%s", driver);
        if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, path, 0, KEY_READ, &cls) == ERROR_SUCCESS) {
            on = names_port(cls);
            RegCloseKey(cls);
        }
    }
    RegCloseKey(key);
    return on != 0;
}

/* 9x: Windows 95 Setup's hardware detection probes the serial ports for a
 * mouse, and the agent channel answering on COM1 can pass for one. Setup then
 * installs a serial mouse there, whose driver holds the port for good, so
 * every open is refused ("access denied") and the agent never serves. Remove
 * the legacy-detected mouse on the agent's port, and no other, and restart
 * once: nothing claims the port on the next boot. A marker stops a second
 * restart if that did not help. A refusal while no such mouse exists is
 * contention, left to the retry. Returns 1 when a restart is under way. */
static int reclaim_port_from_serial_mouse(void)
{
    char found[MAX_RECLAIMED][64], path[128];
    HKEY key;
    DWORD done = 0, one = 1, i;
    int n = 0, k;
    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, "Software\\vmlab", 0, KEY_READ, &key) == ERROR_SUCCESS) {
        reg_dword(key, "PortReclaimed", &done);
        RegCloseKey(key);
        if (done)
            return 0;
    }
    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, SERIAL_MOUSE_KEY, 0, KEY_READ, &key) != ERROR_SUCCESS)
        return 0;
    for (i = 0; n < MAX_RECLAIMED &&
                RegEnumKeyA(key, i, found[n], sizeof found[n]) == ERROR_SUCCESS;
         i++)
        if (mouse_on_agent_port(key, found[n]))
            n++;
    RegCloseKey(key);
    if (n == 0)
        return 0;
    for (k = 0; k < n; k++) {
        fmt(path, sizeof path, "%s\\%s", SERIAL_MOUSE_KEY, found[k]);
        /* On 9x RegDeleteKey removes the whole subtree. */
        if (RegDeleteKeyA(HKEY_LOCAL_MACHINE, path) != ERROR_SUCCESS)
            return 0;
    }
    if (RegCreateKeyExA(HKEY_LOCAL_MACHINE, "Software\\vmlab", 0, NULL, 0, KEY_WRITE, NULL, &key,
                        NULL) == ERROR_SUCCESS) {
        RegSetValueExA(key, "PortReclaimed", 0, REG_DWORD, (const BYTE *)&one, sizeof one);
        RegCloseKey(key);
    }
    plat_log("the port is held by a serial mouse Setup detected on the agent channel; "
             "removed it, restarting");
    /* Windows 95 can hang for good on its way down; the removal must already
     * be on disk when it does, so a forced reset still finds the port free. */
    RegFlushKey(HKEY_LOCAL_MACHINE);
    ExitWindowsEx(EWX_REBOOT | EWX_FORCE, 0);
    return 1;
}

/* 9x (OSR2 and later): serenum.vxd probes each COM port at boot for a Plug
 * and Play serial device, and the host's hellos queued on the agent channel
 * can answer that probe. The enumerator then keeps the port, and every open
 * is refused for the whole boot. The agent's port is not a place a device can
 * be plugged in, so its enumerator is removed from the port's driver key.
 * That takes effect on the next boot; the template build boots enough times
 * that a sealed image carries it. */
static void stop_enumerating_port(void)
{
    static const char *const buses[] = {"Enum\\Root", "Enum\\BIOS"};
    char dev[128], inst[128], path[320], name[64], driver[128];
    HKEY bus, devkey, key;
    DWORD i, j;
    int b;
    for (b = 0; b < 2; b++) {
        if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, buses[b], 0, KEY_READ, &bus) != ERROR_SUCCESS)
            continue;
        for (i = 0; RegEnumKeyA(bus, i, dev, sizeof dev) == ERROR_SUCCESS; i++) {
            if (RegOpenKeyExA(bus, dev, 0, KEY_READ, &devkey) != ERROR_SUCCESS)
                continue;
            for (j = 0; RegEnumKeyA(devkey, j, inst, sizeof inst) == ERROR_SUCCESS; j++) {
                if (RegOpenKeyExA(devkey, inst, 0, KEY_READ, &key) != ERROR_SUCCESS)
                    continue;
                if (reg_sz(key, "PortName", name, sizeof name) != 0 ||
                    _stricmp(name, port_label()) != 0 ||
                    reg_sz(key, "Driver", driver, sizeof driver) != 0 || !driver[0]) {
                    RegCloseKey(key);
                    continue;
                }
                RegCloseKey(key);
                fmt(path, sizeof path, "System\\CurrentControlSet\\Services\\Class\\%s", driver);
                if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, path, 0, KEY_READ | KEY_WRITE, &key) == ERROR_SUCCESS) {
                    if (RegDeleteValueA(key, "Enumerator") == ERROR_SUCCESS) {
                        plat_log("stopped serial Plug and Play enumeration of the agent's port");
                        RegFlushKey(HKEY_LOCAL_MACHINE);
                    }
                    RegCloseKey(key);
                }
            }
            RegCloseKey(devkey);
        }
        RegCloseKey(bus);
    }
}

/* ---- stopping ------------------------------------------------------- */

/* Set by the NT service handler on the SCM's thread; read by the loop. The
 * port and the sessions belong to the loop's thread, so the handler only
 * asks: port_read and port_write fail once it has, agent_run ends every
 * command as it does for a lost port, and serve closes the port. */
static volatile LONG stop_flag;
static HANDLE stop_event; /* manual reset; NULL where none was made */

static int stop_requested(void)
{
    return stop_flag != 0;
}

static void request_stop(void)
{
    InterlockedExchange((LONG *)&stop_flag, 1);
    if (stop_event)
        SetEvent(stop_event);
}

/* Sleep, cut short by a stop request. */
static void wait_or_stop(DWORD ms)
{
    if (stop_event)
        WaitForSingleObject(stop_event, ms);
    else if (!stop_requested())
        Sleep(ms);
}

/* Serve until stopped: reopen the port when it fails. A shutdown request
 * does not end it; the guest going down, or the SCM, does. */
static void serve(void)
{
    char err[256];
    if (claim_port_instance() != 0) {
        fmt(err, sizeof err, "another agent already serves %s; this one exits", port_label());
        plat_log(err);
        return;
    }
    while (!stop_requested()) {
        if (port_open(port_name, err, (int)sizeof err) < 0) {
            plat_log(err);
            if (is_win9x && port_error == ERROR_ACCESS_DENIED && reclaim_port_from_serial_mouse())
                return;
            wait_or_stop(2000);
            continue;
        }
        plat_log("serving");
        agent_run();
        port_close();
        if (!stop_requested())
            wait_or_stop(500);
    }
    plat_log("stopped");
}

/* ---- the NT service ------------------------------------------------- */

static void report(DWORD state)
{
    SERVICE_STATUS st;
    memset(&st, 0, sizeof st);
    st.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
    st.dwCurrentState = state;
    st.dwControlsAccepted = state == SERVICE_RUNNING ? SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN : 0;
    if (state == SERVICE_STOP_PENDING) {
        /* drop_all_sessions can wait 2 s for each stdin writer. */
        st.dwCheckPoint = 1;
        st.dwWaitHint = 20000;
    }
    set_status(status_handle, &st);
}

/* Runs on the SCM's thread: ask, and let service_main report the stop once
 * the loop has finished. */
static void WINAPI handler(DWORD ctl)
{
    if (ctl == SERVICE_CONTROL_STOP || ctl == SERVICE_CONTROL_SHUTDOWN) {
        report(SERVICE_STOP_PENDING);
        request_stop();
    }
}

/* ---- the 9x install ------------------------------------------------- */

/* `--install` on 9x: the RunServices key, and a start now unless an agent
 * serves the port already. A second agent could not open the port, so a
 * reinstall leaves the running one serving; the registered binary is the
 * one the next boot starts. */
static int install_9x(const char *exe)
{
    HKEY key;
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;
    static char cmd[1024];
    if (RegCreateKeyExA(HKEY_LOCAL_MACHINE,
                        "Software\\Microsoft\\Windows\\CurrentVersion\\RunServices", 0, NULL,
                        0, KEY_WRITE, NULL, &key, NULL) != ERROR_SUCCESS) {
        fprintf(stderr, "install: cannot open RunServices\n");
        return 1;
    }
    RegSetValueExA(key, "vmlab-agent", 0, REG_SZ, (const BYTE *)exe, (DWORD)strlen(exe) + 1);
    RegCloseKey(key);
    printf("vmlab-agent registered in RunServices: %s\n", exe);
    if (port_instance_running()) {
        printf("an agent already serves %s; %s starts at the next boot\n", port_label(), exe);
        return 0;
    }
    /* Start it now, detached, so the build's handshake needs no reboot. */
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    fmt(cmd, sizeof cmd, "\"%s\"", exe);
    if (CreateProcessA(NULL, cmd, NULL, NULL, FALSE, DETACHED_PROCESS, NULL, NULL, &si, &pi)) {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    return 0;
}

#endif
