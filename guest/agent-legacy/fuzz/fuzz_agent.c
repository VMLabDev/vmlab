/* The fuzz target `legacy_agent` (P70 of docs/reviews/fuzz-coverage.md):
 * the legacy agent's own loop, agent_run() in agent.c, over what a host
 * sends down its port, with the frame decoder (wire.c) and the JSON reader
 * (json.c) it uses. The platform is a stub: the port reads the input, a
 * child process is a counter that prints and exits, the clock and the
 * machine do nothing.
 *
 * The input's first byte is how many bytes one port read hands over at
 * most (1 to 256), so a frame arrives split at every place. The rest is the
 * host's bytes. When they run out the port has nothing for a few rounds,
 * so the sessions pump and exit, and then fails, which ends agent_run.
 *
 * The oracle adds to the sanitizers: every frame the agent writes decodes
 * and stays within the protocol's cap, every control message in it parses
 * as a JSON object with the agent's own reader, a clock set is a real
 * civil time, and a session's process is never used after it is freed.
 *
 * Built by scripts/fuzz.sh with clang and -fsanitize=fuzzer,address. With
 * -DFUZZ_STANDALONE it has a main that runs each file named on its command
 * line once, which the conformance tests (src/labd/legacy_agent_tests.rs)
 * build with the host's cc to run the seeds and every kept reproducer. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "agent.h"
#include "json.h"
#include "plat.h"
#include "wire.h"

#define IDLE_ROUNDS 16

static const unsigned char *in_data;
static unsigned long in_len, in_pos, in_chunk;
static int idle;
static unsigned long now_ms;

/* The decoder of what the agent writes. */
static unsigned char out_buf[WIRE_HEADER_LEN + WIRE_MAX_PAYLOAD];
static struct wire_decoder out_dec;
static struct json_tok out_toks[512];

static void fail(const char *what)
{
    fprintf(stderr, "legacy_agent oracle: %s\n", what);
    abort();
}

/* ---- the port ------------------------------------------------------- */

int port_open(const char *spec, char *err, int errcap)
{
    (void)spec;
    (void)err;
    (void)errcap;
    return 0;
}

long port_read(void *buf, long cap)
{
    unsigned long n;
    if (in_pos >= in_len) {
        if (idle++ < IDLE_ROUNDS)
            return 0;
        return -1;
    }
    n = in_len - in_pos;
    if (n > in_chunk)
        n = in_chunk;
    if (n > (unsigned long)cap)
        n = (unsigned long)cap;
    memcpy(buf, in_data + in_pos, n);
    in_pos += n;
    return (long)n;
}

/* Check each whole frame the agent has written so far. */
static void check_output(void)
{
    int kind, ntok;
    unsigned long channel, len;
    const unsigned char *payload;
    while (wire_next(&out_dec, &kind, &channel, &payload, &len)) {
        if (kind == WIRE_KIND_CTRL) {
            if (channel != 0)
                fail("a control frame off channel 0");
            ntok = json_parse((const char *)payload, (int)len, out_toks,
                              (int)(sizeof out_toks / sizeof out_toks[0]));
            if (ntok < 1 || out_toks[0].type != JSON_OBJECT)
                fail("a control message that is not a JSON object");
            if (json_get((const char *)payload, out_toks, ntok, 0, "event") < 0)
                fail("a control message without an event");
        } else if (channel == 0) {
            fail("a data frame on channel 0");
        }
        wire_consume(&out_dec);
    }
}

int port_write(const void *buf, long len)
{
    const unsigned char *p = (const unsigned char *)buf;
    if (len < 0)
        fail("a negative write");
    while (len > 0) {
        unsigned long room = wire_room(&out_dec), n = (unsigned long)len;
        if (room == 0)
            fail("the agent wrote a frame past the protocol's cap");
        if (n > room)
            n = room;
        wire_push(&out_dec, p, n);
        p += n;
        len -= (long)n;
        check_output();
    }
    return 0;
}

void port_close(void)
{
}

unsigned long plat_now_ms(void)
{
    now_ms += 7;
    return now_ms;
}

void plat_sleep_ms(int ms)
{
    now_ms += (unsigned long)ms;
}

/* ---- a child process ------------------------------------------------ */

#define PROC_MAGIC 0x50524f43UL

struct plat_proc {
    unsigned long magic;
    long out_left, err_left; /* bytes still to print */
    int polls;               /* polls until it exits */
    long code;
    unsigned long queued;    /* stdin bytes not yet reported consumed */
    int in_closed, killed;
};

static int procs_live;

static struct plat_proc *live(struct plat_proc *p)
{
    if (!p || p->magic != PROC_MAGIC)
        fail("a process used that is not live");
    return p;
}

struct plat_proc *proc_start(const struct exec_spec *spec, char *err, int errcap,
                             void (*opened)(unsigned long), unsigned long id)
{
    struct plat_proc *p;
    int i;
    unsigned long sum = 0;
    if (spec->argc < 1 || !spec->argv[0] || spec->argv[spec->argc])
        fail("an argv without its terminator");
    for (i = 0; i < spec->nenv; i++)
        if (!strchr(spec->env[i], '='))
            fail("an env entry without '='");
    if (strncmp(spec->argv[0], "fail", 4) == 0) {
        strncpy(err, "exec: no such program", (size_t)errcap - 1);
        err[errcap - 1] = 0;
        return NULL;
    }
    for (i = 0; i < spec->argc; i++)
        sum += (unsigned long)strlen(spec->argv[i]);
    p = (struct plat_proc *)calloc(1, sizeof *p);
    if (!p)
        abort();
    p->magic = PROC_MAGIC;
    p->out_left = (long)(sum * 97UL % 20000UL);
    p->err_left = (long)(spec->nenv * 31 % 5000);
    p->polls = (int)(sum % 13);
    p->code = (long)sum - 3;
    procs_live++;
    opened(id);
    return p;
}

long proc_read(struct plat_proc *p, int which, void *buf, long cap)
{
    long *left = which ? &live(p)->err_left : &live(p)->out_left;
    long n;
    if (cap <= 0)
        fail("a read of no bytes");
    if (*left == 0)
        return p->polls > 0 ? 0 : -1;
    n = *left < cap ? *left : cap;
    memset(buf, which ? 'e' : 'o', (size_t)n);
    *left -= n;
    return n;
}

long proc_output_pending(struct plat_proc *p, int which)
{
    return which ? live(p)->err_left : live(p)->out_left;
}

void proc_write_in(struct plat_proc *p, const void *buf, long len)
{
    (void)buf;
    if (live(p)->in_closed || len <= 0)
        return;
    p->queued += (unsigned long)len;
}

unsigned long proc_consumed(struct plat_proc *p)
{
    unsigned long n = live(p)->queued;
    p->queued = 0;
    return n;
}

void proc_close_in(struct plat_proc *p)
{
    live(p)->in_closed = 1;
}

int proc_exited(struct plat_proc *p, long *code)
{
    if (live(p)->killed || p->polls-- <= 0) {
        *code = p->code;
        return 1;
    }
    return 0;
}

void proc_kill(struct plat_proc *p)
{
    live(p)->killed = 1;
}

void proc_free(struct plat_proc *p)
{
    live(p)->magic = 0;
    procs_live--;
    free(p);
}

/* ---- the machine ---------------------------------------------------- */

const char *plat_os_tag(void)
{
    return "linux";
}

void plat_os_info(struct os_info *info)
{
    strcpy(info->id, "fuzz");
    strcpy(info->name, "Fuzz \"Linux\"\n");
    strcpy(info->version, "1");
    strcpy(info->kernel, "0.0");
    strcpy(info->arch, "i386");
    strcpy(info->hostname, "\x01host");
}

int plat_shutdown(const char *mode)
{
    if (strcmp(mode, "powerdown") && strcmp(mode, "reboot") && strcmp(mode, "halt"))
        fail("a shutdown of another mode");
    return mode[0] == 'h' ? -1 : 0;
}

int plat_set_time(const struct plat_time *t, char *err, int errcap)
{
    if (t->year < 1970 || t->year > 2106 || t->month < 1 || t->month > 12 || t->day < 1 ||
        t->day > 31 || t->weekday < 0 || t->weekday > 6 || t->hour < 0 || t->hour > 23 ||
        t->minute < 0 || t->minute > 59 || t->second < 0 || t->second > 59)
        fail("a clock set to no civil time");
    if (t->unix_seconds % 3 == 0) {
        strncpy(err, "set_time: refused", (size_t)errcap - 1);
        err[errcap - 1] = 0;
        return -1;
    }
    return 0;
}

void plat_log(const char *msg)
{
    (void)msg;
}

/* ---- the entry ------------------------------------------------------ */

int LLVMFuzzerTestOneInput(const unsigned char *data, size_t size);

int LLVMFuzzerTestOneInput(const unsigned char *data, size_t size)
{
    if (size < 1)
        return 0;
    in_chunk = (unsigned long)data[0] + 1;
    in_data = data + 1;
    in_len = (unsigned long)size - 1;
    in_pos = 0;
    idle = 0;
    wire_decoder_init(&out_dec, out_buf, sizeof out_buf, NULL);
    if (agent_run() != -1)
        fail("agent_run ended other than by the port failing");
    if (procs_live != 0)
        fail("a process outlived the agent's loop");
    return 0;
}

#ifdef FUZZ_STANDALONE
int main(int argc, char **argv)
{
    int i;
    for (i = 1; i < argc; i++) {
        FILE *f = fopen(argv[i], "rb");
        unsigned char *buf;
        long n;
        if (!f || fseek(f, 0, SEEK_END) != 0 || (n = ftell(f)) < 0 ||
            fseek(f, 0, SEEK_SET) != 0) {
            fprintf(stderr, "cannot read %s\n", argv[i]);
            return 2;
        }
        buf = (unsigned char *)malloc((size_t)n + 1);
        if (!buf || fread(buf, 1, (size_t)n, f) != (size_t)n) {
            fprintf(stderr, "cannot read %s\n", argv[i]);
            return 2;
        }
        fclose(f);
        LLVMFuzzerTestOneInput(buf, (size_t)n);
        free(buf);
        printf("ok %s\n", argv[i]);
    }
    return 0;
}
#endif
