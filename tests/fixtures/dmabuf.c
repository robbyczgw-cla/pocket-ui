// GPU buffers on a computer without a GPU. A picture's memory is a memfd; its import is a mapping of it, copied into a real texture
// whenever the texture is bound, so the texture follows the memory as a GPU's would. What GL draws into such a texture goes back to
// the memory with glFinish and glFlush. A pipe's read end is a buffer the GPU still draws: poll waits until a byte comes, and its pixels are the
// file named by the pipe's inode in $TEST_DMABUF. That folder also has `trace`, a line for every image and texture, and a file
// `refuse` in it makes the driver refuse every import. GBM hands out memfds as linear buffers; the file `bos` has how many more it
// has, `tiled` makes them not linear, `no-fd` keeps their descriptor back. `lost` makes the next swap fail. glReadPixels is in the
// trace too. -DNO_BO leaves out what makes buffers, as an old libgbm.
#define _GNU_SOURCE
#include <EGL/egl.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#define TEXTURE_2D 0x0DE1
#define FRAMEBUFFER 0x8D40
#define READ_FRAMEBUFFER 0x8CA8
#define COLOR 0x8CE0
#define RGBA 0x1908
#define BYTES 0x1401

typedef void *(*get_proc)(const char *);
static void *real(const char *name) {
    static get_proc next;
    if (!next) next = (get_proc)dlsym(RTLD_NEXT, "eglGetProcAddress");
    return next(name);
}
#define GL(ret, name, ...) static ret (*p)(__VA_ARGS__); if (!p) p = real(name)

static void path(char *out, size_t n, const char *name) { snprintf(out, n, "%s/%s", getenv("TEST_DMABUF"), name); }
static void record(const char *what, unsigned n) {
    char file[400];
    path(file, sizeof file, "trace");
    FILE *f = fopen(file, "a");
    fprintf(f, "%s %u\n", what, n);
    fclose(f);
}

struct image { int w, h, stride, offset, drawn; size_t len; char *map; };
static struct image *textures[4096];
// What our framebuffers draw into, for as long as it is attached.
static struct { unsigned fbo, tex; } attached[64];
static int is_attached(unsigned tex) {
    for (int k = 0; k < 64; ++k) if (attached[k].fbo && attached[k].tex == tex) return 1;
    return 0;
}
static int there(const char *name) {
    char file[400];
    snprintf(file, sizeof file, "%s/%s", getenv("TEST_DMABUF"), name);
    return access(file, F_OK) == 0;
}
static unsigned gone;

static int get_int(unsigned what) {
    GL(void, "glGetIntegerv", unsigned, int *);
    int v = 0;
    p(what, &v);
    return v;
}
static void store(unsigned what, int v) { GL(void, "glPixelStorei", unsigned, int); p(what, v); }
static void bind(unsigned target, unsigned tex) { GL(void, "glBindTexture", unsigned, unsigned); p(target, tex); }

// The memory's pixels into the texture that is bound.
static void load(struct image *i, int whole) {
    GL(void, "glTexSubImage2D", unsigned, int, int, int, int, int, unsigned, unsigned, const void *);
    int row = get_int(0x0CF2), align = get_int(0x0CF5);
    if (whole) {
        GL(void, "glTexImage2D", unsigned, int, int, int, int, int, unsigned, unsigned, const void *);
        p(TEXTURE_2D, 0, 0x8058, i->w, i->h, 0, RGBA, BYTES, NULL);
    }
    store(0x0CF2, i->stride / 4);
    store(0x0CF5, 4);
    p(TEXTURE_2D, 0, 0, 0, i->w, i->h, RGBA, BYTES, i->map + i->offset);
    store(0x0CF2, row);
    store(0x0CF5, align);
}

static void *create_image(EGLDisplay d, EGLContext c, unsigned target, void *buffer, const EGLint *a) {
    char file[400];
    struct image i = {0};
    int fd = -1, lo = -1, hi = -1;
    unsigned fourcc = 0;
    if (c || buffer || target != 0x3270) abort();
    for (; *a != EGL_NONE; a += 2) switch (a[0]) {
        case EGL_WIDTH: i.w = a[1]; break;
        case EGL_HEIGHT: i.h = a[1]; break;
        case 0x3271: fourcc = a[1]; break;
        case 0x3272: fd = a[1]; break;
        case 0x3273: i.offset = a[1]; break;
        case 0x3274: i.stride = a[1]; break;
        case 0x3443: lo = a[1]; break;
        case 0x3444: hi = a[1]; break;
        default: abort();
    }
    path(file, sizeof file, "refuse");
    if (access(file, F_OK) == 0 || lo || hi || (fourcc != 0x34324258 && fourcc != 0x34324241)) return NULL;
    i.len = i.offset + (size_t)i.stride * i.h;
    i.map = mmap(NULL, i.len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (i.map == MAP_FAILED) {
        struct stat s;
        char name[40];
        if (fstat(fd, &s)) return NULL;
        snprintf(name, sizeof name, "%lu", (unsigned long)s.st_ino);
        path(file, sizeof file, name);
        int pixels = open(file, O_RDWR | O_CLOEXEC);
        if (pixels < 0) return NULL;
        i.map = mmap(NULL, i.len, PROT_READ | PROT_WRITE, MAP_SHARED, pixels, 0);
        close(pixels);
        if (i.map == MAP_FAILED) return NULL;
    }
    struct image *out = malloc(sizeof i);
    *out = i;
    record("image", i.h);
    return out;
}
static unsigned destroy_image(EGLDisplay d, struct image *i) {
    record("image-gone", i->h);
    free(i);
    return 1;
}
static void image_target(unsigned target, struct image *i) {
    unsigned tex = get_int(0x8069);
    if (target != TEXTURE_2D || !tex || tex >= 4096 || textures[tex]) abort();
    textures[tex] = malloc(sizeof *i);
    *textures[tex] = *i;
    load(textures[tex], 1);
    record("texture", tex);
}

static void bind_texture(unsigned target, unsigned tex) {
    bind(target, tex);
    if (target == TEXTURE_2D && tex < 4096 && textures[tex] && !textures[tex]->drawn) load(textures[tex], 0);
}
static void framebuffer_texture(unsigned target, unsigned at, unsigned kind, unsigned tex, int level) {
    GL(void, "glFramebufferTexture2D", unsigned, unsigned, unsigned, unsigned, int);
    if (tex < 4096 && textures[tex]) {
        unsigned was = get_int(0x8069);
        bind_texture(TEXTURE_2D, tex);
        bind(TEXTURE_2D, was);
        if (target != READ_FRAMEBUFFER) textures[tex]->drawn = 1;
    }
    if (target != READ_FRAMEBUFFER) {
        unsigned fbo = get_int(0x8CA6);
        int k = 0;
        while (k < 63 && attached[k].fbo && attached[k].fbo != fbo) ++k;
        attached[k].fbo = fbo;
        attached[k].tex = tex;
    }
    p(target, at, kind, tex, level);
}
static void delete_textures(int n, const unsigned *ids) {
    GL(void, "glDeleteTextures", int, const unsigned *);
    for (int k = 0; k < n; ++k) if (ids[k] < 4096 && textures[ids[k]]) {
        struct image *i = textures[ids[k]];
        munmap(i->map, i->len);
        free(i);
        textures[ids[k]] = NULL;
        for (int a = 0; a < 64; ++a) if (attached[a].tex == ids[k]) attached[a].tex = 0;
        record("texture-gone", ids[k]);
        gone = ids[k];
    }
    p(n, ids);
}
// Drivers give the name of a deleted texture to the next one, Mesa only in newer versions.
static void gen_textures(int n, unsigned *ids) {
    GL(void, "glGenTextures", int, unsigned *);
    p(n, ids);
    if (n == 1 && gone && ids[0] != gone && !((unsigned char (*)(unsigned))real("glIsTexture"))(gone)) {
        ((void (*)(int, const unsigned *))real("glDeleteTextures"))(1, ids);
        unsigned was = get_int(0x8069);
        bind(TEXTURE_2D, gone);
        bind(TEXTURE_2D, was);
        ids[0] = gone;
    }
    gone = 0;
}
static void write_back(void) {
    for (unsigned t = 0; t < 4096; ++t) if (textures[t] && textures[t]->drawn) {
        void (*gen)(int, unsigned *) = real("glGenFramebuffers"), (*del)(int, const unsigned *) = real("glDeleteFramebuffers");
        void (*bind_fb)(unsigned, unsigned) = real("glBindFramebuffer");
        void (*attach)(unsigned, unsigned, unsigned, unsigned, int) = real("glFramebufferTexture2D");
        void (*read_pixels)(int, int, int, int, unsigned, unsigned, void *) = real("glReadPixels");
        struct image *i = textures[t];
        unsigned fb, was = get_int(0x8CAA), pack = get_int(0x88ED);
        int row = get_int(0x0D02), align = get_int(0x0D05), rows = get_int(0x0D03), pixels = get_int(0x0D04);
        void (*bind_buffer)(unsigned, unsigned) = real("glBindBuffer");
        bind_buffer(0x88EB, 0);
        store(0x0D05, 4);
        store(0x0D03, 0);
        store(0x0D04, 0);
        gen(1, &fb);
        bind_fb(READ_FRAMEBUFFER, fb);
        attach(READ_FRAMEBUFFER, COLOR, TEXTURE_2D, t, 0);
        store(0x0D02, i->stride / 4);
        read_pixels(0, 0, i->w, i->h, RGBA, BYTES, i->map + i->offset);
        store(0x0D02, row);
        store(0x0D05, align);
        store(0x0D03, rows);
        store(0x0D04, pixels);
        bind_buffer(0x88EB, pack);
        bind_fb(READ_FRAMEBUFFER, was);
        del(1, &fb);
        i->drawn = is_attached(t);
    }
}
static void finish(void) {
    GL(void, "glFinish", void);
    p();
    write_back();
}
static void flush(void) {
    GL(void, "glFlush", void);
    p();
    write_back();
}
static void read_pixels(int x, int y, int w, int h, unsigned format, unsigned type, void *to) {
    GL(void, "glReadPixels", int, int, int, int, unsigned, unsigned, void *);
    record("read", w);
    p(x, y, w, h, format, type, to);
}

__eglMustCastToProperFunctionPointerType eglGetProcAddress(const char *name) {
    static const struct { const char *name; void *f; } ours[] = {
        {"eglCreateImageKHR", create_image}, {"eglDestroyImageKHR", destroy_image}, {"glEGLImageTargetTexture2DOES", image_target},
        {"glBindTexture", bind_texture}, {"glFramebufferTexture2D", framebuffer_texture}, {"glDeleteTextures", delete_textures},
        {"glGenTextures", gen_textures},
        {"glFinish", finish}, {"glFlush", flush}, {"glReadPixels", read_pixels}, {"eglGetPlatformDisplayEXT", NULL}
    };
    for (unsigned i = 0; i < sizeof ours / sizeof *ours; ++i) if (!strcmp(name, ours[i].name)) return ours[i].f;
    return real(name);
}
EGLDisplay eglGetDisplay(EGLNativeDisplayType device) {
    typeof(eglGetDisplay) *next = dlsym(RTLD_NEXT, "eglGetDisplay");
    return next(EGL_DEFAULT_DISPLAY);
}
EGLBoolean eglSwapBuffers(EGLDisplay d, EGLSurface s) {
    typeof(eglSwapBuffers) *next = dlsym(RTLD_NEXT, "eglSwapBuffers");
    return there("lost") ? EGL_FALSE : next(d, s);
}
const char *eglQueryString(EGLDisplay d, EGLint what) {
    static char all[8192];
    typeof(eglQueryString) *next = dlsym(RTLD_NEXT, "eglQueryString");
    const char *said = next(d, what);
    if (what != EGL_EXTENSIONS || !said) return said;
    snprintf(all, sizeof all, "%s EGL_KHR_image_base EGL_EXT_image_dma_buf_import EGL_EXT_image_dma_buf_import_modifiers", said);
    return all;
}

struct bo { int fd; unsigned stride; };
static char device;
void *gbm_create_device(int fd) { return &device; }
void gbm_device_destroy(void *d) {}
int gbm_device_is_format_supported(void *d, unsigned format, unsigned usage) { return 0; }
void *gbm_surface_create(void *d, unsigned w, unsigned h, unsigned format, unsigned usage) { return NULL; }
void gbm_surface_destroy(void *s) {}
void *gbm_surface_lock_front_buffer(void *s) { return NULL; }
void gbm_surface_release_buffer(void *s, void *b) {}
unsigned gbm_bo_get_width(void *b) { return 0; }
unsigned gbm_bo_get_height(void *b) { return 0; }
unsigned gbm_bo_get_format(void *b) { return 0; }
uint64_t gbm_bo_get_handle(void *b) { return 0; }
void gbm_bo_set_user_data(void *b, void *data, void (*destroy)(void *, void *)) {}
void *gbm_bo_get_user_data(void *b) { return NULL; }
unsigned gbm_bo_get_stride(struct bo *b) { return b->stride; }
uint64_t gbm_bo_get_modifier(struct bo *b) { return there("tiled"); }
unsigned gbm_bo_get_offset(struct bo *b, int plane) { return 0; }
int gbm_bo_get_fd(struct bo *b) { return there("no-fd") ? -1 : fcntl(b->fd, F_DUPFD_CLOEXEC, 0); }
#ifndef NO_BO
struct bo *gbm_bo_create(void *d, unsigned w, unsigned h, unsigned format, unsigned usage) {
    if (d != &device || format != 0x34324241 || usage != (1 << 2 | 1 << 4)) return NULL;
    char file[400];
    int left;
    path(file, sizeof file, "bos");
    FILE *f = fopen(file, "r");
    if (f) {
        if (fscanf(f, "%d", &left) != 1) abort();
        fclose(f);
        if (!left) return NULL;
        f = fopen(file, "w");
        fprintf(f, "%d", left - 1);
        fclose(f);
    }
    struct bo *b = malloc(sizeof *b);
    b->stride = w * 4 + 64;
    b->fd = memfd_create("bo", MFD_CLOEXEC);
    if (ftruncate(b->fd, (off_t)b->stride * h)) abort();
    return b;
}
#endif
void gbm_bo_destroy(struct bo *b) {
    close(b->fd);
    free(b);
}
