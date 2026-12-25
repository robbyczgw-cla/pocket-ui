/* brick-hw: the one thing the Brick's firmware does with an ioctl that pocket-ui expects as a file.
 *
 *   brick-hw bl-get                 print the panel's brightness (0..255) through /dev/disp
 *   brick-hw bl-set N               set it
 *   brick-hw power-watch [HOLD_S]  the Power key held for HOLD_S seconds (default 6) runs $BRICK_POWER_CMD once (what keymon's "6 seconds
 *                                   power off" was); shorter presses are not ours (pocket-ui reads them: short = sleep, long = power menu).
 *                                   Finds the key's input device by name (axp2202-pek) in $BRICK_INPUT_SYS (/sys/class/input); BRICK_POWER_DEV names a file
 *                                   or FIFO of input events instead (the host test).
 *   brick-hw watch DIR [PERCENT]    DIR/brightness (0..max) is what pocket-ui writes as a backlight; keep the panel in step
 *                                   with it. Creates DIR/max_brightness (255) and DIR/brightness (PERCENT of it, default 70)
 *                                   if missing. Runs until killed. Follows the file with inotify (the panel changes within a few ms of the write; a
 *                                   short Power press used to wait up to half a second for a twice-a-second poll), and still looks every half second
 *                                   in case inotify is not there; a write costs one ioctl.
 *   brick-hw slider-get            print the mute slider's pin (gpio243) as 0 or 1
 *   brick-hw slider-watch          follow the slider: when it reaches the "muted" position ($BRICK_SLIDER_MUTED, 0 or 1, default 1: the slider down) run
 *                                   "$BRICK_SLIDER_CMD mute", on the other position "$BRICK_SLIDER_CMD unmute" (the card's `volume`). Runs the
 *                                   command once at start for the position it finds, then at every change. Polls four times a second.
 *   brick-hw motor-info            print the rumble motor's pin and /sys/class/motor/voltage (read only: how the strength range is found)
 *   brick-hw motor-pulse MS [V]    the motor on for MS milliseconds (at voltage V when given), then off
 *   brick-hw led-info              print the led_anim driver's files (read only)
 *   brick-hw led-set RRGGBB [PCT]  every zone (lr, m, f1, f2) static in that colour at PCT percent (default 50)
 *   brick-hw led-off               the lights dark
 *   brick-hw jack-get              print the headphone jack's state (1 plugged in, 0 out): SW_HEADPHONE_INSERT of the input device named
 *                                   "audiocodec Headphones" (Smart Pro S), found like power-watch's key in $BRICK_INPUT_SYS
 *   brick-hw jack-watch            follow that switch: at start and at every change, write 1 or 0 to $BRICK_HEADPHONES (atomically), then
 *                                   run "$BRICK_JACK_CMD jack" (the card's `volume`). BRICK_JACK_DEV names the event file instead of the search.
 *   brick-hw seed-rng FILE         the kernel's random generator ready at once from FILE (the seed the system keeps across
 *                                   boots), then FILE replaced with fresh bytes. See seed_rng below.
 *   All sysfs paths below $BRICK_SYS (default none): the host test points it at a fake tree. The sysfs files are the Brick's own kernel
 *   interface, read from the device for the value ranges (0..60); no code of other projects.
 *
 * The ioctl numbers are those of Allwinner's sunxi display driver (DISP_LCD_SET_BRIGHTNESS 0x102, DISP_LCD_GET_BRIGHTNESS
 * 0x103, arguments {screen, value, 0, 0}); `bl-get` is how a device is checked without changing anything. Plain C, glibc only. */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/input.h>
#include <poll.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/inotify.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <linux/random.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef GRND_NONBLOCK
#define GRND_NONBLOCK 0x0001
#endif

#define DISP_LAYER_SET_CONFIG 0x47
#define DISP_LAYER_GET_CONFIG 0x48
#define DISP_LCD_SET_BRIGHTNESS 0x102
#define DISP_LCD_GET_BRIGHTNESS 0x103
#define MAXB 255

static const char *disp_path(void) { const char *p = getenv("BRICK_DISP"); return p && *p ? p : "/dev/disp"; }
static const char *fb_path(void) { const char *p = getenv("BRICK_FB_DEV"); return p && *p ? p : "/dev/fb0"; }

/* Sunxi DE2 layer configuration ABI (Linux 4.9 sun50iw9 include/video/sunxi_display2.h). */
struct sunxi_disp_rect {
  int32_t x;
  int32_t y;
  uint32_t width;
  uint32_t height;
};
struct sunxi_disp_rectsz {
  uint32_t width;
  uint32_t height;
};
struct sunxi_disp_rect64 {
  int64_t x;
  int64_t y;
  int64_t width;
  int64_t height;
};
struct sunxi_disp_fb_info {
  uint64_t addr[3];
  struct sunxi_disp_rectsz size[3];
  uint32_t align[3];
  uint32_t format;
  uint32_t color_space;
  uint32_t trd_right_addr[3];
  uint8_t pre_multiply;
  struct sunxi_disp_rect64 crop;
  uint32_t flags;
  uint32_t scan;
};
struct sunxi_disp_layer_info {
  uint32_t mode;
  uint8_t zorder;
  uint8_t alpha_mode;
  uint8_t alpha_value;
  struct sunxi_disp_rect screen_win;
  uint8_t b_trd_out;
  uint32_t out_trd_mode;
  union {
    uint32_t color;
    struct sunxi_disp_fb_info fb;
  };
  uint32_t id;
};
struct sunxi_disp_layer_config {
  struct sunxi_disp_layer_info info;
  uint8_t enable;
  uint32_t channel;
  uint32_t layer_id;
};

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L && defined(__LP64__)
_Static_assert(sizeof(struct sunxi_disp_fb_info) == 128, "sunxi_disp_fb_info size mismatch");
_Static_assert(offsetof(struct sunxi_disp_fb_info, crop) == 88, "sunxi_disp_fb_info.crop offset mismatch");
_Static_assert(sizeof(struct sunxi_disp_layer_info) == 168, "sunxi_disp_layer_info size mismatch");
_Static_assert(offsetof(struct sunxi_disp_layer_info, screen_win) == 8, "sunxi_disp_layer_info.screen_win offset mismatch");
_Static_assert(offsetof(struct sunxi_disp_layer_info, fb) == 32, "sunxi_disp_layer_info.fb offset mismatch");
_Static_assert(sizeof(struct sunxi_disp_layer_config) == 184, "sunxi_disp_layer_config size mismatch");
_Static_assert(offsetof(struct sunxi_disp_layer_config, enable) == 168, "sunxi_disp_layer_config.enable offset mismatch");
_Static_assert(offsetof(struct sunxi_disp_layer_config, channel) == 172, "sunxi_disp_layer_config.channel offset mismatch");
_Static_assert(offsetof(struct sunxi_disp_layer_config, layer_id) == 176, "sunxi_disp_layer_config.layer_id offset mismatch");
#endif

static int valid_dim(int w, int h) { return w >= 64 && w <= 3840 && h >= 64 && h <= 2160; }

static unsigned env_us(const char *name, unsigned def) {
  const char *v = getenv(name);
  if (!v || !*v) return def;
  long n = strtol(v, NULL, 10);
  return (n >= 0 && n <= 5000000L) ? (unsigned)n : def;
}

/* fb0's geometry as a CPU copy writes it: the bytes of a row and whether every page lies inside the memory. The sunxi driver of
 * BaseOS (Linux 4.9, H700) has no fb_set_par: after a resize its line_length keeps the boot mode's (2560 bytes from the 640x480
 * panel for 1280x720 rows), so a line shorter than a visible row stands for the virtual width (what the layer scans out).
 * Returns the stride, 0 when the geometry is unusable (why on stderr). */
static unsigned long fb_usable_stride(const struct fb_var_screeninfo *v, const struct fb_fix_screeninfo *f) {
  if (v->xres == 0 || v->yres == 0 || (v->bits_per_pixel != 16 && v->bits_per_pixel != 32)) {
    fprintf(stderr, "brick-hw: fb0 reports %ux%u at %u bits\n", (unsigned)v->xres, (unsigned)v->yres, (unsigned)v->bits_per_pixel);
    return 0;
  }
  unsigned long bpp = v->bits_per_pixel / 8;
  unsigned long row = (unsigned long)v->xres * bpp;
  unsigned long stride = f->line_length;
  if (stride < row) {
    unsigned long virt = v->xres_virtual > v->xres ? v->xres_virtual : v->xres;
    stride = virt * bpp;
  }
  unsigned long long pages = v->yres_virtual > v->yres ? v->yres_virtual : v->yres;
  unsigned long long shown = ((unsigned long long)v->yoffset + v->yres) * stride;
  unsigned long long all = pages * stride;
  if (shown > f->smem_len || all > f->smem_len) {
    fprintf(stderr, "brick-hw: fb0 %ux%u (virtual %ux%u, offset %u) at %lu bytes a row needs %llu bytes, has %u\n",
            (unsigned)v->xres, (unsigned)v->yres, (unsigned)v->xres_virtual, (unsigned)v->yres_virtual,
            (unsigned)v->yoffset, stride, shown > all ? shown : all, (unsigned)f->smem_len);
    return 0;
  }
  return stride;
}

/* Prints fb0's visible size only when a CPU copy can fill it (fb_usable_stride). */
static int fb_size_cmd(void) {
  int fd = open(fb_path(), O_RDONLY);
  if (fd < 0) {
    fprintf(stderr, "brick-hw: cannot open %s: %s\n", fb_path(), strerror(errno));
    return 1;
  }
  struct fb_var_screeninfo v;
  struct fb_fix_screeninfo f;
  memset(&v, 0, sizeof v);
  memset(&f, 0, sizeof f);
  int r = ioctl(fd, FBIOGET_VSCREENINFO, &v);
  int e = errno;
  int rf = r < 0 ? -1 : ioctl(fd, FBIOGET_FSCREENINFO, &f);
  if (rf < 0 && r >= 0) e = errno;
  close(fd);
  if (r < 0 || rf < 0) {
    fprintf(stderr, "brick-hw: reading the screen info of %s failed: %s\n", fb_path(), strerror(e));
    return 1;
  }
  if (fb_usable_stride(&v, &f) == 0) return 1;
  printf("%ux%u\n", (unsigned)v.xres, (unsigned)v.yres);
  return 0;
}

/* Zeros the whole framebuffer memory (both pages), never past it: the kernel's smem_len, or a regular file's size (tests).
 * A write error before the end is a failure (EIO used to count as done). */
static int fb_clear_cmd(void) {
  int fd = open(fb_path(), O_WRONLY);
  if (fd < 0) {
    fprintf(stderr, "brick-hw: cannot open %s for clear: %s\n", fb_path(), strerror(errno));
    return 1;
  }
  struct stat st;
  struct fb_fix_screeninfo f;
  off_t limit = -1;
  memset(&f, 0, sizeof f);
  if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode)) limit = st.st_size;
  else if (ioctl(fd, FBIOGET_FSCREENINFO, &f) == 0 && f.smem_len > 0) limit = (off_t)f.smem_len;
  unsigned char zeros[4096];
  memset(zeros, 0, sizeof zeros);
  off_t written = 0;
  int rc = 0;
  for (;;) {
    size_t chunk = sizeof zeros;
    if (limit >= 0) {
      if (written >= limit) break;
      if ((off_t)chunk > limit - written) chunk = (size_t)(limit - written);
    }
    ssize_t n = write(fd, zeros, chunk);
    if (n < 0 && errno == EINTR) continue;
    if (n <= 0) {
      /* Without a known size the end of the device (ENOSPC, EFBIG, 0) is where clearing stops. */
      if (limit < 0 && (n == 0 || errno == ENOSPC || errno == EFBIG)) break;
      fprintf(stderr, "brick-hw: clearing %s stopped after %lld of %lld bytes: %s\n", fb_path(), (long long)written,
              (long long)limit, n == 0 ? "no progress" : strerror(errno));
      rc = 1;
      break;
    }
    written += n;
  }
  if (close(fd) < 0 && rc == 0) {
    fprintf(stderr, "brick-hw: closing %s after clear: %s\n", fb_path(), strerror(errno));
    rc = 1;
  }
  return rc;
}

/* Resize fb0 double-buffered at 32 bpp and verify the new geometry via FBIOGET_VSCREENINFO. */
static int fb_resize_cmd(int w, int h) {
  if (!valid_dim(w, h)) {
    fprintf(stderr, "brick-hw: invalid fb-resize dimensions %dx%d\n", w, h);
    return 2;
  }
  int fd = open(fb_path(), O_RDWR);
  if (fd < 0) {
    fprintf(stderr, "brick-hw: cannot open %s: %s\n", fb_path(), strerror(errno));
    return 1;
  }
  struct fb_var_screeninfo v;
  memset(&v, 0, sizeof v);
  if (ioctl(fd, FBIOGET_VSCREENINFO, &v) < 0) {
    fprintf(stderr, "brick-hw: FBIOGET_VSCREENINFO failed on %s: %s\n", fb_path(), strerror(errno));
    close(fd);
    return 1;
  }
  /* Drop old allocation first (best effort), then allocate the double-buffered page-0 geometry. */
  v.xres = v.yres = v.xres_virtual = v.yres_virtual = 0;
  v.bits_per_pixel = 32;
  (void)ioctl(fd, FBIOPUT_VSCREENINFO, &v);
  unsigned delay = env_us("BRICK_DISP_DELAY_US", 250000);
  if (delay > 0) usleep(delay);

  v.xres = (uint32_t)w;
  v.yres = (uint32_t)h;
  v.xres_virtual = (uint32_t)w;
  v.yres_virtual = (uint32_t)h * 2u;
  v.xoffset = 0;
  v.yoffset = 0;
  v.bits_per_pixel = 32;
  v.activate = FB_ACTIVATE_NOW | FB_ACTIVATE_FORCE;
  if (ioctl(fd, FBIOPUT_VSCREENINFO, &v) < 0) {
    fprintf(stderr, "brick-hw: FBIOPUT_VSCREENINFO %dx%d failed: %s\n", w, h, strerror(errno));
    close(fd);
    return 1;
  }
  struct fb_var_screeninfo check;
  struct fb_fix_screeninfo fix;
  memset(&check, 0, sizeof check);
  memset(&fix, 0, sizeof fix);
  if (ioctl(fd, FBIOGET_VSCREENINFO, &check) < 0 || ioctl(fd, FBIOGET_FSCREENINFO, &fix) < 0) {
    fprintf(stderr, "brick-hw: reading the screen info back failed: %s\n", strerror(errno));
    close(fd);
    return 1;
  }
  close(fd);
  /* The memory must hold both pages at the real row (the line length may be the old mode's, see fb_usable_stride). */
  if (fb_usable_stride(&check, &fix) == 0) {
    fprintf(stderr, "brick-hw: fb-resize %dx%d: the new screen is not usable for a CPU copy\n", w, h);
    return 1;
  }
  if (check.xres != (uint32_t)w || check.yres != (uint32_t)h || check.yres_virtual < (uint32_t)h * 2u) {
    fprintf(stderr, "brick-hw: fb-resize mismatch: wanted %dx%d (virt >= %d), got %ux%u (virt %ux%u)\n",
            w, h, h * 2, (unsigned)check.xres, (unsigned)check.yres,
            (unsigned)check.xres_virtual, (unsigned)check.yres_virtual);
    return 1;
  }
  return 0;
}

/* Commit fb0's sunxi DE2 scanout layer (channel 1, layer 0) and retry until read-back confirms it stuck. */
static int disp_layer_cmd(int fb_w, int fb_h, int out_w, int out_h) {
  if (!valid_dim(fb_w, fb_h) || !valid_dim(out_w, out_h)) {
    fprintf(stderr, "brick-hw: invalid disp-layer geometry %dx%d -> %dx%d\n", fb_w, fb_h, out_w, out_h);
    return 2;
  }
  int fd = open(disp_path(), O_RDWR);
  if (fd < 0) {
    fprintf(stderr, "brick-hw: cannot open %s: %s\n", disp_path(), strerror(errno));
    return 1;
  }
  struct sunxi_disp_layer_config cfg;
  unsigned long param[4] = {0, (unsigned long)&cfg, 1, 0};
  unsigned retry_us = env_us("BRICK_DISP_RETRY_US", 100000);
  int applied = 0;
  for (int attempt = 0; attempt < 20 && !applied; attempt++) {
    memset(&cfg, 0, sizeof cfg);
    cfg.channel = 1;
    cfg.layer_id = 0;
    if (ioctl(fd, DISP_LAYER_GET_CONFIG, param) < 0) {
      fprintf(stderr, "brick-hw: DISP_LAYER_GET_CONFIG failed: %s\n", strerror(errno));
      break;
    }
    cfg.enable = 1;
    for (int i = 0; i < 3; i++) {
      cfg.info.fb.size[i].width = (uint32_t)fb_w;
      cfg.info.fb.size[i].height = (uint32_t)fb_h * 2u;
    }
    cfg.info.fb.crop.x = 0;
    cfg.info.fb.crop.y = 0;
    cfg.info.fb.crop.width = ((int64_t)fb_w) << 32;
    cfg.info.fb.crop.height = ((int64_t)fb_h) << 32;
    cfg.info.screen_win.x = 0;
    cfg.info.screen_win.y = 0;
    cfg.info.screen_win.width = (uint32_t)out_w;
    cfg.info.screen_win.height = (uint32_t)out_h;
    if (ioctl(fd, DISP_LAYER_SET_CONFIG, param) < 0) {
      fprintf(stderr, "brick-hw: DISP_LAYER_SET_CONFIG failed: %s\n", strerror(errno));
      break;
    }
    if (retry_us > 0) usleep(retry_us);
    memset(&cfg, 0, sizeof cfg);
    cfg.channel = 1;
    cfg.layer_id = 0;
    if (ioctl(fd, DISP_LAYER_GET_CONFIG, param) < 0) break;
    applied = cfg.enable != 0
      && cfg.info.fb.size[0].width == (uint32_t)fb_w
      && cfg.info.fb.size[0].height == (uint32_t)fb_h * 2u
      && cfg.info.screen_win.width == (uint32_t)out_w
      && cfg.info.screen_win.height == (uint32_t)out_h
      && cfg.info.fb.crop.y == 0;
  }
  close(fd);
  if (!applied) {
    fprintf(stderr, "brick-hw: layer geometry %dx%d -> %dx%d did not stick\n", fb_w, fb_h, out_w, out_h);
    return 1;
  }
  return 0;
}

static const char *sysfs_backlight_dir(void) {
  const char *p = getenv("BRICK_BACKLIGHT0");
  if (p && *p) return p;
  const char *dev = getenv("POCKETUI_DEVICE");
  if (dev && !strcmp(dev, "smartpros")) return "/sys/class/backlight/backlight0";
  return NULL;
}

static int read_int(const char *path) {
  FILE *f = fopen(path, "r");
  if (!f) return -1;
  int v = -1;
  if (fscanf(f, "%d", &v) != 1) v = -1;
  fclose(f);
  return v;
}

static void write_int(const char *path, int v) {
  FILE *f = fopen(path, "w");
  if (!f) return;
  fprintf(f, "%d\n", v);
  fclose(f);
}

static int bl_get(void) {
  const char *bl = sysfs_backlight_dir();
  if (bl) {
    char p[560];
    snprintf(p, sizeof p, "%s/brightness", bl);
    return read_int(p);
  }
  int fd = open(disp_path(), O_RDWR);
  if (fd < 0) return -1;
  unsigned long a[4] = {0, 0, 0, 0};
  int r = ioctl(fd, DISP_LCD_GET_BRIGHTNESS, a);
  close(fd);
  return r < 0 ? -1 : r; /* the driver returns the value */
}

static int bl_set(int v) {
  const char *bl = sysfs_backlight_dir();
  if (bl) {
    char p[560];
    snprintf(p, sizeof p, "%s/brightness", bl);
    FILE *f = fopen(p, "w");
    if (!f) return -1;
    fprintf(f, "%d\n", v);
    return fclose(f) == 0 ? 0 : -1;
  }
  int fd = open(disp_path(), O_RDWR);
  if (fd < 0) return -1;
  unsigned long a[4] = {0, (unsigned long)v, 0, 0};
  int r = ioctl(fd, DISP_LCD_SET_BRIGHTNESS, a);
  close(fd);
  return r;
}

/* The event node whose input device has this name, from sysfs (the same names /proc/bus/input/devices lists). */
static int find_input_named(const char *want, char *out, size_t n) {
  const char *sys = getenv("BRICK_INPUT_SYS");
  if (!sys || !*sys) sys = "/sys/class/input";
  DIR *d = opendir(sys);
  if (!d) return -1;
  struct dirent *e;
  int found = -1;
  while ((e = readdir(d))) {
    if (strncmp(e->d_name, "event", 5)) continue;
    char p[600], name[128] = "";
    snprintf(p, sizeof p, "%s/%s/device/name", sys, e->d_name);
    FILE *f = fopen(p, "r");
    if (!f) continue;
    if (fgets(name, sizeof name, f)) name[strcspn(name, "\n")] = 0;
    fclose(f);
    if (!strcmp(name, want)) { snprintf(out, n, "/dev/input/%s", e->d_name); found = 0; break; }
  }
  closedir(d);
  return found;
}

static int find_power_dev(char *out, size_t n) { return find_input_named("axp2202-pek", out, n); }

/* ---- the Smart Pro S headphone jack: EV_SW SW_HEADPHONE_INSERT on "audiocodec Headphones" ------------------------------------------- */
#define JACK_NAME "audiocodec Headphones"

static int jack_open(void) {
  char path[512];
  const char *dev = getenv("BRICK_JACK_DEV");
  if (dev && *dev) snprintf(path, sizeof path, "%s", dev);
  else if (find_input_named(JACK_NAME, path, sizeof path) < 0) { fprintf(stderr, "brick-hw: no input device named %s\n", JACK_NAME); return -1; }
  int fd = open(path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) perror(path);
  return fd;
}

/* The switch's current state through EVIOCGSW: 1 plugged in, 0 out, -1 when the device cannot say. */
static int jack_state(int fd) {
  unsigned char bits[SW_MAX / 8 + 1];
  memset(bits, 0, sizeof bits);
  if (ioctl(fd, EVIOCGSW(sizeof bits), bits) < 0) return -1;
  return (bits[SW_HEADPHONE_INSERT / 8] >> (SW_HEADPHONE_INSERT % 8)) & 1;
}

static void jack_publish(int in) {
  const char *path = getenv("BRICK_HEADPHONES");
  if (path && *path) {
    char tmp[640];
    snprintf(tmp, sizeof tmp, "%s.tmp", path);
    FILE *fp = fopen(tmp, "w");
    if (fp) {
      fprintf(fp, "%d\n", in ? 1 : 0);
      if (fclose(fp) == 0) rename(tmp, path);
      else unlink(tmp);
    }
  }
  fprintf(stderr, "brick-hw: headphones %s\n", in ? "in" : "out");
  const char *cmd = getenv("BRICK_JACK_CMD");
  if (!cmd || !*cmd) return;
  pid_t pid = fork();
  if (pid < 0) { perror("brick-hw: fork"); return; }
  if (pid == 0) {
    execl(cmd, cmd, "jack", (char *)NULL);
    perror(cmd);
    _exit(127);
  }
  int status = 0;
  while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
  if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) fprintf(stderr, "brick-hw: %s jack failed\n", cmd);
}

static int jack_watch(void) {
  int fd = jack_open();
  if (fd < 0) return 1;
  int last = jack_state(fd);
  if (last >= 0) jack_publish(last);
  else fprintf(stderr, "brick-hw: the jack's state is unknown until it changes\n");
  for (;;) {
    struct input_event ev;
    ssize_t n = read(fd, &ev, sizeof ev);
    if (n == 0) { usleep(100000); continue; }       /* a FIFO whose writer went away: wait for the next one */
    if (n < 0) {
      if (errno == EINTR) continue;
      perror("brick-hw: jack");
      return 1;
    }
    if (n != (ssize_t)sizeof ev) continue;
    int now = -1;
    if (ev.type == EV_SW && ev.code == SW_HEADPHONE_INSERT) now = ev.value ? 1 : 0;
    else if (ev.type == EV_SYN && ev.code == SYN_DROPPED) now = jack_state(fd); /* events were lost: ask the device */
    if (now >= 0 && now != last) { last = now; jack_publish(now); }
  }
}

/* power_watch's lines in the log on the card. Each is written by a child that gets a tenth of a second and is then killed: a card
 * that no longer answers costs the line, never the power off or the next hold of the key. One stuck in the kernel does not die at
 * once either; power_watch collects it later when the power stayed on. */
static pid_t note_pid = -1;
static int note_gone(void) {
  if (note_pid > 0 && waitpid(note_pid, NULL, WNOHANG) == 0) return 0;
  note_pid = -1;
  return 1;
}
static void note(const char *text) {
  char line[256];
  struct timespec up = {0, 0};
  if (!note_gone()) return;                       /* the last one still hangs: the card takes no line now */
  clock_gettime(CLOCK_BOOTTIME, &up);
  int n = snprintf(line, sizeof line, "[+%ld.%02lds] brick-hw: %.200s\n", (long)up.tv_sec, up.tv_nsec / 10000000, text);
  note_pid = fork();
  if (note_pid < 0) return;
  if (note_pid == 0) {
    if (write(STDERR_FILENO, line, (size_t)n) == n) fdatasync(STDERR_FILENO);
    _exit(0);
  }
  for (int i = 0; i < 20; i++) { if (note_gone()) return; usleep(5000); }
  kill(note_pid, SIGKILL);
  for (int i = 0; i < 4; i++) { if (note_gone()) return; usleep(5000); }
}

static int power_watch(int hold_s) {
  char path[512];
  const char *dev = getenv("BRICK_POWER_DEV");
  const char *cmd = getenv("BRICK_POWER_CMD");
  if (!cmd || !*cmd) { fprintf(stderr, "brick-hw: BRICK_POWER_CMD is not set\n"); return 2; }
  if (dev && *dev) snprintf(path, sizeof path, "%s", dev);
  else if (find_power_dev(path, sizeof path) < 0) { fprintf(stderr, "brick-hw: no input device named axp2202-pek\n"); return 1; }
  int fd = open(path, O_RDONLY);
  if (fd < 0) { perror(path); return 1; }
  int down = 0, fired = 0;
  struct timespec t0 = {0, 0};
  for (;;) {
    int wait_ms = -1;
    if (down && !fired) {
      struct timespec now; clock_gettime(CLOCK_MONOTONIC, &now);
      long held = (now.tv_sec - t0.tv_sec) * 1000 + (now.tv_nsec - t0.tv_nsec) / 1000000;
      wait_ms = hold_s * 1000 - (int)held;
      if (wait_ms <= 0) {
        char text[200];
        fired = 1;
        /* Said before the power goes, so that a log that just ends can be told from a crash. */
        snprintf(text, sizeof text, "Power held for %d s: forced power off", hold_s);
        note(text);
        if (system(cmd) != 0) { snprintf(text, sizeof text, "%.180s failed", cmd); note(text); }
        continue;
      }
    }
    if (!note_gone() && (wait_ms < 0 || wait_ms > 1000)) wait_ms = 1000;
    struct pollfd p = {fd, POLLIN, 0};
    int r = poll(&p, 1, wait_ms);
    if (r <= 0) continue;
    struct input_event ev;
    ssize_t n = read(fd, &ev, sizeof ev);
    if (n == 0) { usleep(100000); continue; }       /* a FIFO whose writer went away: wait for the next one */
    if (n != (ssize_t)sizeof ev) continue;
    if (ev.type == EV_KEY && ev.code == KEY_POWER) {
      if (ev.value == 1) { down = 1; fired = 0; clock_gettime(CLOCK_MONOTONIC, &t0); }
      else if (ev.value == 0) down = 0;
    }
  }
}

/* ---- the Brick's own hardware: motor, lights, mute slider (docs/TRIMUI-BRICK-HW.md) ------------------------------------------------ */
static const char *sys_prefix(void) { const char *p = getenv("BRICK_SYS"); return p ? p : ""; }
static void sysp(char *out, size_t n, const char *rel) { snprintf(out, n, "%s/%s", sys_prefix(), rel); }
static int sys_read(const char *rel) { char p[700]; sysp(p, sizeof p, rel); return read_int(p); }
static int sys_exists(const char *rel) { char p[700]; sysp(p, sizeof p, rel); return access(p, F_OK) == 0; }
static void sys_put(const char *rel, const char *v) {
  char p[700]; sysp(p, sizeof p, rel);
  FILE *f = fopen(p, "w");
  if (!f) return;
  fprintf(f, "%s\n", v);
  fclose(f);
}

static void pin_setup(int pin, const char *dir) {
  char rel[96], v[16];
  snprintf(rel, sizeof rel, "sys/class/gpio/gpio%d/value", pin);
  if (!sys_exists(rel)) { snprintf(v, sizeof v, "%d", pin); sys_put("sys/class/gpio/export", v); }
  snprintf(rel, sizeof rel, "sys/class/gpio/gpio%d/direction", pin);
  if (sys_exists(rel)) sys_put(rel, dir);
}

static int smart_pro_s(void) {
  const char *dev = getenv("POCKETUI_DEVICE");
  return (dev && !strcmp(dev, "smartpros")) || sys_exists("sys/class/devfreq/1800000.gpu") ||
         sys_exists("sys/class/drm/card0-DSI-1/force_rotate");
}

static int slider_pin_number(void) {
  if (smart_pro_s()) return 363;
  const char *env = getenv("BRICK_SLIDER_GPIO");
  if (env && *env) {
    int n = atoi(env);
    if (n > 0) return n;
  }
  return 243;
}

static int slider_value(void) {
  char rel[96];
  snprintf(rel, sizeof rel, "sys/class/gpio/gpio%d/value", slider_pin_number());
  return sys_read(rel);
}

/* Settings > Lights & buttons > FN switch: only an absent/empty file or explicit "mute" in
 * BRICK_SLIDER_CFG (<data>/brick-slider) drives audio mute. Any other mode (nothing,
 * fast_forward, night_light, leds_off) leaves volume unmuted and is handled as a RAM overlay by
 * pocket-ui via BRICK_SLIDER_STATE. */
static int slider_is_mute(void) {
  const char *f = getenv("BRICK_SLIDER_CFG");
  char buf[32] = {0};
  if (!f || !*f) return 1;
  FILE *fp = fopen(f, "r");
  if (!fp) return 1;
  if (!fgets(buf, sizeof buf, fp)) buf[0] = 0;
  fclose(fp);
  char *s = buf;
  while (*s == ' ' || *s == '\t' || *s == '\r' || *s == '\n') s++;
  size_t n = strlen(s);
  while (n > 0 && (s[n - 1] == ' ' || s[n - 1] == '\t' || s[n - 1] == '\r' || s[n - 1] == '\n')) s[--n] = 0;
  return n == 0 || strcmp(s, "mute") == 0;
}

static void publish_slider_state(const char *path, int active, unsigned long seq) {
  if (!path || !*path) return;
  char tmp[640];
  snprintf(tmp, sizeof tmp, "%s.tmp", path);
  FILE *fp = fopen(tmp, "w");
  if (!fp) return;
  fprintf(fp, "%d %lu\n", active ? 1 : 0, seq);
  fclose(fp);
  rename(tmp, path);
}

static int slider_watch(void) {
  const char *cmd = getenv("BRICK_SLIDER_CMD");
  if (!cmd || !*cmd) { fprintf(stderr, "brick-hw: BRICK_SLIDER_CMD is not set\n"); return 2; }
  const char *state_path = getenv("BRICK_SLIDER_STATE");
  const char *m = getenv("BRICK_SLIDER_MUTED");
  int muted_at = m && *m == '0' ? 0 : 1;   /* the slider down (1) is active on the real Brick */
  pin_setup(slider_pin_number(), "in");
  int last_mute = -2;
  int last_phys = -2;
  unsigned long seq = 0;
  for (;;) {
    int v = slider_value();
    if (v >= 0) {
      int active = (v == muted_at) ? 1 : 0;
      /* Debounce transitions after startup so switch chatter does not spam overlays or audio. */
      if (last_phys >= 0 && active != last_phys) {
        usleep(50000);
        int confirm = slider_value();
        if (confirm < 0 || ((confirm == muted_at) ? 1 : 0) != active) {
          usleep(100000);
          continue;
        }
      }
      if (active != last_phys) {
        last_phys = active;
        seq++;
        publish_slider_state(state_path, active, seq);
      }
      int is_mute = slider_is_mute();
      int want_mute = is_mute ? active : 0;
      /* At the start a switch that does something else says nothing about the sound: a mute from before stays. */
      if (last_mute == -2 && !is_mute) last_mute = 0;
      if (want_mute != last_mute) {
        char line[700];
        snprintf(line, sizeof line, "%s %s", cmd, want_mute ? "mute" : "unmute");
        fprintf(stderr, "brick-hw: slider %d: %s\n", v, line);
        if (system(line) != 0) fprintf(stderr, "brick-hw: %s failed\n", line);
        last_mute = want_mute;
      }
    }
    usleep(150000);
  }
}

static void motor_pulse(int ms, const char *volt) {
  pin_setup(227, "out");
  if (volt && *volt && sys_exists("sys/class/motor/voltage")) sys_put("sys/class/motor/voltage", volt);
  sys_put("sys/class/gpio/gpio227/value", "1");
  usleep((useconds_t)ms * 1000);
  sys_put("sys/class/gpio/gpio227/value", "0");
}

static const char *ZONES[] = {"lr", "m", "f1", "f2"};

static void led_apply(const char *hex, int mode, int scale) {
  char rel[96], v[16];
  sys_put("sys/class/led_anim/effect_enable", "0");
  for (int i = 0; i < 4; i++) {
    snprintf(rel, sizeof rel, "sys/class/led_anim/effect_rgb_hex_%s", ZONES[i]);
    if (sys_exists(rel)) sys_put(rel, hex);
    snprintf(rel, sizeof rel, "sys/class/led_anim/effect_cycles_%s", ZONES[i]);
    if (sys_exists(rel)) sys_put(rel, "-1");
    snprintf(rel, sizeof rel, "sys/class/led_anim/effect_%s", ZONES[i]);
    snprintf(v, sizeof v, "%d", mode);
    if (sys_exists(rel)) sys_put(rel, v);
  }
  snprintf(v, sizeof v, "%d", scale);
  sys_put("sys/class/led_anim/max_scale", v);
  sys_put("sys/class/led_anim/effect_enable", "1");
}

static void print_file(const char *rel) {
  char p[700], buf[256] = "";
  sysp(p, sizeof p, rel);
  FILE *f = fopen(p, "r");
  if (!f) { printf("%s: (not there)\n", rel); return; }
  if (fgets(buf, sizeof buf, f)) buf[strcspn(buf, "\n")] = 0;
  fclose(f);
  printf("%s: %s\n", rel, buf);
}

static void list_dir(const char *rel) {
  char p[700];
  sysp(p, sizeof p, rel);
  DIR *d = opendir(p);
  if (!d) { printf("%s: (not there)\n", rel); return; }
  struct dirent *e;
  while ((e = readdir(d))) if (e->d_name[0] != '.') printf("%s/%s\n", rel, e->d_name);
  closedir(d);
}

static int hw_command(int argc, char **argv) {
  const char *c = argv[1];
  if (!strcmp(c, "fb-size")) return fb_size_cmd();
  if (!strcmp(c, "fb-clear")) return fb_clear_cmd();
  if (!strcmp(c, "fb-resize") && argc >= 4) return fb_resize_cmd(atoi(argv[2]), atoi(argv[3]));
  if (!strcmp(c, "disp-layer") && argc >= 6) return disp_layer_cmd(atoi(argv[2]), atoi(argv[3]), atoi(argv[4]), atoi(argv[5]));
  if (!strcmp(c, "slider-get")) {
    pin_setup(slider_pin_number(), "in");
    int v = slider_value();
    if (v < 0) { fprintf(stderr, "brick-hw: cannot read gpio%d\n", slider_pin_number()); return 1; }
    printf("%d\n", v);
    return 0;
  }
  if (!strcmp(c, "slider-watch")) return slider_watch();
  if (!strcmp(c, "jack-get")) {
    int fd = jack_open();
    if (fd < 0) return 1;
    int v = jack_state(fd);
    close(fd);
    if (v < 0) { fprintf(stderr, "brick-hw: cannot read the headphone switch of %s\n", JACK_NAME); return 1; }
    printf("%d\n", v);
    return 0;
  }
  if (!strcmp(c, "jack-watch")) return jack_watch();
  /* These diagnostics drive the A133P pin and voltage control only. */
  if ((!strcmp(c, "motor-info") || !strcmp(c, "motor-pulse")) && smart_pro_s()) return 1;
  if (!strcmp(c, "motor-info")) {
    print_file("sys/class/gpio/gpio227/value");
    print_file("sys/class/gpio/gpio227/direction");
    list_dir("sys/class/motor");
    print_file("sys/class/motor/voltage");
    return 0;
  }
  if (!strcmp(c, "motor-pulse") && argc >= 3) {
    int ms = atoi(argv[2]);
    if (ms < 1) ms = 1;
    if (ms > 2000) ms = 2000;
    motor_pulse(ms, argc > 3 ? argv[3] : NULL);
    return 0;
  }
  if (!strcmp(c, "led-info")) {
    list_dir("sys/class/led_anim");
    print_file("sys/class/led_anim/max_scale");
    print_file("sys/class/led_anim/effect_enable");
    for (int i = 0; i < 4; i++) {
      char rel[96];
      snprintf(rel, sizeof rel, "sys/class/led_anim/effect_%s", ZONES[i]);
      print_file(rel);
      snprintf(rel, sizeof rel, "sys/class/led_anim/effect_rgb_hex_%s", ZONES[i]);
      print_file(rel);
    }
    return 0;
  }
  if (!strcmp(c, "led-set") && argc >= 3) {
    /* RRGGBB in 0..255 per channel, on the driver's 0..60 scale */
    unsigned long rgb = strtoul(argv[2], NULL, 16);
    int pct = argc > 3 ? atoi(argv[3]) : 50;
    if (pct < 0) pct = 0;
    if (pct > 100) pct = 100;
    char hex[16];
    snprintf(hex, sizeof hex, "%02x%02x%02x", (int)(((rgb >> 16) & 255) * 60 + 127) / 255, (int)(((rgb >> 8) & 255) * 60 + 127) / 255, (int)((rgb & 255) * 60 + 127) / 255);
    led_apply(hex, 4, pct * 60 / 100);
    return 0;
  }
  if (!strcmp(c, "led-off")) {
    led_apply("000000", 0, 0);
    sys_put("sys/class/led_anim/effect_enable", "0");
    /* the driver's raw picture glows on past the effects (03.11.): all 23 LEDs black */
    if (sys_exists("sys/class/led_anim/anim_frames_enable")) sys_put("sys/class/led_anim/anim_frames_enable", "0");
    if (sys_exists("sys/class/led_anim/frame_hex")) {
      char black[23 * 7 + 1] = "";
      for (int i = 0; i < 23; i++) strcat(black, "000000 ");
      sys_put("sys/class/led_anim/frame_hex", black);
    }
    return 0;
  }
  return -1;
}

/* Stock shells need not provide timeout. Keep the command's stdin (amixer ramps)
 * and kill its whole process group on expiry, including helpers holding a pipe. */
static int limited(int seconds, char **args) {
  if (seconds < 1 || seconds > 600) return 2;
  sigset_t set, old;
  sigemptyset(&set);
  sigaddset(&set, SIGCHLD);
  if (sigprocmask(SIG_BLOCK, &set, &old)) return 1;
  pid_t child = fork();
  if (child < 0) return 1;
  if (!child) {
    if (setpgid(0, 0) || sigprocmask(SIG_SETMASK, &old, NULL)) _exit(126);
    execvp(args[0], args);
    _exit(127);
  }
  setpgid(child, child);
  struct timespec start, now, left = {seconds, 0};
  clock_gettime(CLOCK_MONOTONIC, &start);
  for (;;) {
    int status;
    pid_t r = waitpid(child, &status, WNOHANG);
    if (r == child) return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
    if (r < 0 && errno != EINTR) return 1;
    if (left.tv_sec < 0) break;
    sigtimedwait(&set, NULL, &left);
    clock_gettime(CLOCK_MONOTONIC, &now);
    left.tv_sec = seconds + start.tv_sec - now.tv_sec;
    left.tv_nsec = start.tv_nsec - now.tv_nsec;
    if (left.tv_nsec < 0) { left.tv_sec--; left.tv_nsec += 1000000000; }
  }
  kill(-child, SIGKILL);
  kill(child, SIGKILL);
  return 124;
}

/* seed-rng: Linux 4.9 answers getrandom() only once its random generator is initialised from its own noise, about 8 s after
 * power-on on the H700 (no hardware generator). Anything that asks earlier waits that long: the window system's hash
 * tables ask for a random key while the first picture is being set up. The seed kept from the last session (written at
 * shutdown) is mixed in by the system's start, but not counted, so the wait stays. This counts it (RNDADDENTROPY, which
 * needs root), so the generator is ready at once, and replaces the file straight away with fresh bytes from the now ready
 * generator: a seed is never counted twice. It is only counted when its replacement can be written; a seed it cannot
 * replace (read-only folder, a link, too short) is left alone and nothing is counted. Never fails the caller: exit 0 when
 * the generator is ready afterwards, 1 when it still gathers on its own. BRICK_RNG_DEV and BRICK_RNG_COLD (pretend the
 * generator is not ready yet) are for the host test. */
static int rng_ready(void) {
  if (getenv("BRICK_RNG_COLD")) return 0;
  unsigned char b[16];
  long r = syscall(SYS_getrandom, b, sizeof b, GRND_NONBLOCK);
  return r == (long)sizeof b;
}
static int rng_fresh(unsigned char *buf, size_t n) {
  size_t got = 0;
  while (got < n) {
    long r = syscall(SYS_getrandom, buf + got, n - got, GRND_NONBLOCK);
    if (r < 0) { if (errno == EINTR) continue; return -1; }
    got += (size_t)r;
  }
  return 0;
}
/* The new seed: written to FILE.new, synced, then renamed over FILE. */
static int seed_replace(int fd, const char *tmp, const char *file) {
  unsigned char fresh[512];
  if (rng_fresh(fresh, sizeof fresh) < 0) return -1;
  size_t off = 0;
  while (off < sizeof fresh) {
    ssize_t w = write(fd, fresh + off, sizeof fresh - off);
    if (w < 0) { if (errno == EINTR) continue; return -1; }
    off += (size_t)w;
  }
  if (fsync(fd) < 0) return -1;
  return rename(tmp, file);
}
static int seed_rng(const char *file) {
  char tmp[600];
  snprintf(tmp, sizeof tmp, "%s.pocket-new", file);
  unlink(tmp); /* a leftover of a start that stopped half way: ours by name */
  int ready = rng_ready();
  unsigned char seed[512];
  ssize_t len = 0;
  int in = open(file, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
  if (in >= 0) {
    struct stat st;
    if (fstat(in, &st) == 0 && S_ISREG(st.st_mode)) {
      while (len < (ssize_t)sizeof seed) {
        ssize_t r = read(in, seed + len, sizeof seed - (size_t)len);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) break;
        len += r;
      }
    }
    close(in);
  }
  int out = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
  if (out < 0) {
    printf("seed-rng: cannot write %s (%s): seed left alone and not counted; %s\n", tmp, strerror(errno),
           ready ? "the generator is ready" : "the generator gathers on its own");
    return ready ? 0 : 1;
  }
  if (!ready) {
    if (len < 32) {
      close(out); unlink(tmp);
      printf("seed-rng: no seed in %s (%zd bytes): the generator gathers on its own\n", file, len);
      return 1;
    }
    const char *dev = getenv("BRICK_RNG_DEV");
    int rnd = open(dev && *dev ? dev : "/dev/urandom", O_RDWR | O_CLOEXEC);
    union { struct rand_pool_info info; unsigned char raw[sizeof(struct rand_pool_info) + 512]; } add;
    memset(&add, 0, sizeof add);
    add.info.entropy_count = (int)len * 8;
    add.info.buf_size = (int)len;
    memcpy(add.info.buf, seed, (size_t)len);
    int rc = rnd >= 0 ? ioctl(rnd, RNDADDENTROPY, &add.info) : -1;
    int err = errno;
    if (rnd >= 0) close(rnd);
    memset(&add, 0, sizeof add);
    memset(seed, 0, sizeof seed);
    if (rc < 0 || !rng_ready()) {
      close(out); unlink(tmp);
      printf("seed-rng: the seed was not counted (%s): the generator gathers on its own\n", rc < 0 ? strerror(err) : "still not ready");
      return 1;
    }
  }
  int rc = seed_replace(out, tmp, file);
  int err = errno;
  close(out);
  if (rc < 0) {
    unlink(tmp);
    printf("seed-rng: the generator is ready, but the new seed was not written (%s)\n", strerror(err));
    return 0;
  }
  printf("seed-rng: the generator is ready (%s), new seed in %s\n", ready ? "it was already" : "the kept seed counted", file);
  return 0;
}

int main(int argc, char **argv) {
  if (argc >= 4 && !strcmp(argv[1], "limit")) return limited(atoi(argv[2]), argv + 3);
  if (argc >= 3 && !strcmp(argv[1], "seed-rng")) return seed_rng(argv[2]);
  if (argc >= 2) { int r = hw_command(argc, argv); if (r >= 0) return r; }
  if (argc >= 2 && !strcmp(argv[1], "bl-get")) {
    int v = bl_get();
    if (v < 0) { fprintf(stderr, "brick-hw: cannot read the brightness through %s\n", disp_path()); return 1; }
    printf("%d\n", v);
    return 0;
  }
  if (argc >= 3 && !strcmp(argv[1], "bl-set")) {
    int v = atoi(argv[2]);
    if (v < 0) v = 0;
    if (v > MAXB) v = MAXB;
    return bl_set(v) < 0 ? 1 : 0;
  }
  if (argc >= 3 && !strcmp(argv[1], "watch")) {
    char dir[512], br[560], mx[560];
    snprintf(dir, sizeof dir, "%s", argv[2]);
    snprintf(br, sizeof br, "%s/brightness", dir);
    snprintf(mx, sizeof mx, "%s/max_brightness", dir);
    mkdir(dir, 0755);
    write_int(mx, MAXB);
    int pct = argc > 3 ? atoi(argv[3]) : 70;
    if (read_int(br) < 0) write_int(br, MAXB * pct / 100);
    int last = -1;
    /* A write by pocket-ui is a truncate and a write; the close is when the whole value is there. */
    int ino = inotify_init1(IN_NONBLOCK);
    if (ino >= 0 && inotify_add_watch(ino, dir, IN_CLOSE_WRITE | IN_MOVED_TO) < 0) { close(ino); ino = -1; }
    for (;;) {
      int v = read_int(br);
      if (v >= 0 && v != last) {
        if (v > MAXB) v = MAXB;
        if (bl_set(v) == 0) last = v; /* a failed ioctl is tried again on the next round */
      }
      if (ino >= 0) {
        struct pollfd pf = {ino, POLLIN, 0};
        if (poll(&pf, 1, 500) > 0) {
          char buf[4096];
          while (read(ino, buf, sizeof buf) > 0) {} /* the events only say "look again" */
        }
      } else {
        usleep(500000);
      }
    }
  }
  if (argc >= 2 && !strcmp(argv[1], "power-watch")) return power_watch(argc > 2 ? atoi(argv[2]) : 6);
  fprintf(stderr, "usage: brick-hw bl-get | bl-set N | watch DIR [PERCENT] | power-watch [HOLD_S] | fb-size | fb-clear | fb-resize W H | disp-layer FBW FBH OUTW OUTH | slider-get | slider-watch | motor-info | motor-pulse MS [V] | led-info | led-set RRGGBB [PCT] | led-off | jack-get | jack-watch | seed-rng FILE\n");
  return 2;
}
