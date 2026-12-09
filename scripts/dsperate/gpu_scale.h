/* SPDX-License-Identifier: GPL-3.0-or-later
 * pocket-ui's 3D resolution for the dsperate-lr wrapper (scripts/dsperate/vk-nx.patch): the factor a start really gets.
 * `wanted` (1-4) is dsperate_gpu3d_scale (Options > Picture > Resolution). It holds only when the GPU raster came up
 * (`gpu_on`) and draws at that factor (`raster_scale2`, half units, Renderer3D::gpu_scale2: the OpenGL ES raster draws at 1x
 * whatever it is asked). Anything else is 1: the core then draws on the CPU at the DS's own size and says so, never a 1x
 * picture repeated as if it were 2x. Tested by tests/dsperate_gpu_scale.rs. */
#ifndef POCKETUI_DSPERATE_GPU_SCALE_H
#define POCKETUI_DSPERATE_GPU_SCALE_H
static inline unsigned dsperate_effective_scale(unsigned wanted, int gpu_on, unsigned raster_scale2) {
  if (wanted < 2 || wanted > 4 || !gpu_on) return 1;
  return raster_scale2 == 2 * wanted ? wanted : 1;
}
#endif
