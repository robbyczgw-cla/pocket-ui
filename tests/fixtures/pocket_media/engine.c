/* A small engine with the real one's interface, for tests/pocket_media_worker.rs. The first byte of the media file says
 * what it does, the rest is the title. A good file has 48 pictures at 25 a second, a square wave and three subtitles.
 * 'H' and 'G' say their picture is H.265 or H.264 of the size in the title. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#include "pocketmedia.h"

#define FRAMES 48
#define STEP_US 40000
#define QUEUE 4
static const int CUES[3] = {4, 20, 36};

struct pm_session {
  uint32_t rate, amp;
  int pumped, shown, cue, eof, sound;
  uint64_t heard;                       /* stereo frames */
  char kind, title[64];
};

#ifdef MARK
/* Runs inside dlopen: the file shows that the library was loaded. */
__attribute__((constructor)) static void mark(void) { close(open(MARK, O_CREAT | O_WRONLY, 0666)); }
#endif

static void *nothing(void *a) { return a; }

static void attack(char kind) {
  static char page[8192];
  switch (kind) {
    case 'o': syscall(SYS_openat, AT_FDCWD, "/etc/passwd", O_RDONLY, 0); break;
    case 's': syscall(SYS_socket, AF_INET, SOCK_STREAM, 0); break;
    case 'c': syscall(SYS_connect, 3, page, 16); break;
    case 'k': syscall(SYS_clone, SIGCHLD, 0, 0, 0, 0); break;
    case 'x': syscall(SYS_execve, "/bin/sh", 0, 0); break;
    case 'u': syscall(SYS_unlinkat, AT_FDCWD, "/etc/passwd", 0); break;
    case 'i': syscall(SYS_kill, getppid(), 0); break;
    case 'r': syscall(SYS_sendmsg, 3, page, 0); break;
    case 'w': syscall(SYS_write, 4, page, 1); break;
    case 'e': syscall(SYS_mmap, 0, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); break;
    case 'E': syscall(SYS_mprotect, ((uintptr_t)page + 4095) & ~4095UL, 4096, PROT_READ | PROT_EXEC); break;
    case 'M': syscall(SYS_mmap, 0, 4096, PROT_READ, MAP_PRIVATE, 4, 0); break;
    case 'a': abort();
    default: return;
  }
  /* Still here: the caller sees an answer instead of a dead process. */
}

static volatile uintptr_t kept_memory;

static int open_(const pm_io *io, const pm_limits *lim, uint32_t rate, pm_session **out) {
  *out = NULL;
  if (io->size != sizeof *io || lim->size != sizeof *lim || lim->threads > 4) return PM_ERR_ARG;
  char head[65] = {0};
  int n = io->read_at(io->ctx, 0, (uint8_t *)head, 64);
  if (n < 1 || io->length < n) return PM_ERR_FORMAT;
  if (head[0] == 'f') return PM_ERR_FORMAT;
  if (head[0] == 'l') return PM_ERR_LIMIT;
  if (head[0] == 0x1a) return head[4] == 'f' ? PM_ERR_FORMAT : head[4] == 'z' ? PM_ERR_SIZE : PM_ERR_LIMIT;   /* Matroska it says no to */
  if (head[0] == 'm') {                 /* touches what it gets; volatile keeps optimizing compilers from eliding it */
    size_t much = 400u << 20;
    volatile unsigned char *p = malloc(much);
    if (!p) return PM_ERR_MEMORY;
    for (size_t i = 0; i < much; i += 4096) p[i] = 1;
    kept_memory ^= (uintptr_t)p + p[much - 1];
  }
  /* What FFmpeg does as well: threads, and a formatted time. */
  pthread_t t[4];
  for (int i = 0; i < 4; i++) if (pthread_create(&t[i], NULL, nothing, NULL)) return PM_ERR_MEMORY;
  for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
  time_t zero = 0;
  struct tm tm;
  char year[8];
  strftime(year, sizeof year, "%Y", localtime_r(&zero, &tm));
  if (strcmp(year, "1970")) return PM_ERR_FORMAT;
  pm_session *s = calloc(1, sizeof *s);
  if (!s) return PM_ERR_MEMORY;
  s->kind = head[0];
  s->rate = rate;
  s->amp = 2000;
  strcpy(s->title, head + 1);
  *out = s;
  return PM_OK;
}

static int info(pm_session *s, pm_info *o) {
  if (o->size != sizeof *o) return PM_ERR_ARG;
  memset(o, 0, sizeof *o);
  o->size = sizeof *o;
  o->dur_us = (int64_t)FRAMES * STEP_US;
  o->n_audio = 2; o->n_text = 1; o->n_chapters = 2;
  o->w = 64; o->h = 36; o->fps_num = 25; o->fps_den = 1;
  o->rate = 44100; o->channels = 6;
  o->cover_w = o->cover_h = 32;
  strcpy(o->format, "matroska,webm"); strcpy(o->vcodec, "h264"); strcpy(o->acodec, "aac"); strcpy(o->ccodec, "png");
  strcpy(o->title, s->title); strcpy(o->artist, "Nobody");
  if (s->kind == 'H' || s->kind == 'G') {
    if (sscanf(s->title, "%ux%u", &o->w, &o->h) != 2) return PM_ERR_FORMAT;
    strcpy(o->vcodec, s->kind == 'H' ? "hevc" : "h264");
  }
  if (s->kind == '3') o->n_chapters = 1u << 30;
  return PM_OK;
}

static int chapter(pm_session *s, uint32_t i, char *u, uint32_t cap, int64_t *from) {
  (void)s;
  if (i > 1) return PM_ERR_ARG;
  snprintf(u, cap, "Chapter %u", i + 1);
  *from = i * 1000000;
  return PM_OK;
}

static int pump(pm_session *s) {
  attack(s->kind);
  if (s->kind == 'h') for (;;) sleep(1);
  if (s->kind == '9') return 77;
  if (s->pumped - s->shown >= QUEUE) return PM_FULL;
  if (s->pumped == FRAMES) { s->eof = 1; return PM_EOF; }
  s->pumped++;
  return PM_OK;
}

static int paint(const pm_session *s, int n, uint32_t w, uint32_t h, uint8_t *dst, uint32_t cap, pm_frame *o) {
  const uint32_t pitch = ((w + 15) & ~15u) * 4 + 64;   /* a gap after every line */
  if (pitch * h > cap) return PM_ERR_SPACE;
  memset(dst, 0xee, pitch * h);
  for (uint32_t y = 0; y < h; y++) for (uint32_t x = 0; x < w; x++) {
    uint8_t *p = dst + y * pitch + x * 4;
    p[0] = s->kind == 'b' ? 0 : (uint8_t)x; p[1] = s->kind == 'b' ? 0 : (uint8_t)y; p[2] = s->kind == 'b' ? 0 : (uint8_t)n; p[3] = 0;
  }
  o->w = w; o->h = h; o->pitch = pitch; o->sar_num = o->sar_den = 1; o->flags = n % 12 == 0;
  o->pts_us = (int64_t)n * STEP_US; o->dur_us = STEP_US;
  if (s->kind == '1') o->w = 4000;
  if (s->kind == '2') o->pitch = 4;
  if (s->kind == '4') o->pts_us = INT64_MIN;
  return PM_OK;
}

static int video(pm_session *s, uint8_t *dst, uint32_t cap, uint32_t max_w, pm_frame *o) {
  if (o->size != sizeof *o) return PM_ERR_ARG;
  if (s->shown == s->pumped) return s->eof ? PM_EOF : PM_AGAIN;
  const int half = max_w && 128 > 3 * max_w;
  return paint(s, s->shown++, half ? 32 : 64, half ? 18 : 36, dst, cap, o);
}

static int audio(pm_session *s, int16_t *dst, uint32_t max, pm_pcm *o) {
  if (o->size != sizeof *o) return PM_ERR_ARG;
  if (s->sound < 0) return PM_ERR_NONE;
  const uint64_t have = (uint64_t)s->pumped * STEP_US * s->rate / 1000000;
  if (s->heard >= have) return s->eof ? PM_EOF : PM_AGAIN;
  uint32_t n = have - s->heard < max ? (uint32_t)(have - s->heard) : max;
  o->pts_us = (int64_t)(s->heard * 1000000 / s->rate); o->flags = 0;
  for (uint32_t i = 0; i < n; i++) {
    const int v = s->kind == 'q' ? 0 : (s->heard + i) / 50 % 2 ? (int)s->amp : -(int)s->amp;
    dst[2 * i] = (int16_t)v; dst[2 * i + 1] = (int16_t)-v;
  }
  s->heard += n;
  o->frames = s->kind == '5' ? 60000 : n;
  return PM_OK;
}

static int text(pm_session *s, char *u, uint32_t cap, int64_t *from, int64_t *to) {
  const int all = s->kind == 't' ? 2 : 3;
  if (s->cue >= all || CUES[s->cue] >= s->pumped) return s->eof ? PM_EOF : PM_AGAIN;
  *from = (int64_t)CUES[s->cue] * STEP_US; *to = *from + 500000;
  snprintf(u, cap, "Line %d\nof \xc3\xa4 film", ++s->cue);
  return PM_OK;
}

static int seek(pm_session *s, int64_t t) {
  if (t < 0 || t >= (int64_t)FRAMES * STEP_US) return PM_ERR_ARG;
  s->pumped = s->shown = (int)(t / STEP_US);
  s->heard = (uint64_t)s->pumped * STEP_US * s->rate / 1000000;
  s->eof = 0;
  for (s->cue = 0; s->cue < 3 && CUES[s->cue] < s->pumped;) s->cue++;
  return PM_OK;
}

static int select_(pm_session *s, int a, int t) {
  if (a < -1 || a > 1 || t < -1 || t > 0) return PM_ERR_ARG;
  s->sound = a; s->amp = a == 1 ? 500 : 2000;
  return PM_OK;
}

static int load(pm_session *s, int level) { (void)s; return level < 0 || level > 2 ? PM_ERR_ARG : PM_OK; }

static int still(pm_session *s, int64_t at, uint8_t *dst, uint32_t cap, pm_frame *o) {
  if (at < 0) { int rc = paint(s, 200, 32, 32, dst, cap, o); o->pts_us = -1; o->dur_us = 0; return rc; }
  if (at >= (int64_t)FRAMES * STEP_US) return PM_EOF;
  return paint(s, (int)(at / STEP_US), 64, 36, dst, cap, o);
}

static void close_(pm_session *s) { free(s); }

static const pm_api API = {
#ifdef OTHER_ABI
  PM_ABI + 1,
#else
  PM_ABI,
#endif
  sizeof(pm_api), open_, info, chapter, pump, video, audio, text, seek, select_, load, still, close_
};

const pm_api *pocket_media_api(uint32_t abi) {
#ifdef ANY_ABI
  (void)abi;
  return &API;
#else
#ifdef HEVC
  if (abi == PM_ASK_HEVC) return &API;
#endif
  return abi == PM_ABI ? &API : NULL;
#endif
}
