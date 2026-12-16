#include <assert.h>
#include <errno.h>
#include <string.h>
#include <strings.h>

#define stricmp strcasecmp
#define P_WAIT 0

static int calls;
static int spawnvp(int mode, const char *name, const char *const *argv)
{
    assert(mode == P_WAIT);
    calls++;
    if (!strcmp(name, "RUN.EXE")) {
        assert(!strcmp(argv[1], "a>out|b<in\""));
        return 42;
    }
    if (!strcmp(name, "COMMAND.COM"))
        return 0;
    errno = !strcmp(name, "DENIED.COM") ? EACCES : ENOENT;
    return -1;
}

union REGS {
    struct { unsigned char ah; } h;
};

static int flushed, resets, poweroffs;

static void int386(int interrupt, union REGS *in, union REGS *out)
{
    (void)out;
    assert(interrupt == 0x21 && in->h.ah == 0x0D && !flushed);
    flushed = 1;
}

static void outp(int port, int value)
{
    assert(flushed && port == 0x64 && value == 0xFE);
    flushed = 0;
    resets++;
}

static int apm_power_off(void)
{
    assert(flushed);
    flushed = 0;
    poweroffs++;
    return -1;
}

#include "../src/dos_support.h"

static void check_exec(void)
{
    char arg[127];
    char *argv[] = { "MISSING", "a>out|b<in\"", NULL };
    char message[256];
    FILE *errors = tmpfile();
    assert(errors);
    assert(dos_spawn(argv, errors) == 127);
    assert(calls == 2);
    argv[0] = "DENIED";
    assert(dos_spawn(argv, errors) == 126);
    assert(calls == 3);
    rewind(errors);
    assert(fgets(message, sizeof message, errors));
    assert(strstr(message, "MISSING") && strstr(message, strerror(ENOENT)));
    assert(fgets(message, sizeof message, errors));
    assert(strstr(message, "DENIED") && strstr(message, strerror(EACCES)));
    assert(!strstr(message, argv[1]));
    assert(fseek(errors, 0, SEEK_END) == 0);
    argv[0] = "RUN";
    assert(dos_spawn(argv, errors) == 42);
    argv[0] = "RUN.BAT";
    assert(dos_spawn(argv, errors) == 126);
    argv[0] = "COMMAND.COM";
    argv[1] = arg;
    memset(arg, 'x', 126);
    arg[126] = 0;
    assert(dos_spawn(argv, errors) == 126);
    arg[125] = 0;
    assert(dos_spawn(argv, errors) == 0);
    assert(calls == 6);
    fclose(errors);
}

static void check_install(const char *path, const char *before, const char *after)
{
    char buf[256];
    FILE *file;
    if (before) {
        file = fopen(path, "wb");
        assert(file && fputs(before, file) >= 0 && !fclose(file));
    }
    assert(dos_register(path) == 0);
    assert(dos_register(path) == 0);
    file = fopen(path, "rb");
    assert(file && fread(buf, 1, sizeof buf, file) == strlen(after));
    assert(!memcmp(buf, after, strlen(after)));
    fclose(file);
}

int main(void)
{
    assert(plat_shutdown("reboot") == 0 && resets == 1);
    assert(plat_shutdown("powerdown") == -1 && poweroffs == 1);
    assert(plat_shutdown("halt") == -1 && poweroffs == 2);
    check_exec();
    check_install("AUTOEXEC.BAT", NULL, "\r\nC:\\VMLAB\\VMLABAGT.EXE\r\n");
    check_install("FDAUTO.BAT", "REM VMLABAGT\r\n:END\032",
                  "REM VMLABAGT\r\n:END\r\nC:\\VMLAB\\VMLABAGT.EXE\r\n\032");
    check_install("FDAUTO.BAT", "c:\\vmlab\\vmlabagt.exe", "c:\\vmlab\\vmlabagt.exe");
    return 0;
}
