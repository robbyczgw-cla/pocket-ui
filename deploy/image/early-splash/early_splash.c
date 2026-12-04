/*
 * SPDX-License-Identifier: GPL-2.0-or-later
 * Copyright (c) 2026 Robby Czesany
 *
 * early_splash.c: pocket-ui's start picture from the ROCKNIX initramfs (docs/BOOT-SPLASH.md, "The early picture").
 * /flash/post-flash.sh runs it right after ROCKNIX mounts the card's FAT partition, seconds before systemd and
 * pocket-splash: on the H700, RK3566 and RK3326 cards it is the first picture after power on. The RG556's stage-1
 * splash (deploy/image/t820-src/stage1/stage1_splash.c on the RG556 branch, proven on that device) made general: the
 * art is a file on the card instead of compiled in, picked by the device tree on a card for several handhelds.
 *
 *   pocket-splash-early DIR         the start picture: the console to graphics mode (nothing the kernel or ROCKNIX
 *                                   prints shows over it), the screen cleared to black, the art drawn as fbcon's rotate
 *                                   turns it (as src/splash.rs `convert`), FBIOPAN_DISPLAY. Exit 0 when it is on the
 *                                   screen, else 1 with the console as it was (no frame buffer yet: SM8250).
 *   pocket-splash-early --note DIR  draws DIR/note-<W>x<H>.rle over it (the first start's line), touching nothing else
 *   pocket-splash-early --text      the console back to text mode (the initramfs's error path, before its shell)
 *
 * DIR holds the art (src/splash.rs `EarlyArt`, made by scripts/early-splash-art.sh): card.rle, the card's handheld; on a
 * card for several handhelds also <key>.rle per handheld and DIR/index ("model <key> <device tree model>" and
 * "compatible <key> <entry>" lines; the model lines win, then the device tree's compatible entries in their order, as
 * src/device_model.rs `rk3566_board`). Art made for another screen size is drawn in the middle.
 *
 * Freestanding aarch64 (-nostdlib, no libc: nothing on the card's FAT partition depends on the initramfs's libraries),
 * or a host build for the tests (-DSPLASH_HOST_TEST: the frame buffer is a file, deploy/image/test-early-splash.sh).
 */

#include <linux/fb.h>
#include <linux/ioctl.h>
#include <linux/kd.h>

#ifdef SPLASH_HOST_TEST
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int sys_open(const char *path, int flags) { return open(path, flags, 0644); }
static long sys_read(int fd, void *buf, unsigned long len) { return read(fd, buf, len); }
static long sys_pwrite(int fd, const void *buf, unsigned long len, unsigned long off) { return pwrite(fd, buf, len, (off_t)off); }
static int sys_close(int fd) { return close(fd); }
#else
#include <linux/fcntl.h>

#ifndef __aarch64__
#error "the freestanding build is aarch64 only; define SPLASH_HOST_TEST for a host build"
#endif

typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
typedef unsigned long uint64_t;

#define SYS_openat 56
#define SYS_close 57
#define SYS_read 63
#define SYS_write 64
#define SYS_pwrite64 68
#define SYS_ioctl 29
#define SYS_exit_group 94

static inline long sc4(long nr, long a0, long a1, long a2, long a3) {
    register long x8 __asm__("x8") = nr;
    register long x0 __asm__("x0") = a0;
    register long x1 __asm__("x1") = a1;
    register long x2 __asm__("x2") = a2;
    register long x3 __asm__("x3") = a3;
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3) : "memory");
    return x0;
}

static int sys_open(const char *path, int flags) { return (int)sc4(SYS_openat, AT_FDCWD, (long)path, flags, 0); }
static long sys_read(int fd, void *buf, unsigned long len) { return sc4(SYS_read, fd, (long)buf, (long)len, 0); }
static long sys_pwrite(int fd, const void *buf, unsigned long len, unsigned long off) {
    return sc4(SYS_pwrite64, fd, (long)buf, (long)len, (long)off);
}
static long sys_ioctl(int fd, unsigned long req, unsigned long arg) { return sc4(SYS_ioctl, fd, (long)req, (long)arg, 0); }
static int sys_close(int fd) { return (int)sc4(SYS_close, fd, 0, 0, 0); }
static long sys_write(int fd, const void *buf, unsigned long len) { return sc4(SYS_write, fd, (long)buf, (long)len, 0); }
static void __attribute__((noreturn)) sys_exit(int code) {
    register long x8 __asm__("x8") = SYS_exit_group;
    register long x0 __asm__("x0") = code;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(x0) : "memory");
    __builtin_unreachable();
}

/* The compiler may call these even in a freestanding build (struct copies, cleared arrays). */
void *memset(void *d, int c, unsigned long n) {
    volatile uint8_t *p = (volatile uint8_t *)d;
    while (n--)
        *p++ = (uint8_t)c;
    return d;
}
void *memcpy(void *d, const void *s, unsigned long n) {
    volatile uint8_t *p = (volatile uint8_t *)d;
    const uint8_t *q = (const uint8_t *)s;
    while (n--)
        *p++ = *q++;
    return d;
}
#endif

#define ART_MAGIC "PUSPLSH1"
#define ART_HEADER 24u
#define FILE_MAX (1024u * 1024u)
#define SPRITE_MAX (640u * 1024u)
#define PATH_MAX_LEN 512

static uint8_t file_buf[FILE_MAX];
static uint32_t sprite[SPRITE_MAX];
static uint8_t io_buf[65536];
static char dt_buf[4096];
static char index_buf[16384];

struct art {
    int ref_w, ref_h, ox, oy, w, h;
};

/* ---- small helpers (no libc) ---- */

static void zero(void *d, unsigned long n) {
    volatile uint8_t *p = (volatile uint8_t *)d;
    while (n--)
        *p++ = 0;
}

static int str_len(const char *s) {
    int n = 0;
    while (s[n])
        n++;
    return n;
}

static int str_eq(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b;
}

static char lower(char c) { return (c >= 'A' && c <= 'Z') ? (char)(c - 'A' + 'a') : c; }

/* Equal ignoring case, `a` given with its length. */
static int eq_nocase(const char *a, int alen, const char *b) {
    int i = 0;
    for (; i < alen && b[i]; i++)
        if (lower(a[i]) != lower(b[i]))
            return 0;
    return i == alen && b[i] == 0;
}

/* dst = parts joined; 0 when it does not fit. */
static int join(char *dst, const char *a, const char *b, const char *c, const char *d) {
    const char *parts[4] = {a, b, c, d};
    int n = 0;
    for (int i = 0; i < 4; i++) {
        if (!parts[i])
            continue;
        for (const char *p = parts[i]; *p; p++) {
            if (n >= PATH_MAX_LEN - 1)
                return 0;
            dst[n++] = *p;
        }
    }
    dst[n] = 0;
    return 1;
}

static void utoa(unsigned v, char *out) {
    char t[12];
    int n = 0;
    do {
        t[n++] = (char)('0' + v % 10u);
        v /= 10u;
    } while (v && n < 11);
    for (int i = 0; i < n; i++)
        out[i] = t[n - 1 - i];
    out[n] = 0;
}

/* The whole file into buf (at most max - 1 bytes, NUL after them); its length, or -1. */
static long read_file(const char *path, void *buf, unsigned long max) {
    int fd = sys_open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0)
        return -1;
    unsigned long got = 0;
    for (;;) {
        if (got >= max - 1u) {
            sys_close(fd);
            return -1;
        }
        long n = sys_read(fd, (uint8_t *)buf + got, max - 1u - got);
        if (n == -4) /* -EINTR */
            continue;
        if (n < 0) {
            sys_close(fd);
            return -1;
        }
        if (n == 0)
            break;
        got += (unsigned long)n;
    }
    sys_close(fd);
    ((uint8_t *)buf)[got] = 0;
    return (long)got;
}

static int pwrite_all(int fd, const uint8_t *buf, unsigned long len, unsigned long off) {
    unsigned long done = 0;
    while (done < len) {
        long w = sys_pwrite(fd, buf + done, len - done, off + done);
        if (w == -4)
            continue;
        if (w <= 0)
            return -1;
        done += (unsigned long)w;
    }
    return 0;
}

/* ---- which handheld (cards for several) ---- */

/* key <- the handheld's line in DIR/index (model lines first, then the tree's compatible entries in order); 0 if none. */
static int pick_key(const char *dir, const char *root, char *key, int keymax) {
    char path[PATH_MAX_LEN];
    if (!join(path, dir, "/index", 0, 0))
        return 0;
    long ilen = read_file(path, index_buf, sizeof(index_buf));
    if (ilen <= 0)
        return 0;
    for (int pass = 0; pass < 2; pass++) {
        const char *want = pass == 0 ? "model" : "compatible";
        if (!join(path, root, "/sys/firmware/devicetree/base/", want, 0))
            return 0;
        long dlen = read_file(path, dt_buf, sizeof(dt_buf));
        if (dlen <= 0)
            continue;
        /* the tree's entries: NUL separated (model: one entry) */
        for (long e = 0; e < dlen;) {
            long end = e;
            while (end < dlen && dt_buf[end] != 0)
                end++;
            const char *entry = dt_buf + e;
            int elen = (int)(end - e);
            while (elen > 0 && (entry[elen - 1] == ' ' || entry[elen - 1] == '\n'))
                elen--;
            while (elen > 0 && (*entry == ' ' || *entry == '\n')) {
                entry++;
                elen--;
            }
            if (elen > 0) {
                /* every index line "<kind> <key> <value>" */
                for (long l = 0; l < ilen;) {
                    long le = l;
                    while (le < ilen && index_buf[le] != '\n')
                        le++;
                    index_buf[le] = 0; /* safe: a line ends at '\n' or at the buffer's NUL */
                    const char *line = index_buf + l;
                    const char *sp1 = line;
                    while (*sp1 && *sp1 != ' ')
                        sp1++;
                    if (*sp1 == ' ') {
                        const char *k = sp1 + 1;
                        const char *sp2 = k;
                        while (*sp2 && *sp2 != ' ')
                            sp2++;
                        if (*sp2 == ' ' && (sp1 - line) == str_len(want)) {
                            int kind_ok = 1;
                            for (int i = 0; want[i]; i++)
                                if (line[i] != want[i])
                                    kind_ok = 0;
                            if (kind_ok && eq_nocase(entry, elen, sp2 + 1)) {
                                int kl = (int)(sp2 - k);
                                if (kl <= 0 || kl >= keymax)
                                    return 0;
                                for (int i = 0; i < kl; i++)
                                    key[i] = k[i];
                                key[kl] = 0;
                                return 1;
                            }
                        }
                    }
                    if (le < ilen)
                        index_buf[le] = '\n';
                    l = le + 1;
                }
            }
            e = end + 1;
        }
    }
    return 0;
}

/* ---- the art ---- */

static unsigned u16le(const uint8_t *p) { return (unsigned)p[0] | (unsigned)p[1] << 8; }

/* Reads and decodes one art file into `sprite`; 0 on success. */
static int load_art(const char *path, struct art *a) {
    long n = read_file(path, file_buf, sizeof(file_buf));
    if (n < (long)ART_HEADER)
        return -1;
    for (int i = 0; i < 8; i++)
        if (file_buf[i] != (uint8_t)ART_MAGIC[i])
            return -1;
    a->ref_w = (int)u16le(file_buf + 8);
    a->ref_h = (int)u16le(file_buf + 10);
    a->ox = (int)u16le(file_buf + 12);
    a->oy = (int)u16le(file_buf + 14);
    a->w = (int)u16le(file_buf + 16);
    a->h = (int)u16le(file_buf + 18);
    unsigned rle_len = (unsigned)file_buf[20] | (unsigned)file_buf[21] << 8 | (unsigned)file_buf[22] << 16 |
                       (unsigned)file_buf[23] << 24;
    unsigned total = (unsigned)a->w * (unsigned)a->h;
    /* the piece must lie on its own screen: else a damaged header would draw it nowhere and still say "shown" */
    if (a->w <= 0 || a->h <= 0 || total > SPRITE_MAX || rle_len % 4u != 0u || (long)(ART_HEADER + rle_len) != n ||
        a->ref_w <= 0 || a->ref_h <= 0 || a->ox + a->w > a->ref_w || a->oy + a->h > a->ref_h)
        return -1;
    unsigned out = 0;
    const uint8_t *r = file_buf + ART_HEADER;
    for (unsigned i = 0; i < rle_len; i += 4u) {
        unsigned cnt = r[i];
        uint32_t rgb = (uint32_t)r[i + 1] << 16 | (uint32_t)r[i + 2] << 8 | (uint32_t)r[i + 3];
        if (cnt == 0u || out + cnt > total)
            return -1;
        for (unsigned k = 0; k < cnt; k++)
            sprite[out++] = rgb;
    }
    return out == total ? 0 : -1;
}

/* ---- the frame buffer ---- */

static int bitfield_fits(const struct fb_bitfield *bf, uint32_t bits) {
    return bf->length >= 1u && bf->length <= 8u && bf->offset + bf->length <= bits;
}

static uint32_t encode(uint32_t rgb, const struct fb_var_screeninfo *v) {
    uint32_t r = (rgb >> 16) & 0xffu, g = (rgb >> 8) & 0xffu, b = rgb & 0xffu;
    return ((r >> (8u - v->red.length)) << v->red.offset) | ((g >> (8u - v->green.length)) << v->green.offset) |
           ((b >> (8u - v->blue.length)) << v->blue.offset);
}

static void put(uint8_t *dst, uint32_t enc, uint32_t bytes) {
    dst[0] = (uint8_t)(enc & 0xffu);
    dst[1] = (uint8_t)((enc >> 8) & 0xffu);
    if (bytes >= 3u)
        dst[2] = (uint8_t)((enc >> 16) & 0xffu);
    if (bytes == 4u)
        dst[3] = (uint8_t)((enc >> 24) & 0xffu);
}

struct fbgeo {
    uint32_t bytes, line;
    int xres, yres, rotate, lw, lh;
    uint64_t base;
};

/* Checks the layout (as src/splash.rs `Format::usable`); 0 when it can be drawn on. */
static int geometry(const struct fb_var_screeninfo *var, const struct fb_fix_screeninfo *fix, int rotate, struct fbgeo *g) {
    if (fix->visual != FB_VISUAL_TRUECOLOR)
        return -1;
    uint32_t bpp = var->bits_per_pixel;
    if (bpp != 16u && bpp != 24u && bpp != 32u)
        return -1;
    g->bytes = bpp / 8u;
    if (!bitfield_fits(&var->red, bpp) || !bitfield_fits(&var->green, bpp) || !bitfield_fits(&var->blue, bpp))
        return -1;
    if (var->xres == 0u || var->yres == 0u || var->xres > 8192u || var->yres > 8192u)
        return -1;
    uint64_t row = (uint64_t)var->xres * g->bytes, xoff = (uint64_t)var->xoffset * g->bytes;
    if (xoff + row > fix->line_length || row > sizeof(io_buf))
        return -1;
    g->line = fix->line_length;
    g->base = (uint64_t)var->yoffset * fix->line_length + xoff;
    uint64_t span = (uint64_t)(var->yres - 1u) * fix->line_length + row;
    if (fix->smem_len > 0u && (g->base >= fix->smem_len || span > fix->smem_len - g->base))
        return -1;
    g->xres = (int)var->xres;
    g->yres = (int)var->yres;
    g->rotate = rotate;
    g->lw = (rotate == 1 || rotate == 3) ? g->yres : g->xres;
    g->lh = (rotate == 1 || rotate == 3) ? g->xres : g->yres;
    return 0;
}

/* The logical (landscape, as the player sees it) point of a frame buffer pixel: the turn of src/splash.rs `convert`. */
static void logical(const struct fbgeo *g, int px, int py, int *lx, int *ly) {
    switch (g->rotate) {
    case 1: *lx = py; *ly = g->xres - 1 - px; break;
    case 2: *lx = g->xres - 1 - px; *ly = g->yres - 1 - py; break;
    case 3: *lx = g->yres - 1 - py; *ly = px; break;
    default: *lx = px; *ly = py; break;
    }
}

/* Where the art goes: its own place on a screen of its size, else the middle. */
static void place(const struct fbgeo *g, const struct art *a, int *ox, int *oy) {
    int exact = g->lw == a->ref_w && g->lh == a->ref_h;
    *ox = exact ? a->ox : (g->lw - a->w) / 2;
    *oy = exact ? a->oy : (g->lh - a->h) / 2;
}

/* The art's pixel at a logical point, 0 (black) outside it. */
static uint32_t art_at(const struct art *a, int ox, int oy, int lx, int ly) {
    int sx = lx - ox, sy = ly - oy;
    if (sx < 0 || sx >= a->w || sy < 0 || sy >= a->h)
        return 0u;
    return sprite[sy * a->w + sx];
}

/* The whole visible screen: black with the art, written in batches of rows. */
static int draw_full(int fd, const struct fb_var_screeninfo *var, const struct fbgeo *g, const struct art *a) {
    int ox, oy;
    place(g, a, &ox, &oy);
    uint32_t row_bytes = (uint32_t)g->xres * g->bytes;
    /* whole rows in one write only when a row is exactly the visible pixels; else row by row, the visible bytes only
       (pages side by side, padding: nothing outside the picture is touched) */
    int contiguous = var->xoffset == 0u && g->line == row_bytes;
    int per = contiguous ? (int)(sizeof(io_buf) / g->line) : 1;
    if (per < 1)
        per = 1;
    for (int y0 = 0; y0 < g->yres; y0 += per) {
        int n = g->yres - y0 < per ? g->yres - y0 : per;
        unsigned long len = contiguous ? (unsigned long)(n - 1) * g->line + row_bytes : row_bytes;
        zero(io_buf, contiguous ? (unsigned long)n * g->line : row_bytes);
        for (int i = 0; i < n; i++) {
            uint8_t *row = io_buf + (unsigned long)i * (contiguous ? g->line : 0u);
            for (int px = 0; px < g->xres; px++) {
                int lx, ly;
                logical(g, px, y0 + i, &lx, &ly);
                uint32_t rgb = art_at(a, ox, oy, lx, ly);
                if (rgb)
                    put(row + (unsigned long)px * g->bytes, encode(rgb, var), g->bytes);
            }
            if (!contiguous && pwrite_all(fd, io_buf, row_bytes, (unsigned long)(g->base + (uint64_t)(y0 + i) * g->line)) < 0)
                return -1;
        }
        if (contiguous && pwrite_all(fd, io_buf, len, (unsigned long)(g->base + (uint64_t)y0 * g->line)) < 0)
            return -1;
    }
    return 0;
}

/* Only the art's own rectangle (black pixels in it too): the rest of the screen stays as it is. */
static int draw_over(int fd, const struct fb_var_screeninfo *var, const struct fbgeo *g, const struct art *a) {
    int ox, oy;
    place(g, a, &ox, &oy);
    /* the art's rectangle on the frame buffer, as convert turns it */
    int x0, y0, w, h;
    switch (g->rotate) {
    case 1: x0 = g->xres - oy - a->h; y0 = ox; w = a->h; h = a->w; break;
    case 2: x0 = g->xres - ox - a->w; y0 = g->yres - oy - a->h; w = a->w; h = a->h; break;
    case 3: x0 = oy; y0 = g->yres - ox - a->w; w = a->h; h = a->w; break;
    default: x0 = ox; y0 = oy; w = a->w; h = a->h; break;
    }
    if (x0 < 0 || y0 < 0 || x0 + w > g->xres || y0 + h > g->yres)
        return -1;
    for (int py = y0; py < y0 + h; py++) {
        for (int px = x0; px < x0 + w; px++) {
            int lx, ly;
            logical(g, px, py, &lx, &ly);
            put(io_buf + (unsigned long)(px - x0) * g->bytes, encode(art_at(a, ox, oy, lx, ly), var), g->bytes);
        }
        if (pwrite_all(fd, io_buf, (unsigned long)w * g->bytes,
                       (unsigned long)(g->base + (uint64_t)py * g->line + (uint64_t)x0 * g->bytes)) < 0)
            return -1;
    }
    return 0;
}

/* The art file for this screen: --note: note-<W>x<H>.rle; else <key>.rle of DIR/index's handheld, else card.rle. */
static int art_path(char *path, const char *dir, const char *root, int note, const struct fbgeo *g) {
    if (note) {
        char w[12], h[12], size[28];
        utoa((unsigned)g->lw, w);
        utoa((unsigned)g->lh, h);
        if (!join(size, w, "x", h, 0))
            return 0;
        return join(path, dir, "/note-", size, ".rle");
    }
    char key[64];
    if (pick_key(dir, root, key, (int)sizeof(key))) {
        if (!join(path, dir, "/", key, ".rle"))
            return 0;
        int fd = sys_open(path, O_RDONLY | O_CLOEXEC);
        if (fd >= 0) {
            sys_close(fd);
            return 1;
        }
    }
    return join(path, dir, "/card.rle", 0, 0);
}

static int draw(int fd, const struct fb_var_screeninfo *var, const struct fbgeo *g, const char *dir, const char *root, int note) {
    char path[PATH_MAX_LEN];
    struct art a;
    if (!art_path(path, dir, root, note, g) || load_art(path, &a) < 0)
        return -1;
    return note ? draw_over(fd, var, g, &a) : draw_full(fd, var, g, &a);
}

/* The RG Rotate's swivel (src/splash.rs `Turn::with_swivel`): its fbcon/rotate stays 0, sway's output turns with the
 * swivel (ROCKNIX's lid-rotate) and U-Boot's picture turns the same way. Only the device tree's model says it is one. */
static const char swivel_model[] = "Anbernic RG Rotate";

static int swivel_screen(const char *root) {
    char path[PATH_MAX_LEN];
    int m = (int)sizeof(swivel_model) - 1;
    if (!join(path, root, "/sys/firmware/devicetree/base/model", 0, 0))
        return 0;
    long n = read_file(path, dt_buf, sizeof(dt_buf));
    if (n < m)
        return 0;
    for (int i = 0; i < m; i++)
        if (dt_buf[i] != swivel_model[i])
            return 0;
    return n == m || dt_buf[m] == 0 || dt_buf[m] == '\n';
}

/* fbcon's rotate on such a handheld: turned (1, the hall sensor's SW_LID) is lid-rotate's default transform_closed 90,
 * the same turn as fbcon 1 (system.cfg, where a player could change it, is not mounted this early); open (0) or not
 * known (-1) keeps fbcon's. A set fbcon/rotate and every other handheld keep theirs. */
static int swivel_rotate(int fbcon, int swivel, int turned) {
    return (fbcon == 0 && swivel && turned == 1) ? 1 : fbcon;
}

/* The picture's turn handed to --note: one digit 0 to 3, anything else -1 (then the note finds it itself). */
static int turn_arg(const char *s) {
    return (s[0] >= '0' && s[0] <= '3' && s[1] == 0) ? s[0] - '0' : -1;
}

#ifdef SPLASH_HOST_TEST
/* The frame buffer is a file: test-early-splash.sh OUT XRES YRES LINE BPP ROTATE XOFF YOFF [--note] DIR ROOT */
int main(int argc, char **argv) {
    /* --rotate ROOT FBCON TURNED: the turn the program would draw with (TURNED: the swivel's level, 1, 0 or -1) */
    if (argc == 3 && str_eq(argv[1], "--turn-arg")) {
        printf("%d\n", turn_arg(argv[2]));
        return 0;
    }
    if (argc == 5 && str_eq(argv[1], "--rotate")) {
        printf("%d\n", swivel_rotate(atoi(argv[3]), swivel_screen(argv[2]), atoi(argv[4])));
        return 0;
    }
    if (argc < 11) {
        fprintf(stderr, "usage: %s OUT XRES YRES LINE BPP ROTATE XOFF YOFF [--note] DIR ROOT\n", argv[0]);
        return 2;
    }
    int note = str_eq(argv[9], "--note");
    if (argc != 11 + note) {
        fprintf(stderr, "bad arguments\n");
        return 2;
    }
    struct fb_var_screeninfo var;
    struct fb_fix_screeninfo fix;
    memset(&var, 0, sizeof var);
    memset(&fix, 0, sizeof fix);
    var.xres = (uint32_t)atoi(argv[2]);
    var.yres = (uint32_t)atoi(argv[3]);
    fix.line_length = (uint32_t)atoi(argv[4]);
    var.bits_per_pixel = (uint32_t)atoi(argv[5]);
    var.xoffset = (uint32_t)atoi(argv[7]);
    var.yoffset = (uint32_t)atoi(argv[8]);
    fix.visual = FB_VISUAL_TRUECOLOR;
    fix.smem_len = fix.line_length * (var.yres + var.yoffset);
    if (var.bits_per_pixel == 16) {
        var.red.offset = 11; var.red.length = 5;
        var.green.offset = 5; var.green.length = 6;
        var.blue.offset = 0; var.blue.length = 5;
    } else {
        var.red.offset = 16; var.red.length = 8;
        var.green.offset = 8; var.green.length = 8;
        var.blue.offset = 0; var.blue.length = 8;
    }
    struct fbgeo g;
    if (geometry(&var, &fix, atoi(argv[6]), &g) < 0) {
        fprintf(stderr, "frame buffer layout refused\n");
        return 1;
    }
    int fd = open(argv[1], O_RDWR | O_CREAT, 0644);
    if (fd < 0)
        return 1;
    int rc = draw(fd, &var, &g, argv[9 + note], argv[10 + note], note);
    close(fd);
    return rc < 0 ? 1 : 0;
}
#else
static int console_mode(int mode) {
    /* after init's `mount --move /dev /sysroot/dev` (its very last error path) the console is below /sysroot */
    int fd = sys_open("/dev/tty0", O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (fd < 0)
        fd = sys_open("/sysroot/dev/tty0", O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (fd < 0)
        return 1;
    int rc = sys_ioctl(fd, KDSETMODE, (unsigned long)mode) < 0 ? 1 : 0;
    sys_close(fd);
    return rc;
}

static int read_rotate(void) {
    char buf[16];
    long n = read_file("/sys/class/graphics/fbcon/rotate", buf, sizeof(buf));
    for (long i = 0; i < n; i++) {
        if (buf[i] >= '0' && buf[i] <= '3')
            return buf[i] - '0';
        if (buf[i] != ' ' && buf[i] != '\n')
            break;
    }
    return 0;
}

/* The swivel's level: the first input node, in number order, with SW_LID among its switches and a readable level (the built-in gpio-keys-system on the
 * Rotate, probed seconds before /init), as pocket-ui's pad::linux::lid_level_now. 1 turned, 0 open, -1 none found. */
#define PU_EV_SW 0x05
#define PU_EVIOCGBIT_SW(len) _IOC(_IOC_READ, 'E', 0x20 + PU_EV_SW, len)
#define PU_EVIOCGSW(len) _IOC(_IOC_READ, 'E', 0x1b, len)
static int lid_turned(void) {
    /* event0 to event255, in number order: the input layer numbers its nodes from 0, so this covers every node a
     * handheld has (pocket-ui's search walks sysfs in the same order). A missing node costs one failed open. */
    char path[] = "/dev/input/event000";
    for (int i = 0; i < 256; i++) {
        int k = 16;
        if (i >= 100)
            path[k++] = (char)('0' + i / 100);
        if (i >= 10)
            path[k++] = (char)('0' + i / 10 % 10);
        path[k++] = (char)('0' + i % 10);
        path[k] = 0;
        int fd = sys_open(path, O_RDONLY | O_CLOEXEC);
        if (fd < 0)
            continue;
        unsigned char bits[8];
        zero(bits, sizeof bits);
        int lid = sys_ioctl(fd, PU_EVIOCGBIT_SW(sizeof bits), (unsigned long)bits) >= 0 && (bits[0] & 1);
        int level = -1;
        if (lid) {
            zero(bits, sizeof bits);
            if (sys_ioctl(fd, PU_EVIOCGSW(sizeof bits), (unsigned long)bits) >= 0)
                level = bits[0] & 1;
        }
        sys_close(fd);
        if (level >= 0) /* a node whose level cannot be read: the next one */
            return level;
    }
    return -1;
}

static int pick_rotate(void) {
    int r = read_rotate();
    if (r != 0 || !swivel_screen(""))
        return r;
    return swivel_rotate(r, 1, lid_turned());
}

/* rot: the turn to draw with (the note: the picture's, from its run's output), -1 to find it here. Found before the
 * console is touched: input nodes that answer slowly cannot leave it in graphics mode. */
static int run(const char *dir, int note, int rot) {
    if (rot < 0)
        rot = pick_rotate();
    int tty = sys_open("/dev/tty0", O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (tty < 0)
        return 1;
    int was = KD_TEXT;
    if (!note && (sys_ioctl(tty, KDGETMODE, (unsigned long)&was) < 0 || sys_ioctl(tty, KDSETMODE, (unsigned long)KD_GRAPHICS) < 0)) {
        sys_close(tty);
        return 1;
    }
    int fb = sys_open("/dev/fb0", O_RDWR | O_CLOEXEC);
    struct fb_var_screeninfo var;
    struct fb_fix_screeninfo fix;
    struct fbgeo g;
    zero(&var, sizeof var);
    zero(&fix, sizeof fix);
    int ok = fb >= 0 && sys_ioctl(fb, FBIOGET_VSCREENINFO, (unsigned long)&var) >= 0 &&
             sys_ioctl(fb, FBIOGET_FSCREENINFO, (unsigned long)&fix) >= 0 && geometry(&var, &fix, rot, &g) == 0 &&
             draw(fb, &var, &g, dir, "", note) == 0;
    if (ok) /* shows the page written to (some drivers refuse it; the pixels are in the visible page anyway) */
        (void)sys_ioctl(fb, FBIOPAN_DISPLAY, (unsigned long)&var);
    if (fb >= 0)
        sys_close(fb);
    if (!ok && !note && was != KD_GRAPHICS)
        (void)sys_ioctl(tty, KDSETMODE, (unsigned long)was);
    sys_close(tty);
    if (ok && !note) { /* the turn drawn with, for the note later (post-flash.sh passes it on) */
        char out[2] = {(char)('0' + g.rotate), '\n'};
        (void)sys_write(1, out, sizeof out);
    }
    return ok ? 0 : 1;
}

static int splash_main(int argc, char **argv) {
    if (argc == 2 && str_eq(argv[1], "--text"))
        return console_mode(KD_TEXT);
    if ((argc == 3 || argc == 4) && str_eq(argv[1], "--note"))
        return run(argv[2], 1, argc == 4 ? turn_arg(argv[3]) : -1);
    if (argc == 2 && argv[1][0] != '-')
        return run(argv[1], 0, -1);
    return 2;
}

void __attribute__((noreturn, used)) _start_c(long *sp) {
    sys_exit(splash_main((int)sp[0], (char **)(sp + 1)));
}

__asm__(".global _start\n"
        "_start:\n"
        "  mov x0, sp\n"
        "  and sp, x0, #-16\n"
        "  bl _start_c\n");
#endif
