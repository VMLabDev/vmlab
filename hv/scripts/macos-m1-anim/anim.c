/* anim.c: card 3168. A changing picture of 320x200 drawn in software, with a counter in it, shown in a window of 640x480 the way
   Chocolate Doom does it with SDL2: 8-bit picture -> ARGB texture -> a target of 640x600 (nearest) -> the window (linear).
   anim <pictures a second, 0 = as many as it can> <seconds> <vsync 0|1> <id 0..127> <log file> [cpu]
   With "cpu" it only draws and converts, with no window. The space key flips the top bit of the counter word. */
#include <SDL2/SDL.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <time.h>
#define W 320
#define H 200
static uint8_t pic[H][W];
static uint32_t argb[H][W];
static const uint32_t pal[10] = {0xff101010, 0xffb02020, 0xff20a030, 0xff3050c0, 0xffc0a020, 0xff8040a0, 0xff30a0a0, 0xffd0d0d0, 0xff000000, 0xffffffff};
static int tri(unsigned n, int period, int amp) { int p = n % period; return (p < period / 2 ? p : period - p) * amp / (period / 2); }
static void draw(uint32_t word, uint32_t n) {
    uint32_t rows[3] = {0xa5c396f0u, word, ~word};
    for (int y = 0; y < 48; y++) for (int x = 0; x < W; x++) pic[y][x] = 8 + ((rows[y / 16] >> (31 - x / 10)) & 1);
    int c = 160 + tri(n, 400, 200), s = 40 + tri(n, 260, 180);
    for (int y = 48; y < H; y++) {
        int u = -y * s + (int)(n % 100000) * 331, v = y * c + (int)(n % 100000) * 173;
        for (int x = 0; x < W; x++) { pic[y][x] = ((u >> 12) ^ (v >> 12)) & 7; u += c; v += s; }
    }
}
static void convert(void) { for (int y = 0; y < H; y++) for (int x = 0; x < W; x++) argb[y][x] = pal[pic[y][x]]; }
static uint64_t now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000ull + t.tv_nsec; }
static double cpu(void) { struct rusage r; getrusage(RUSAGE_SELF, &r); return r.ru_utime.tv_sec + r.ru_stime.tv_sec + (r.ru_utime.tv_usec + r.ru_stime.tv_usec) / 1e6; }
struct row { uint32_t n; uint32_t at_us, draw, up, copy, pres; };
int main(int argc, char **argv) {
    if (argc < 6) return 2;
    int fps = atoi(argv[1]), secs = atoi(argv[2]), vs = atoi(argv[3]); uint32_t id = (uint32_t)atoi(argv[4]) & 127, flip = 0, n = 0;
    FILE *f = fopen(argv[5], "w"); if (!f) return 3;
    size_t cap = 400000; struct row *R = malloc(cap * sizeof *R);
    if (argc > 6) {
        uint64_t t0 = now(); double c0 = cpu();
        while (now() - t0 < secs * 1000000000ull) { draw(id << 24 | n, n); convert(); n++; }
        fprintf(f, "cpu-only %u pictures in %.3f s, cpu %.3f s, check %u\n", n, (now() - t0) / 1e9, cpu() - c0, argb[100][100]); fclose(f); return 0;
    }
    if (SDL_Init(SDL_INIT_VIDEO)) { fprintf(f, "init: %s\n", SDL_GetError()); fclose(f); return 4; }
    SDL_Window *w = SDL_CreateWindow("card 3168", 300, 200, 640, 480, 0);
    SDL_Renderer *r = w ? SDL_CreateRenderer(w, -1, SDL_RENDERER_TARGETTEXTURE | (vs ? SDL_RENDERER_PRESENTVSYNC : 0)) : 0;
    if (!r) { fprintf(f, "window: %s\n", SDL_GetError()); fclose(f); return 5; }
    SDL_RendererInfo ri; SDL_GetRendererInfo(r, &ri); int ow, oh; SDL_GetRendererOutputSize(r, &ow, &oh); SDL_version v; SDL_GetVersion(&v);
    SDL_SetHint(SDL_HINT_RENDER_SCALE_QUALITY, "nearest"); SDL_Texture *a = SDL_CreateTexture(r, SDL_PIXELFORMAT_ARGB8888, SDL_TEXTUREACCESS_STREAMING, W, H);
    SDL_SetHint(SDL_HINT_RENDER_SCALE_QUALITY, "linear"); SDL_Texture *b = SDL_CreateTexture(r, SDL_PIXELFORMAT_ARGB8888, SDL_TEXTUREACCESS_TARGET, 640, 600);
    if (!a || !b) { fprintf(f, "texture: %s\n", SDL_GetError()); fclose(f); return 6; }
    SDL_RaiseWindow(w);
    fprintf(f, "sdl %d.%d.%d renderer %s flags %x output %dx%d want %d vsync %d\n", v.major, v.minor, v.patch, ri.name, ri.flags, ow, oh, fps, vs);
    uint64_t t0 = now(); double c0 = cpu(); int bad = 0; long tic = -1;
    for (;;) {
        SDL_Event e;
        while (SDL_PollEvent(&e)) { if (e.type == SDL_QUIT) goto end; if (e.type == SDL_KEYDOWN && !e.key.repeat && e.key.keysym.sym == SDLK_SPACE) flip ^= 1; }
        if (fps) { for (;;) { long k = (long)((now() - t0) * fps / 1000000000ull); if (k != tic) { tic = k; break; } SDL_Delay(1); } }
        uint64_t t1 = now(); if (t1 - t0 >= secs * 1000000000ull || n >= cap) break;
        draw(flip << 31 | id << 24 | n, n); convert(); uint64_t t2 = now();
        bad += SDL_UpdateTexture(a, 0, argb, W * 4) != 0; uint64_t t3 = now();
        SDL_SetRenderTarget(r, b); SDL_RenderCopy(r, a, 0, 0); SDL_SetRenderTarget(r, 0); SDL_RenderClear(r); bad += SDL_RenderCopy(r, b, 0, 0) != 0; uint64_t t4 = now();
        SDL_RenderPresent(r); uint64_t t5 = now();
        R[n] = (struct row){n, (uint32_t)((t1 - t0) / 1000), (uint32_t)((t2 - t1) / 1000), (uint32_t)((t3 - t2) / 1000), (uint32_t)((t4 - t3) / 1000), (uint32_t)((t5 - t4) / 1000)}; n++;
    }
end:
    fprintf(f, "drew %u in %.3f s, cpu %.3f s, errors %d, last tic %ld\n", n, (now() - t0) / 1e9, cpu() - c0, bad, tic);
    for (uint32_t i = 0; i < n; i++) fprintf(f, "%u %u %u %u %u %u\n", R[i].n, R[i].at_us, R[i].draw, R[i].up, R[i].copy, R[i].pres);
    fclose(f); SDL_Quit(); return 0;
}
