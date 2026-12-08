/*
 * The Wayland client of asahi Z30 (hv/docs/plans/phase-asahi/DESIGN.md,
 * row Z30), ours (MIT): one surface of 320x240 in XRGB8888 from wl_shm,
 * drawn in software, a new frame at each frame callback of the compositor.
 * The surface is red 0xc0, green 0x30, blue 0x30, with a white bar that
 * moves along its upper half.
 *
 *   z30-client
 *
 * It prints the frames shown every 60 frames, and runs until the
 * compositor goes.
 */
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#include <wayland-client.h>

#define W 320
#define H 240
#define COLOUR 0x00c03030u

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct wl_surface *surface;
static struct wl_buffer *buffers[2];
static int busy[2];
static uint32_t *pixels[2];
static unsigned frame;

static void global(void *data, struct wl_registry *registry, uint32_t name, const char *interface,
		   uint32_t version)
{
	(void)data, (void)version;
	if (strcmp(interface, wl_compositor_interface.name) == 0)
		compositor = wl_registry_bind(registry, name, &wl_compositor_interface, 4);
	else if (strcmp(interface, wl_shm_interface.name) == 0)
		shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
}

static void global_remove(void *data, struct wl_registry *registry, uint32_t name)
{
	(void)data, (void)registry, (void)name;
}

static const struct wl_registry_listener registry_listener = {global, global_remove};

static void released(void *data, struct wl_buffer *buffer)
{
	(void)buffer;
	busy[(intptr_t)data] = 0;
}

static const struct wl_buffer_listener buffer_listener = {released};

static void draw(void);

static void done(void *data, struct wl_callback *callback, uint32_t time)
{
	(void)data, (void)time;
	wl_callback_destroy(callback);
	frame++;
	if (frame == 1 || frame % 60 == 0)
		printf("z30 client: %u frames shown\n", frame);
	draw();
}

static const struct wl_callback_listener frame_listener = {done};

static void draw(void)
{
	int b = busy[0] ? 1 : 0;
	if (busy[b]) {
		fprintf(stderr, "z30 client: no free buffer\n");
		exit(1);
	}
	uint32_t *p = pixels[b];
	for (int i = 0; i < W * H; i++)
		p[i] = COLOUR;
	int bar = (int)((frame * 4) % (W - 16));
	for (int y = 0; y < H / 2; y++)
		for (int x = bar; x < bar + 16; x++)
			p[y * W + x] = 0x00ffffffu;
	busy[b] = 1;
	wl_surface_attach(surface, buffers[b], 0, 0);
	wl_surface_damage_buffer(surface, 0, 0, W, H);
	wl_callback_add_listener(wl_surface_frame(surface), &frame_listener, NULL);
	wl_surface_commit(surface);
}

int main(void)
{
	setvbuf(stdout, NULL, _IOLBF, 0);
	struct wl_display *display = wl_display_connect(NULL);
	if (!display) {
		perror("z30 client: wl_display_connect");
		return 1;
	}
	struct wl_registry *registry = wl_display_get_registry(display);
	wl_registry_add_listener(registry, &registry_listener, NULL);
	wl_display_roundtrip(display);
	if (!compositor || !shm) {
		fprintf(stderr, "z30 client: no wl_compositor or wl_shm\n");
		return 1;
	}
	size_t size = (size_t)W * H * 4;
	int fd = memfd_create("z30-client", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, (off_t)(2 * size))) {
		perror("z30 client: memfd");
		return 1;
	}
	uint8_t *map = mmap(NULL, 2 * size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (map == MAP_FAILED) {
		perror("z30 client: mmap");
		return 1;
	}
	struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, (int32_t)(2 * size));
	for (intptr_t b = 0; b < 2; b++) {
		buffers[b] = wl_shm_pool_create_buffer(pool, (int32_t)(b * size), W, H, W * 4, WL_SHM_FORMAT_XRGB8888);
		wl_buffer_add_listener(buffers[b], &buffer_listener, (void *)b);
		pixels[b] = (uint32_t *)(map + b * size);
	}
	surface = wl_compositor_create_surface(compositor);
	draw();
	while (wl_display_dispatch(display) != -1)
		;
	printf("z30 client: the compositor is gone after %u frames\n", frame);
	return 0;
}
