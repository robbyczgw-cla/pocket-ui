// A file-backed framebuffer and a two-buffer KMS display. Mesa renders the window
// into a pbuffer. The DRM card is a FIFO, so withholding an event stalls a real poll.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <unistd.h>

static void record(const char *event) {
    FILE *f = fopen(getenv("TEST_SCANOUT"), "a");
    fprintf(f, "%s\n", event);
    fclose(f);
}

#ifdef FB_ONLY
#include <linux/fb.h>
#include <stdarg.h>
#include <sys/ioctl.h>

int ioctl(int fd, unsigned long request, ...) {
    va_list args;
    va_start(args, request);
    void *arg = va_arg(args, void *);
    va_end(args);
    if (request == FBIOGET_VSCREENINFO) {
        *(struct fb_var_screeninfo *)arg = (struct fb_var_screeninfo) {
            .xres = 64, .yres = 48, .xres_virtual = 64, .yres_virtual = 48, .bits_per_pixel = 32,
            .red = {16, 8, 0}, .green = {8, 8, 0}, .blue = {0, 8, 0}
        };
    } else if (request == FBIOGET_FSCREENINFO) {
        *(struct fb_fix_screeninfo *)arg = (struct fb_fix_screeninfo) {.smem_len = 64 * 48 * 4, .line_length = 64 * 4};
    } else if (request == FBIO_WAITFORVSYNC) {
        record("fbdev vsync");
    } else if (request != FBIOPAN_DISPLAY) {
        int (*next)(int, unsigned long, ...) = dlsym(RTLD_NEXT, "ioctl");
        return next(fd, request, arg);
    }
    return 0;
}
#else
#include <EGL/egl.h>
#include <string.h>
#define XR24 0x34325258

// Advertise Mesa's offscreen RGB config as an XRGB8888 window.
__eglMustCastToProperFunctionPointerType eglGetProcAddress(const char *name) {
    if (!strcmp(name, "eglGetPlatformDisplayEXT")) return NULL;
    typeof(eglGetProcAddress) *next = dlsym(RTLD_NEXT, "eglGetProcAddress");
    return next(name);
}
EGLDisplay eglGetDisplay(EGLNativeDisplayType device) {
    typeof(eglGetDisplay) *next = dlsym(RTLD_NEXT, "eglGetDisplay");
    return next(EGL_DEFAULT_DISPLAY);
}
EGLBoolean eglChooseConfig(EGLDisplay d, const EGLint *attrs, EGLConfig *out, EGLint n, EGLint *count) {
    typeof(eglChooseConfig) *next = dlsym(RTLD_NEXT, "eglChooseConfig");
    return next(d, (EGLint[]){EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, attrs[3],
        EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_NONE}, out, n, count);
}
EGLBoolean eglGetConfigAttrib(EGLDisplay d, EGLConfig config, EGLint attr, EGLint *value) {
    if (attr != EGL_NATIVE_VISUAL_ID) return EGL_FALSE;
    *value = XR24;
    return EGL_TRUE;
}
EGLSurface eglCreateWindowSurface(EGLDisplay d, EGLConfig config, EGLNativeWindowType window, const EGLint *attrs) {
    return eglCreatePbufferSurface(d, config, (EGLint[]){EGL_WIDTH, 64, EGL_HEIGHT, 48, EGL_NONE});
}

struct buffer { void *data; void (*destroy)(void *, void *); int locked; };
static struct buffer buffers[2];
void *gbm_create_device(int fd) { return buffers; }
void gbm_device_destroy(void *device) {}
int gbm_device_is_format_supported(void *device, unsigned format, unsigned usage) { return format == XR24; }
void *gbm_surface_create(void *device, unsigned w, unsigned h, unsigned fmt, unsigned flags) { return buffers; }
void gbm_surface_destroy(void *s) {
    for (struct buffer *b = buffers; b < buffers + 2; ++b) {
        if (b->locked) abort();
        if (b->destroy) b->destroy(b, b->data);
    }
    record("destroy");
}
void *gbm_surface_lock_front_buffer(void *s) {
    struct buffer *b = buffers + buffers[0].locked;
    if (b->locked) abort();
    b->locked = 1;
    return b;
}
void gbm_surface_release_buffer(void *s, struct buffer *b) {
    if (!b->locked) abort();
    b->locked = 0;
}
unsigned gbm_bo_get_width(void *b) { return 64; }
unsigned gbm_bo_get_height(void *b) { return 48; }
unsigned gbm_bo_get_stride(void *b) { return 256; }
unsigned gbm_bo_get_format(void *b) { return XR24; }
uint64_t gbm_bo_get_handle(struct buffer *b) { return b - buffers + 1; }
void gbm_bo_set_user_data(struct buffer *b, void *data, void (*destroy)(void *, void *)) {
    b->data = data;
    b->destroy = destroy;
}
void *gbm_bo_get_user_data(struct buffer *b) { return b->data; }

// Only the libdrm fields read by the bridge. No kernel device or development headers required.
static unsigned crtc = 49, connector = 51;
static struct {
    int nf; unsigned *f; int nc; unsigned *c; int no; unsigned *o;
    int ne; unsigned *e; unsigned bounds[4];
} resources = {0, NULL, 1, &crtc, 1, &connector};
struct mode { unsigned clock; uint16_t h[5], v[5]; unsigned hz, flags, type; char name[32]; };
static struct mode mode = {.h = {64}, .v = {48}, .hz = 60};
static struct {
    unsigned id, encoder, type, index, connected, w, h, subpixel, count;
    struct mode *modes;
    int props; unsigned *keys; uint64_t *values; int n; unsigned *encoders;
} panel = {51, 52, 16, 1, 1, 0, 0, 0, 1, &mode};
static unsigned encoder[] = {52, 0, 49, 1, 0};
void *drmModeGetResources(int fd) { return &resources; }
void drmModeFreeResources(void *p) {}
void *drmModeGetConnector(int fd, unsigned id) { return &panel; }
void drmModeFreeConnector(void *p) {}
void *drmModeGetEncoder(int fd, unsigned id) { return encoder; }
void drmModeFreeEncoder(void *p) {}
void *drmModeGetCrtc(int fd, unsigned id) { return NULL; }
void drmModeFreeCrtc(void *p) {}
int drmSetMaster(int fd) { record("master"); return 0; }
int drmDropMaster(int fd) { record("drop"); return 0; }
int drmModeAddFB(int fd, unsigned w, unsigned h, uint8_t depth, uint8_t bits, unsigned pitch, unsigned handle, unsigned *fb) {
    *fb = handle;
    return 0;
}
int drmModeRmFB(int fd, unsigned fb) { return 0; }
int drmModeSetCrtc(int fd, unsigned id, unsigned fb, unsigned x, unsigned y, unsigned *outputs, int count, struct mode *m) {
    if (id != crtc || count != 1 || *outputs != connector || m->h[0] != 64 || m->v[0] != 48) abort();
    record("modeset");
    return 0;
}
static void *cookie;
int drmModePageFlip(int fd, unsigned id, unsigned fb, unsigned flags, void *data) {
    cookie = data;
    if (access(getenv("TEST_STALL"), F_OK) == 0) {
        record("stalled");
    } else {
        record("flip");
        if (write(fd, "f", 1) != 1) abort();
    }
    return 0;
}
typedef void (*handler)(int, unsigned, unsigned, unsigned, void *);
struct events { int version; handler vblank, flip; };
int drmHandleEvent(int fd, struct events *events) {
    char byte;
    if (read(fd, &byte, 1) != 1) abort();
    events->flip(fd, 0, 0, 0, cookie);
    return 0;
}
#endif
