/* SPDX-License-Identifier: LGPL-2.1-or-later
 * pocket-media engine ABI. */
#ifndef POCKETMEDIA_H
#define POCKETMEDIA_H
#include <stdint.h>

#define PM_ABI 1u
/* pocket_media_api answers this as well when H.265 plays. */
#define PM_ASK_HEVC 0x48455643u

enum {
  PM_OK = 0, PM_FULL = 1, PM_AGAIN = 2, PM_EOF = 3,
  PM_ERR_ARG = -1, PM_ERR_FORMAT = -2, PM_ERR_STREAMS = -3, PM_ERR_LIMIT = -4,
  PM_ERR_MEMORY = -5, PM_ERR_DECODE = -6, PM_ERR_SPACE = -7, PM_ERR_NONE = -8, PM_ERR_SIZE = -9
};

typedef struct pm_session pm_session;

typedef struct { uint32_t size; int64_t pts_us, dur_us; uint32_t w, h, pitch, sar_num, sar_den, flags; } pm_frame;
typedef struct { uint32_t size; int64_t pts_us; uint32_t frames, flags; } pm_pcm;
typedef struct { uint32_t size; void *ctx; int64_t length;
  int32_t (*read_at)(void *ctx, int64_t off, uint8_t *dst, uint32_t len); } pm_io;
/* 0 in any field means "engine default"; callers can only lower a limit. */
typedef struct { uint32_t size, max_streams, max_chapters, max_w, max_h, max_channels, max_rate, max_probe, max_packet, threads; } pm_limits;
typedef struct {
  uint32_t size;
  int64_t dur_us;                       /* -1: unknown */
  uint32_t n_audio, n_text, n_chapters;
  uint32_t w, h, fps_num, fps_den;      /* 0: no moving picture */
  uint32_t rate, channels;              /* 0: no sound */
  uint32_t cover_w, cover_h;            /* 0: no cover */
  char format[40], vcodec[16], acodec[16], ccodec[16];
  char title[256], artist[256];
} pm_info;

typedef struct pm_api {
  uint32_t abi, size;
  int  (*open)   (const pm_io *, const pm_limits *, uint32_t out_rate, pm_session **);
  int  (*info)   (pm_session *, pm_info *);
  int  (*chapter)(pm_session *, uint32_t i, char *utf8, uint32_t cap, int64_t *from_us);
  int  (*pump)   (pm_session *);
  int  (*video)  (pm_session *, uint8_t *dst, uint32_t cap, uint32_t max_w, pm_frame *);
  int  (*audio)  (pm_session *, int16_t *dst, uint32_t max_frames, pm_pcm *);
  int  (*text)   (pm_session *, char *utf8, uint32_t cap, int64_t *from_us, int64_t *to_us);
  int  (*seek)   (pm_session *, int64_t target_us);
  int  (*select) (pm_session *, int audio, int text);
  int  (*load)   (pm_session *, int level);
  int  (*still)  (pm_session *, int64_t at_us, uint8_t *dst, uint32_t cap, pm_frame *); /* at_us < 0: cover */
  void (*close)  (pm_session *);
} pm_api;

__attribute__((visibility("default"))) const pm_api *pocket_media_api(uint32_t abi);   /* the only export */
#endif
