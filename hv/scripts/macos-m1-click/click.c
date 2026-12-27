/* Clicks from macOS with the times of the guest (card #3523). hv/scripts/click-latency.py drives it.
 *
 * It keeps an IOProc on the default output that plays silence, and reads commands from standard input:
 *   P                     answer PONG <now>
 *   G <frames> <clicks>   play clicks with a buffer of so many frames. For each: MARK <n> <call> at once, and at the end
 *                         CLICK <n> <call> <IOProc that wrote it> <time that macOS gives its first frame>, then
 *                         DONE <frames of the buffer>
 * All times are nanoseconds of mach_absolute_time. No SDK is needed, the frameworks are opened at run time:
 *   uvx --from ziglang==0.17.1 python-zig cc -target aarch64-macos.13.0 -O2 -o click click.c
 */
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct { uint32_t selector, scope, element; } Address;
typedef struct { double sample; uint64_t host; double rate; uint64_t word; uint8_t smpte[24]; uint32_t flags, reserved; } Stamp;
typedef struct { uint32_t channels, bytes; void *data; } Buffer;
typedef struct { uint32_t count; Buffer buffers[1]; } BufferList;
typedef int32_t (*IOProc)(uint32_t, const Stamp *, const BufferList *, const Stamp *, BufferList *, const Stamp *, void *);

static int32_t (*get)(uint32_t, const Address *, uint32_t, const void *, uint32_t *, void *);
static int32_t (*set)(uint32_t, const Address *, uint32_t, const void *, uint32_t, const void *);
static int32_t (*create)(uint32_t, IOProc, void *, void **);
static int32_t (*destroy)(uint32_t, void *);
static int32_t (*start)(uint32_t, void *);
static int32_t (*stop)(uint32_t, void *);

/* 2 ms at 48 kHz, a quarter of the full scale. */
enum { CLICK = 96, MOST = 1000 };
static _Atomic int wanted;
static _Atomic uint64_t wrote, output;

static uint64_t ns(uint64_t ticks) {
    static mach_timebase_info_data_t base;
    if (!base.denom) mach_timebase_info(&base);
    return (uint64_t)((__uint128_t)ticks * base.numer / base.denom);
}

static int32_t play(uint32_t device, const Stamp *now, const BufferList *in, const Stamp *in_time, BufferList *out,
                    const Stamp *out_time, void *data) {
    static int left;
    (void)device, (void)now, (void)in, (void)in_time, (void)data;
    if (atomic_exchange(&wanted, 0)) {
        left = CLICK;
        atomic_store(&output, out_time->host);
        atomic_store(&wrote, mach_absolute_time());
    }
    int frames = 0;
    for (uint32_t b = 0; b < out->count; b++) {
        Buffer *buffer = &out->buffers[b];
        float *samples = buffer->data;
        frames = (int)(buffer->bytes / 4 / buffer->channels);
        memset(samples, 0, buffer->bytes);
        for (int i = 0; i < frames && i < left; i++)
            for (uint32_t c = 0; c < buffer->channels; c++) samples[(uint32_t)i * buffer->channels + c] = 0.25f;
    }
    left = left > frames ? left - frames : 0;
    return 0;
}

static void check(int32_t error, const char *what) {
    if (!error) return;
    printf("FAILED %s %d\n", what, error);
    exit(1);
}

static void clicks(uint32_t frames, int count) {
    static uint64_t times[MOST][3];
    Address address = {'dOut', 'glob', 0};
    uint32_t device = 0, size = sizeof device;
    check(get(1, &address, 0, NULL, &size, &device), "the default output");
    address.selector = 'fsiz';
    check(set(device, &address, 0, NULL, sizeof frames, &frames), "the size of the buffer");
    size = sizeof frames;
    check(get(device, &address, 0, NULL, &size, &frames), "the size of the buffer");
    void *proc = NULL;
    check(create(device, play, NULL, &proc), "the IOProc");
    check(start(device, proc), "the start");
    sleep(2);
    for (int n = 0; n < count; n++) {
        usleep(350000 + arc4random_uniform(200000));
        atomic_store(&wrote, 0);
        uint64_t call = mach_absolute_time();
        atomic_store(&wanted, 1);
        printf("MARK %d %llu\n", n, ns(call));
        for (int i = 0; i < 1000 && !atomic_load(&wrote); i++) usleep(200);
        times[n][0] = ns(call), times[n][1] = ns(atomic_load(&wrote)), times[n][2] = ns(atomic_load(&output));
    }
    usleep(300000);
    check(stop(device, proc), "the stop");
    destroy(device, proc);
    for (int n = 0; n < count; n++) printf("CLICK %d %llu %llu %llu\n", n, times[n][0], times[n][1], times[n][2]);
    printf("DONE %u\n", frames);
}

int main(void) {
    void *audio = dlopen("/System/Library/Frameworks/CoreAudio.framework/CoreAudio", RTLD_NOW);
    if (!audio) return 2;
    get = (void *)dlsym(audio, "AudioObjectGetPropertyData");
    set = (void *)dlsym(audio, "AudioObjectSetPropertyData");
    create = (void *)dlsym(audio, "AudioDeviceCreateIOProcID");
    destroy = (void *)dlsym(audio, "AudioDeviceDestroyIOProcID");
    start = (void *)dlsym(audio, "AudioDeviceStart");
    stop = (void *)dlsym(audio, "AudioDeviceStop");
    if (!get || !set || !create || !destroy || !start || !stop) return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    char line[64];
    while (fgets(line, sizeof line, stdin)) {
        unsigned frames;
        int count;
        if (line[0] == 'P') printf("PONG %llu\n", ns(mach_absolute_time()));
        else if (sscanf(line, "G %u %d", &frames, &count) == 2 && count > 0 && count <= MOST) clicks(frames, count);
        else return 2;
    }
    return 0;
}
