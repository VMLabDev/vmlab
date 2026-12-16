/* DOS adapter routines also exercised by the host with stub DOS calls. */
#include <ctype.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>

static int apm_power_off(void);

int plat_shutdown(const char *mode)
{
    union REGS r;
    /* DOS disk reset also drains SMARTDrive write-behind synchronously
     * (Microsoft KB Q82203). Do this before either hardware action. */
    memset(&r, 0, sizeof r);
    r.h.ah = 0x0D;
    int386(0x21, &r, &r);
    if (strcmp(mode, "reboot") == 0) {
        /* Pulse the keyboard controller's reset line. */
        outp(0x64, 0xFE);
        return 0;
    }
    /* "halt" has no distinct meaning here: power off. */
    return apm_power_off();
}

/* Only hand executable names to Watcom. Its extension search can dispatch
 * a .BAT via the shell even without an explicit system() call. */
static int dos_spawn(char **argv, FILE *errors)
{
    char name[260];
    const char *base = argv[0], *s, *ext;
    size_t len = strlen(base), tail = 0;
    int i, rc, error;

    /* Include the leading space and each argument separator in the PSP. */
    for (i = 1; argv[i]; i++) {
        tail += 1 + strlen(argv[i]);
        if (tail > 126 || strpbrk(argv[i], "\r\n")) {
            fprintf(errors, "exec: DOS command tail exceeds 126 bytes or contains a line break\n");
            return 126;
        }
    }
    for (s = base; *s; s++)
        if (*s == '\\' || *s == '/' || *s == ':')
            base = s + 1;
    ext = strrchr(base, '.');
    if (!*base || len + (ext ? 0 : 4) >= sizeof name) {
        fprintf(errors, "exec: invalid DOS program name\n");
        return 126;
    }
    if (ext && stricmp(ext, ".com") && stricmp(ext, ".exe")) {
        fprintf(errors, "exec: expected .COM or .EXE (use COMMAND.COM /C for batch files)\n");
        return 126;
    }
    strcpy(name, argv[0]);
    if (!ext)
        strcpy(name + len, ".COM");
    rc = spawnvp(P_WAIT, name, (const char *const *)argv);
    if (!ext && rc < 0 && errno == ENOENT) {
        strcpy(name + len, ".EXE");
        rc = spawnvp(P_WAIT, name, (const char *const *)argv);
    }
    if (rc >= 0)
        return rc;
    error = errno;
    fprintf(errors, "exec: %s: %s\n", argv[0], strerror(error));
    return error == ENOENT ? 127 : 126;
}

/* Read in binary mode to append before a DOS EOF marker. A bare final
 * label needs a line break before the startup command. */
static int dos_register(const char *path)
{
    static const char command[] = "C:\\VMLAB\\VMLABAGT.EXE";
    FILE *file = fopen(path, "r+b");
    size_t matched = 0;
    int c, result = 0;

    if (!file && errno == ENOENT)
        file = fopen(path, "w+b");
    if (!file)
        return -1;
    for (;;) {
        c = fgetc(file);
        if (c == EOF || c == 26 || c == '\r' || c == '\n') {
            if (matched == sizeof command - 1)
                break;
            if (c == EOF || c == 26) {
                if (ferror(file) || fseek(file, c == 26 ? -1L : 0L, SEEK_CUR)
                    || fprintf(file, "\r\n%s\r\n", command) < 0
                    || (c == 26 && fputc(c, file) == EOF))
                    result = -1;
                break;
            }
            matched = 0;
        } else if ((c == ' ' || c == '\t') && (!matched || matched == sizeof command - 1)) {
            continue;
        } else if (matched < sizeof command - 1 && toupper(c) == command[matched]) {
            matched++;
        } else {
            matched = sizeof command;
        }
    }
    if (fclose(file))
        return -1;
    return result;
}
