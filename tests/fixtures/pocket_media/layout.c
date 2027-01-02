/* Sizes, offsets and codes of the engine's interface as the C compiler sees them (tests/pocket_media_worker.rs). */
#include <stddef.h>
#include <stdio.h>
#include "pocketmedia.h"

#define SIZE(t) printf(#t " %zu\n", sizeof(t))
#define AT(t, f) printf(#t "." #f " %zu\n", offsetof(t, f))
#define CODE(c) printf(#c " %d\n", (int)c)

int main(void) {
  SIZE(pm_frame); AT(pm_frame, size); AT(pm_frame, pts_us); AT(pm_frame, dur_us); AT(pm_frame, w); AT(pm_frame, h);
  AT(pm_frame, pitch); AT(pm_frame, sar_num); AT(pm_frame, sar_den); AT(pm_frame, flags);
  SIZE(pm_pcm); AT(pm_pcm, size); AT(pm_pcm, pts_us); AT(pm_pcm, frames); AT(pm_pcm, flags);
  SIZE(pm_io); AT(pm_io, size); AT(pm_io, ctx); AT(pm_io, length); AT(pm_io, read_at);
  SIZE(pm_limits); AT(pm_limits, size); AT(pm_limits, max_streams); AT(pm_limits, max_chapters); AT(pm_limits, max_w);
  AT(pm_limits, max_h); AT(pm_limits, max_channels); AT(pm_limits, max_rate); AT(pm_limits, max_probe);
  AT(pm_limits, max_packet); AT(pm_limits, threads);
  SIZE(pm_info); AT(pm_info, size); AT(pm_info, dur_us); AT(pm_info, n_audio); AT(pm_info, n_text); AT(pm_info, n_chapters);
  AT(pm_info, w); AT(pm_info, h); AT(pm_info, fps_num); AT(pm_info, fps_den); AT(pm_info, rate); AT(pm_info, channels);
  AT(pm_info, cover_w); AT(pm_info, cover_h); AT(pm_info, format); AT(pm_info, vcodec); AT(pm_info, acodec);
  AT(pm_info, ccodec); AT(pm_info, title); AT(pm_info, artist);
  SIZE(pm_api); AT(pm_api, abi); AT(pm_api, size); AT(pm_api, open); AT(pm_api, info); AT(pm_api, chapter); AT(pm_api, pump);
  AT(pm_api, video); AT(pm_api, audio); AT(pm_api, text); AT(pm_api, seek); AT(pm_api, select); AT(pm_api, load);
  AT(pm_api, still); AT(pm_api, close);
  CODE(PM_ABI); CODE(PM_OK); CODE(PM_FULL); CODE(PM_AGAIN); CODE(PM_EOF); CODE(PM_ERR_ARG); CODE(PM_ERR_FORMAT);
  CODE(PM_ERR_STREAMS); CODE(PM_ERR_LIMIT); CODE(PM_ERR_MEMORY); CODE(PM_ERR_DECODE); CODE(PM_ERR_SPACE); CODE(PM_ERR_NONE);
  return 0;
}
