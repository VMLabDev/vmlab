/*
 * The Wayland compositor of asahi Z30 (hv/docs/plans/phase-asahi/DESIGN.md,
 * row Z30): a desktop on DRM/KMS with software rendering, ours (MIT).
 *
 * It serves wl_compositor and wl_shm to its clients, copies each committed
 * shm buffer, and composes in software, on the CPU, the desktop into one of
 * two dumb buffers: a background, a square that moves with each flip, and
 * each client surface with a frame around it. That buffer goes on the
 * primary plane. A panel with alpha, drawn once, goes on the overlay plane,
 * and the first commit sets the CRTC's colour matrix (CTM), which trades red
 * and blue. Every commit is an atomic page flip that asks for its event; the
 * next frame is composed when the event of the last arrives, and the
 * clients' frame callbacks are answered then. So the flips are paced by the
 * display: on Apple's DCP each event is the driver's answer to one D589.
 *
 *   z30-compositor <flips>
 *
 * It waits for a client's first surface, flips <flips> times, prints
 * "z30 compositor: <n> page flips ..." and then holds the display without
 * committing until SIGTERM or SIGINT.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include <drm_fourcc.h>
#include <wayland-server-core.h>
#include <wayland-server-protocol.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

#define BACKGROUND 0x002040c0u /* red 0x20, green 0x40, blue 0xc0 */
#define FRAME_COLOUR 0x00d0d0d0u
#define MOVER 0x00ffffffu
#define PANEL_W 256
#define PANEL_H 128
#define PANEL_FILL 0x80008000u /* green 0x80 at alpha 0x80, premultiplied */
#define PANEL_EDGE 0xffffffffu
#define BORDER 4

struct dumb {
	uint32_t handle, fb, pitch, width, height;
	uint64_t size;
	uint32_t *pixels;
};

struct surface {
	struct wl_resource *resource;
	struct wl_resource *pending;
	struct wl_listener pending_gone;
	int attached;
	uint32_t *pixels;
	int width, height, x, y;
	struct wl_list frames; /* wl_callback resources asked for before commit */
	struct wl_list link;
};

static struct {
	struct wl_display *display;
	int fd;
	uint32_t crtc, connector, primary, overlay;
	drmModeModeInfo mode;
	struct dumb screen[2], panel;
	int back;
	uint32_t ctm_blob;
	int first_commit;
	int waiting;
	unsigned flips, target, started, reported;
	struct timespec first_flip, last_flip;
	struct wl_list surfaces;
	struct wl_list frames; /* committed, answered at the next flip */
	int placed;
	unsigned frames_answered;
} c;

static void die(const char *what)
{
	fprintf(stderr, "z30 compositor: %s: %s\n", what, strerror(errno));
	exit(1);
}

static uint32_t prop_id(uint32_t object, uint32_t type, const char *name)
{
	drmModeObjectProperties *props = drmModeObjectGetProperties(c.fd, object, type);
	uint32_t id = 0;
	for (uint32_t i = 0; props && i < props->count_props && !id; i++) {
		drmModePropertyRes *prop = drmModeGetProperty(c.fd, props->props[i]);
		if (prop && strcmp(prop->name, name) == 0)
			id = prop->prop_id;
		drmModeFreeProperty(prop);
	}
	drmModeFreeObjectProperties(props);
	if (!id) {
		fprintf(stderr, "z30 compositor: object %u has no property %s\n", object, name);
		exit(1);
	}
	return id;
}

static uint64_t prop_value(uint32_t object, uint32_t type, const char *name)
{
	drmModeObjectProperties *props = drmModeObjectGetProperties(c.fd, object, type);
	uint64_t value = UINT64_MAX;
	for (uint32_t i = 0; props && i < props->count_props; i++) {
		drmModePropertyRes *prop = drmModeGetProperty(c.fd, props->props[i]);
		if (prop && strcmp(prop->name, name) == 0)
			value = props->prop_values[i];
		drmModeFreeProperty(prop);
	}
	drmModeFreeObjectProperties(props);
	return value;
}

static void dumb_create(struct dumb *d, uint32_t width, uint32_t height, uint32_t format)
{
	uint64_t offset;
	uint32_t handles[4] = {0}, pitches[4] = {0}, offsets[4] = {0};
	if (drmModeCreateDumbBuffer(c.fd, width, height, 32, 0, &d->handle, &d->pitch, &d->size))
		die("a dumb buffer");
	handles[0] = d->handle;
	pitches[0] = d->pitch;
	if (drmModeAddFB2(c.fd, width, height, format, handles, pitches, offsets, &d->fb, 0))
		die("a framebuffer");
	if (drmModeMapDumbBuffer(c.fd, d->handle, &offset))
		die("the map of a dumb buffer");
	d->pixels = mmap(NULL, d->size, PROT_READ | PROT_WRITE, MAP_SHARED, c.fd, offset);
	if (d->pixels == MAP_FAILED)
		die("mmap of a dumb buffer");
	d->width = width;
	d->height = height;
}

static void kms_init(void)
{
	c.fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
	if (c.fd < 0)
		die("/dev/dri/card0");
	if (drmSetClientCap(c.fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1) ||
	    drmSetClientCap(c.fd, DRM_CLIENT_CAP_ATOMIC, 1))
		die("atomic modesetting");
	drmModeRes *res = drmModeGetResources(c.fd);
	if (!res)
		die("the resources");
	drmModeConnector *conn = NULL;
	for (int i = 0; i < res->count_connectors && !conn; i++) {
		conn = drmModeGetConnector(c.fd, res->connectors[i]);
		if (conn && (conn->connection != DRM_MODE_CONNECTED || !conn->encoder_id)) {
			drmModeFreeConnector(conn);
			conn = NULL;
		}
	}
	if (!conn) {
		fprintf(stderr, "z30 compositor: no connected connector with an encoder\n");
		exit(1);
	}
	c.connector = conn->connector_id;
	drmModeEncoder *enc = drmModeGetEncoder(c.fd, conn->encoder_id);
	if (!enc || !enc->crtc_id) {
		fprintf(stderr, "z30 compositor: the connector drives no CRTC\n");
		exit(1);
	}
	c.crtc = enc->crtc_id;
	drmModeCrtc *crtc = drmModeGetCrtc(c.fd, c.crtc);
	if (!crtc || !crtc->mode_valid) {
		fprintf(stderr, "z30 compositor: the CRTC has no mode\n");
		exit(1);
	}
	c.mode = crtc->mode;
	int index = -1;
	for (int i = 0; i < res->count_crtcs; i++)
		if (res->crtcs[i] == c.crtc)
			index = i;
	drmModePlaneRes *planes = drmModeGetPlaneResources(c.fd);
	for (uint32_t i = 0; planes && i < planes->count_planes; i++) {
		drmModePlane *plane = drmModeGetPlane(c.fd, planes->planes[i]);
		if (plane && index >= 0 && (plane->possible_crtcs & (1u << index))) {
			uint64_t type = prop_value(plane->plane_id, DRM_MODE_OBJECT_PLANE, "type");
			if (type == DRM_PLANE_TYPE_PRIMARY && !c.primary)
				c.primary = plane->plane_id;
			else if (type == DRM_PLANE_TYPE_OVERLAY && !c.overlay)
				c.overlay = plane->plane_id;
		}
		drmModeFreePlane(plane);
	}
	if (!c.primary || !c.overlay) {
		fprintf(stderr, "z30 compositor: the CRTC lacks a primary or an overlay plane\n");
		exit(1);
	}
	printf("z30 compositor: %s %ux%u@%u on CRTC %u, primary plane %u, overlay plane %u\n",
	       conn->connector_type == DRM_MODE_CONNECTOR_HDMIA ? "HDMI-A" : "connector",
	       c.mode.hdisplay, c.mode.vdisplay, c.mode.vrefresh, c.crtc, c.primary, c.overlay);
	for (int i = 0; i < 2; i++)
		dumb_create(&c.screen[i], c.mode.hdisplay, c.mode.vdisplay, DRM_FORMAT_XRGB8888);
	dumb_create(&c.panel, PANEL_W, PANEL_H, DRM_FORMAT_ARGB8888);
	for (uint32_t y = 0; y < PANEL_H; y++)
		for (uint32_t x = 0; x < PANEL_W; x++) {
			int edge = x < BORDER || y < BORDER || x >= PANEL_W - BORDER || y >= PANEL_H - BORDER;
			c.panel.pixels[y * (c.panel.pitch / 4) + x] = edge ? PANEL_EDGE : PANEL_FILL;
		}
	/* The CTM: S31.32 in sign and magnitude, rows of the output's red,
	 * green and blue. Red and blue trade places. */
	struct drm_color_ctm ctm = {{0}};
	ctm.matrix[2] = 1ull << 32;
	ctm.matrix[4] = 1ull << 32;
	ctm.matrix[6] = 1ull << 32;
	if (drmModeCreatePropertyBlob(c.fd, &ctm, sizeof(ctm), &c.ctm_blob))
		die("the CTM blob");
	c.first_commit = 1;
	drmModeFreeCrtc(crtc);
	drmModeFreeEncoder(enc);
	drmModeFreeConnector(conn);
	drmModeFreeResources(res);
	drmModeFreePlaneResources(planes);
}

static void fill(struct dumb *d, int x0, int y0, int w, int h, uint32_t colour)
{
	for (int y = y0 < 0 ? 0 : y0; y < y0 + h && y < (int)d->height; y++)
		for (int x = x0 < 0 ? 0 : x0; x < x0 + w && x < (int)d->width; x++)
			d->pixels[y * (d->pitch / 4) + x] = colour;
}

/* The desktop in software: the background, the square of this flip, and
 * each surface with its frame, the oldest first. */
static void compose(struct dumb *d)
{
	int w = d->width;
	fill(d, 0, 0, w, d->height, BACKGROUND);
	fill(d, (int)((c.flips * 8) % (unsigned)(w - 32)), 40, 32, 32, MOVER);
	struct surface *s;
	wl_list_for_each_reverse(s, &c.surfaces, link) {
		if (!s->pixels)
			continue;
		fill(d, s->x - BORDER, s->y - BORDER, s->width + 2 * BORDER, s->height + 2 * BORDER, FRAME_COLOUR);
		for (int y = 0; y < s->height && s->y + y < (int)d->height; y++) {
			int n = s->width;
			if (s->x + n > w)
				n = w - s->x;
			if (n > 0 && s->y + y >= 0)
				memcpy(&d->pixels[(s->y + y) * (d->pitch / 4) + s->x], &s->pixels[y * s->width],
				       (size_t)n * 4);
		}
	}
}

static void plane_props(drmModeAtomicReq *req, uint32_t plane, struct dumb *d, int x, int y)
{
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "FB_ID"), d->fb);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "CRTC_ID"), c.crtc);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "SRC_X"), 0);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "SRC_Y"), 0);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "SRC_W"), (uint64_t)d->width << 16);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "SRC_H"), (uint64_t)d->height << 16);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "CRTC_X"), (uint64_t)x);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "CRTC_Y"), (uint64_t)y);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "CRTC_W"), d->width);
	drmModeAtomicAddProperty(req, plane, prop_id(plane, DRM_MODE_OBJECT_PLANE, "CRTC_H"), d->height);
}

/* One frame: compose into the back buffer and flip to it, both planes in
 * one atomic commit that asks for its event. */
static void flip(void)
{
	struct dumb *d = &c.screen[c.back];
	compose(d);
	drmModeAtomicReq *req = drmModeAtomicAlloc();
	plane_props(req, c.primary, d, 0, 0);
	plane_props(req, c.overlay, &c.panel, c.mode.hdisplay - PANEL_W - 64, c.mode.vdisplay - PANEL_H - 64);
	if (c.first_commit)
		drmModeAtomicAddProperty(req, c.crtc, prop_id(c.crtc, DRM_MODE_OBJECT_CRTC, "CTM"), c.ctm_blob);
	if (drmModeAtomicCommit(c.fd, req, DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_ATOMIC_NONBLOCK, NULL))
		die("an atomic page flip");
	drmModeAtomicFree(req);
	if (c.first_commit)
		printf("z30 compositor: the CTM is set\n");
	c.first_commit = 0;
	c.back ^= 1;
	c.waiting = 1;
}

static double ms(struct timespec a, struct timespec b)
{
	return (b.tv_sec - a.tv_sec) * 1e3 + (b.tv_nsec - a.tv_nsec) / 1e6;
}

static void flipped(int fd, unsigned int frame, unsigned int sec, unsigned int usec, void *data)
{
	(void)fd, (void)frame, (void)sec, (void)usec, (void)data;
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	if (c.flips == 0)
		c.first_flip = now;
	c.last_flip = now;
	c.flips++;
	c.waiting = 0;
	uint32_t time = (uint32_t)(now.tv_sec * 1000 + now.tv_nsec / 1000000);
	struct wl_resource *cb, *next;
	wl_resource_for_each_safe(cb, next, &c.frames) {
		wl_callback_send_done(cb, time);
		wl_resource_destroy(cb);
		c.frames_answered++;
	}
	if (c.flips < c.target) {
		flip();
	} else if (!c.reported) {
		c.reported = 1;
		double span = ms(c.first_flip, c.last_flip);
		printf("z30 compositor: %u page flips, %.3f ms each after the first, %u frame callbacks answered\n",
		       c.flips, c.flips > 1 ? span / (c.flips - 1) : 0.0, c.frames_answered);
		fflush(stdout);
	}
}

static int drm_readable(int fd, uint32_t mask, void *data)
{
	(void)mask, (void)data;
	drmEventContext ev = {.version = 2, .page_flip_handler = flipped};
	drmHandleEvent(fd, &ev);
	return 0;
}

static int quit(int signal, void *data)
{
	(void)signal, (void)data;
	wl_display_terminate(c.display);
	return 0;
}

/* wl_callback: off the list when it goes. */
static void callback_gone(struct wl_resource *resource)
{
	wl_list_remove(wl_resource_get_link(resource));
}

static void pending_gone(struct wl_listener *listener, void *data)
{
	(void)data;
	struct surface *s = wl_container_of(listener, s, pending_gone);
	s->pending = NULL;
	wl_list_remove(&s->pending_gone.link);
	wl_list_init(&s->pending_gone.link);
}

static void resource_destroy(struct wl_client *client, struct wl_resource *resource)
{
	(void)client;
	wl_resource_destroy(resource);
}

static void surface_attach(struct wl_client *client, struct wl_resource *resource, struct wl_resource *buffer,
			   int32_t x, int32_t y)
{
	(void)client, (void)x, (void)y;
	struct surface *s = wl_resource_get_user_data(resource);
	wl_list_remove(&s->pending_gone.link);
	wl_list_init(&s->pending_gone.link);
	s->pending = buffer;
	s->attached = 1;
	if (buffer)
		wl_resource_add_destroy_listener(buffer, &s->pending_gone);
}

static void surface_damage(struct wl_client *client, struct wl_resource *resource, int32_t x, int32_t y,
			   int32_t w, int32_t h)
{
	(void)client, (void)resource, (void)x, (void)y, (void)w, (void)h;
}

static void surface_frame(struct wl_client *client, struct wl_resource *resource, uint32_t id)
{
	struct surface *s = wl_resource_get_user_data(resource);
	struct wl_resource *cb = wl_resource_create(client, &wl_callback_interface, 1, id);
	if (!cb) {
		wl_client_post_no_memory(client);
		return;
	}
	wl_resource_set_implementation(cb, NULL, NULL, callback_gone);
	wl_list_insert(s->frames.prev, wl_resource_get_link(cb));
}

static void surface_region(struct wl_client *client, struct wl_resource *resource, struct wl_resource *region)
{
	(void)client, (void)resource, (void)region;
}

static void surface_commit(struct wl_client *client, struct wl_resource *resource)
{
	(void)client;
	struct surface *s = wl_resource_get_user_data(resource);
	if (s->attached) {
		s->attached = 0;
		struct wl_shm_buffer *shm = s->pending ? wl_shm_buffer_get(s->pending) : NULL;
		if (shm) {
			int w = wl_shm_buffer_get_width(shm), h = wl_shm_buffer_get_height(shm);
			int stride = wl_shm_buffer_get_stride(shm);
			if (w != s->width || h != s->height) {
				free(s->pixels);
				s->pixels = calloc((size_t)w * h, 4);
				s->width = w;
				s->height = h;
			}
			wl_shm_buffer_begin_access(shm);
			const uint8_t *data = wl_shm_buffer_get_data(shm);
			for (int y = 0; y < h; y++)
				memcpy(&s->pixels[y * w], data + (size_t)y * stride, (size_t)w * 4);
			wl_shm_buffer_end_access(shm);
			wl_buffer_send_release(s->pending);
			if (!c.started)
				printf("z30 compositor: a client's surface of %dx%d at %d,%d\n", w, h, s->x, s->y);
		} else {
			free(s->pixels);
			s->pixels = NULL;
		}
		wl_list_remove(&s->pending_gone.link);
		wl_list_init(&s->pending_gone.link);
		s->pending = NULL;
	}
	/* The frame callbacks are answered at the next flip. */
	wl_list_insert_list(c.frames.prev, &s->frames);
	wl_list_init(&s->frames);
	if (!c.started && s->pixels) {
		c.started = 1;
		flip();
	} else if (c.reported) {
		/* The display is held: nothing more is shown, and the callbacks
		 * are answered so that a client does not wait on them. */
		struct wl_resource *cb, *next;
		wl_resource_for_each_safe(cb, next, &c.frames) {
			wl_callback_send_done(cb, 0);
			wl_resource_destroy(cb);
		}
	}
}

static void surface_transform(struct wl_client *client, struct wl_resource *resource, int32_t value)
{
	(void)client, (void)resource, (void)value;
}

static void surface_offset(struct wl_client *client, struct wl_resource *resource, int32_t x, int32_t y)
{
	(void)client, (void)resource, (void)x, (void)y;
}

static const struct wl_surface_interface surface_impl = {
	.destroy = resource_destroy,
	.attach = surface_attach,
	.damage = surface_damage,
	.frame = surface_frame,
	.set_opaque_region = surface_region,
	.set_input_region = surface_region,
	.commit = surface_commit,
	.set_buffer_transform = surface_transform,
	.set_buffer_scale = surface_transform,
	.damage_buffer = surface_damage,
	.offset = surface_offset,
};

static void surface_gone(struct wl_resource *resource)
{
	struct surface *s = wl_resource_get_user_data(resource);
	struct wl_resource *cb, *next;
	wl_resource_for_each_safe(cb, next, &s->frames)
		wl_resource_destroy(cb);
	wl_list_remove(&s->pending_gone.link);
	wl_list_remove(&s->link);
	free(s->pixels);
	free(s);
}

static void create_surface(struct wl_client *client, struct wl_resource *resource, uint32_t id)
{
	struct surface *s = calloc(1, sizeof(*s));
	if (!s) {
		wl_client_post_no_memory(client);
		return;
	}
	s->resource = wl_resource_create(client, &wl_surface_interface, wl_resource_get_version(resource), id);
	if (!s->resource) {
		free(s);
		wl_client_post_no_memory(client);
		return;
	}
	wl_list_init(&s->frames);
	wl_list_init(&s->pending_gone.link);
	s->pending_gone.notify = pending_gone;
	s->x = 200 + 40 * c.placed;
	s->y = 150 + 40 * c.placed;
	c.placed++;
	wl_list_insert(&c.surfaces, &s->link);
	wl_resource_set_implementation(s->resource, &surface_impl, s, surface_gone);
}

static void region_add(struct wl_client *client, struct wl_resource *resource, int32_t x, int32_t y, int32_t w,
		       int32_t h)
{
	(void)client, (void)resource, (void)x, (void)y, (void)w, (void)h;
}

static const struct wl_region_interface region_impl = {
	.destroy = resource_destroy,
	.add = region_add,
	.subtract = region_add,
};

static void create_region(struct wl_client *client, struct wl_resource *resource, uint32_t id)
{
	struct wl_resource *region = wl_resource_create(client, &wl_region_interface, 1, id);
	(void)resource;
	if (!region) {
		wl_client_post_no_memory(client);
		return;
	}
	wl_resource_set_implementation(region, &region_impl, NULL, NULL);
}

static const struct wl_compositor_interface compositor_impl = {
	.create_surface = create_surface,
	.create_region = create_region,
};

static void bind_compositor(struct wl_client *client, void *data, uint32_t version, uint32_t id)
{
	(void)data;
	struct wl_resource *resource = wl_resource_create(client, &wl_compositor_interface, version, id);
	if (!resource) {
		wl_client_post_no_memory(client);
		return;
	}
	wl_resource_set_implementation(resource, &compositor_impl, NULL, NULL);
}

int main(int argc, char **argv)
{
	setvbuf(stdout, NULL, _IOLBF, 0);
	c.target = argc > 1 ? (unsigned)strtoul(argv[1], NULL, 10) : 120;
	if (c.target == 0)
		c.target = 1;
	wl_list_init(&c.surfaces);
	wl_list_init(&c.frames);
	kms_init();
	c.display = wl_display_create();
	if (!c.display)
		die("a display");
	const char *socket = wl_display_add_socket_auto(c.display);
	if (!socket)
		die("the socket");
	if (wl_display_init_shm(c.display))
		die("wl_shm");
	if (!wl_global_create(c.display, &wl_compositor_interface, 4, NULL, bind_compositor))
		die("wl_compositor");
	struct wl_event_loop *loop = wl_display_get_event_loop(c.display);
	wl_event_loop_add_fd(loop, c.fd, WL_EVENT_READABLE, drm_readable, NULL);
	wl_event_loop_add_signal(loop, SIGTERM, quit, NULL);
	wl_event_loop_add_signal(loop, SIGINT, quit, NULL);
	printf("z30 compositor: serving %s, %u page flips once a surface is mapped\n", socket, c.target);
	wl_display_run(c.display);
	printf("z30 compositor: done after %u page flips\n", c.flips);
	wl_display_destroy_clients(c.display);
	wl_display_destroy(c.display);
	return 0;
}
