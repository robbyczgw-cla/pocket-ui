# Android Vulkan hardware rendering and DS 3D upscaling

The built-in Android player supports both OpenGL ES (`RETRO_HW_CONTEXT_OPENGLES2` / `OPENGLES3` / `OPENGLES_VERSION`) and Vulkan (`RETRO_HW_CONTEXT_VULKAN`) on Android API 26 and newer, alongside DSperate's own runtime Vulkan 3D raster for Nintendo DS upscaling.

## Two Vulkan paths

1. **DSperate runtime GPU 3D raster (`dsperate_gpu3d_scale`)**
   - `android/cores.lock.json` pins the DSperate engine (`286f72107917b5842ee2e8d4da7ed80c0a4fec2b`, v4.4.1) with `scripts/dsperate/vk-nx.patch` and `scripts/dsperate/gpu_scale.h`, compiled against Android NDK 27 Vulkan headers.
   - `libdsperate_libretro.so` never links directly against `libvulkan.so`. It calls `dlopen("libvulkan.so")` at runtime and renders 3D at 2x, 3x or 4x, merging 3D with the DS 2D layers into a normal software frame.
   - When a device lacks Vulkan or only exposes a 1x OpenGL ES raster, DSperate logs the reason and falls back cleanly to 1x CPU rendering (`dsperate_effective_scale` in `scripts/dsperate/gpu_scale.h`).

2. **Frontend `RETRO_HW_CONTEXT_VULKAN` (`src/platform/android_vulkan.rs`)**
   - Dynamically loads `libvulkan.so` at runtime via `dlopen` (zero link-time dependency on `libvulkan.so`, `libandroid.so`, or `libmediandk.so`).
   - Probes for a real hardware Vulkan physical device with a graphics queue before advertising Vulkan support. Devices without Vulkan stay cleanly on OpenGL ES 3.
   - Implements the full libretro Vulkan negotiation contract:
     - `RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER`: returns `RETRO_HW_CONTEXT_VULKAN` when Vulkan is available and the loading core supports Vulkan (`ppsspp`, `swanstation`, `dolphin`, `azahar`, `citra`, `parallel_n64`, `beetle_psx_hw`, `kronos`). GLES-only core builds keep `RETRO_HW_CONTEXT_OPENGLES3` so cores without compiled Vulkan paths never fail to start.
     - `RETRO_ENVIRONMENT_SET_HW_RENDER`: accepts `RETRO_HW_CONTEXT_VULKAN` whenever Vulkan is available (for any core that asks), and returns `false` without Vulkan so the core falls back to OpenGL ES.
     - `RETRO_ENVIRONMENT_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT`: reports v2 support for Vulkan when available, and version `0` otherwise.
     - `RETRO_ENVIRONMENT_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE`: accepts v1 (5 fields) and v2 (7 fields) negotiation interfaces, supporting `get_application_info`, `create_instance`, `create_device`, `create_device2`, and `destroy_device`.
     - `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE`: exposes `retro_hw_render_interface_vulkan` (version 5) with thread-safe `lock_queue` / `unlock_queue`, double-buffered sync slots (`get_sync_index`, `get_sync_index_mask`, `wait_sync_index`), `set_image`, `set_command_buffers`, and `set_signal_semaphore`.

## Zero-copy GLES compositor bridge

All existing Android player shaders (`Clean`, `Smooth`, `Soft`, `Bloom`, `LCD grid`, `Scanlines`, `Old TV`), screen frames, dual-screen DS splits, and `Options > Picture` live previews run inside the Activity's OpenGL ES 3 compositor (`android/player/src/player_graphics.rs`). To keep every visual feature intact without duplicating shaders in Vulkan:

1. **Zero-copy `AHardwareBuffer` path (Android API 26+):**
   - When the running Vulkan device has both `VK_ANDROID_external_memory_android_hardware_buffer` and `VK_EXT_queue_family_foreign` enabled (not merely supported) and EGL supports `EGL_ANDROID_image_native_buffer`, `EGL_ANDROID_get_native_client_buffer`, and `EGL_KHR_image_base`, the player allocates a double-buffered `AHardwareBuffer` (`AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM`).
   - Each Vulkan frame is copied (`vkCmdCopyImage` for RGBA8) or hardware-blitted (`vkCmdBlitImage` for BGRA8 and other color formats) into the active `AHardwareBuffer` image on the core's Vulkan queue.
   - The Activity's EGL thread imports that `AHardwareBuffer` via `eglGetNativeClientBufferANDROID` -> `eglCreateImageKHR(EGL_NATIVE_BUFFER_ANDROID)` -> `glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, ...)` and feeds it straight into `GamePicture::Shared`.
   - After each copy the image is released to GLES (`VK_QUEUE_FAMILY_FOREIGN_EXT`, `GENERAL`). Each slot remembers that, and the next copy into the same slot acquires the image back from the foreign queue family before writing. A newly created image starts from undefined contents instead.
   - Per-slot GLES sync fences (`glFenceSync` / `glClientWaitSync`) ensure Vulkan never overwrites a slot while GLES is still sampling it.
   - Effects that need mipmaps (`Old TV` / `Bloom`) copy the EGLImage texture into a regular mipmap-capable GLES texture on demand.

2. **Automatic CPU staging fallback:**
   - If `AHardwareBuffer` or EGLImage interop is unavailable or fails at runtime, the bridge transparently copies each frame into a mapped `HOST_VISIBLE` Vulkan staging buffer (`vkCmdCopyImageToBuffer`) and hands it to the compositor through the standard CPU frame path.
   - A `TRANSFER_WRITE -> HOST_READ` buffer barrier follows the copy. The whole allocation stays mapped, so invalidating non-coherent memory covers every byte, and a frame whose invalidation fails is not shown.

## Sync slots, duped frames and lost devices

- A slot is freed (`vkResetFences`) only after its fence signalled. A slow GPU is waited out with the slot busy; `wait_sync_index` never returns a busy slot to the core.
- `VK_ERROR_DEVICE_LOST`, or a fence still pending after 4 seconds, ends the session: nothing more is recorded or submitted, and the player process ends like after a lost EGL context, so the launcher can reopen the last saved moment.
- A duped frame (`video_refresh` with `NULL`) submits the core's command buffers and signal semaphore exactly once, under the current slot's fence, without a copy.
- An image the core hands over from another queue family is acquired and released with the layout the core gave, and only when the core's semaphores order that transfer; otherwise the frame is skipped.

## Falling back to OpenGL ES

The availability probe only proves that a hardware Vulkan device exists. When the core's real Vulkan start fails afterwards (instance, device or bridge creation), that attempt is torn down completely and a fresh instance of the core starts exactly once more, with Vulkan switched off for the rest of the player process, so it negotiates OpenGL ES instead of not starting.

3. **Offscreen `VkSurfaceKHR` compatibility:**
   - When `VK_EXT_headless_surface` is supported, the instance creates a headless `VkSurfaceKHR`.
   - Otherwise, on Android, it creates a tiny 1x1 `AImageReader` surface (`libmediandk.so`) and passes its `ANativeWindow` to `vkCreateAndroidSurfaceKHR`, giving legacy libretro Vulkan wrappers (such as PPSSPP) a valid driver surface without touching the Activity's EGL window surface.

## Lifecycle and teardown

During session teardown (`CoreSession::drop`), `HwContext::destroy_callback` drains the Vulkan device (`vkDeviceWaitIdle`), calls the core's `context_destroy`, drains the device again, calls the negotiated `destroy_device` callback whenever the core made the instance (`create_instance`, v2) or the device (`create_device` / `create_device2`) while the core library and Vulkan instance are still alive (also when a start fails after the core made either), and clears the active interface pointer. `VulkanContext::drop` then releases GLES textures, EGLImages, `AHardwareBuffer` handles, staging buffers, command pool, `VkDevice`, `VkSurfaceKHR`, and `VkInstance` in reverse creation order.

## High-end Snapdragon resolution scaling (`src/render_scale.rs`)

`render_scale::android_class` maps modern high-end Qualcomm SoCs to `Class::Sm8550` (Adreno 740+ class):

- `SM8550` variants and board platform `kalama` (Snapdragon 8 Gen 2: AYN Odin 2 family, Retroid Pocket 6)
- `CQ7790S` / `CQ7790` (Retroid Pocket Duo)
- `SM8650` variants and board platform `pineapple` (Snapdragon 8 Gen 3)
- `SM8750` variants and board platform `sun` (Snapdragon 8 Elite)
- `SG8275P`, `QCS8550`, and `G3x Gen 2` variants (Snapdragon G3x Gen 2)

On `Class::Sm8550`, `Options > Picture > Resolution` offers `Original`, `2x`, `3x`, and `4x` (with `2x` default) for Nintendo DS (when running DSperate), PSP, N64, and Dreamcast, and `Original` / `2x` for PlayStation (`pcsx_rearmed`). On Android, the pause menu filters the DS Resolution row by core (`render_scale::here_for_core`), so melonDS DS never shows an inactive Resolution row.

## Debugging and QA switches

- `POCKET_ANDROID_VK=0` or Android property `debug.pocketui.vulkan=0`: disables the frontend Vulkan path and forces OpenGL ES 3 for A/B comparison.
- `debug.pocketui.soc=<model>`: overrides `ro.soc.model` for QA testing of `render_scale::android_class` (for example `adb shell setprop debug.pocketui.soc CQ7790S`).
