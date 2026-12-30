//! Vulkan hardware rendering (`RETRO_HW_CONTEXT_VULKAN`) for the Android player.
//!
//! Design:
//! - Zero link-time dependency on `libvulkan.so`, `libandroid.so`, or `libmediandk.so`: all entry
//!   points are resolved dynamically via `dlopen` / `vkGetInstanceProcAddr` / `eglGetProcAddress`.
//!   Devices without a hardware Vulkan driver cleanly stay on OpenGL ES 3.
//! - Supports libretro Vulkan hardware render interface v5 (`retro_hw_render_interface_vulkan`) and
//!   context negotiation interface v1 and v2 (`create_device`, `create_instance`, `create_device2`,
//!   `destroy_device`, `GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT`).
//! - Zero-copy bridge on Android API 26+: copies/blits the core's Vulkan image into a double-buffered
//!   `AHardwareBuffer` (`VK_ANDROID_external_memory_android_hardware_buffer`) imported as an
//!   `EGLImageKHR` -> `GL_TEXTURE_2D` (`EGL_ANDROID_image_native_buffer` + `glEGLImageTargetTexture2DOES`),
//!   so the existing GLES compositor, shaders, bezels, dual-screen split, and Picture preview work
//!   unchanged.
//! - Automatic CPU staging fallback (`vkCmdCopyImageToBuffer` -> `HOST_VISIBLE` buffer) whenever
//!   AHardwareBuffer or EGLImage interop is unavailable or fails at runtime.

use glow::HasContext;
#[cfg(target_os = "android")]
use std::ffi::c_int;
use std::{
    cell::Cell,
    ffi::{c_char, c_uint, c_void, CStr, CString},
    num::NonZeroU32,
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering},
        Mutex, OnceLock,
    },
};

use super::{Callback, Picture};
use crate::libretro::VulkanNote;
use crate::resume_gate::{CoreEnded, FirstContext};

// ---- libretro Vulkan ABI constants & structs (`libretro_vulkan.h`) ---------------------------------

pub const CONTEXT_VULKAN: c_uint = 6;
pub const HW_RENDER_INTERFACE_VULKAN: c_uint = 0;
pub const HW_RENDER_INTERFACE_VULKAN_VERSION: c_uint = 5;
pub const CONTEXT_NEGOTIATION_INTERFACE_VULKAN: c_uint = 0;
pub const CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION: c_uint = 2;

/// Maximum single edge accepted for a Vulkan frame copy (allows tall dual-screen stacks such as Azahar up to 4800px).
pub const MAX_FRAME_EDGE: u32 = 8192;
/// Maximum total pixels per Vulkan frame copy (`4096 * 4096 = 16_777_216` pixels = 64 MiB RGBA per slot, 128 MiB
/// across two slots). Accepts `800x4800`, `4000x4096`, and `4096x4096`, while rejecting `8192x8192` (512 MiB).
pub const MAX_FRAME_PIXELS: u64 = 4096 * 4096;

/// Returns true iff `(width, height)` stays within both the per-edge limit (`1..=8192`) and the total pixel budget.
pub fn frame_within_budget(width: u32, height: u32) -> bool {
    (1..=MAX_FRAME_EDGE).contains(&width)
        && (1..=MAX_FRAME_EDGE).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_FRAME_PIXELS
}

const SYNC_SLOTS: usize = 2;
const SYNC_INDEX_MASK: u32 = (1 << SYNC_SLOTS) - 1;
const FENCE_TIMEOUT_NS: u64 = 250_000_000;
/// A slot fence still unsignalled after this long means the GPU hangs: the session ends as if the device were lost.
/// Until then a busy slot is never reset, recorded into, or handed back to the core.
const SLOT_HANG_LIMIT_NS: u64 = 4_000_000_000;
const VK_WHOLE_SIZE: VkDeviceSize = !0u64;

// ---- Minimal Vulkan 1.1 + Android FFI types (ABI sizes verified against Android NDK 27) ------------

pub type VkInstance = *mut c_void;
pub type VkPhysicalDevice = *mut c_void;
pub type VkDevice = *mut c_void;
pub type VkQueue = *mut c_void;
pub type VkCommandBuffer = *mut c_void;
pub type VkSurfaceKHR = u64;
pub type VkImage = u64;
pub type VkImageView = u64;
pub type VkDeviceMemory = u64;
pub type VkBuffer = u64;
pub type VkCommandPool = u64;
pub type VkFence = u64;
pub type VkSemaphore = u64;
pub type VkResult = i32;
pub type VkBool32 = u32;
pub type VkFlags = u32;
pub type VkDeviceSize = u64;
pub type VkFormat = i32;
pub type VkImageLayout = i32;

const VK_NULL_HANDLE: u64 = 0;
const VK_SUCCESS: VkResult = 0;
const VK_TIMEOUT: VkResult = 2;
const VK_ERROR_DEVICE_LOST: VkResult = -4;
const VK_FALSE: VkBool32 = 0;
const VK_TRUE: VkBool32 = 1;
const VK_QUEUE_FAMILY_IGNORED: u32 = !0u32;
const VK_QUEUE_FAMILY_FOREIGN_EXT: u32 = !2u32;
const VK_API_VERSION_1_0: u32 = 1 << 22;
const VK_API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);

const VK_STRUCTURE_TYPE_APPLICATION_INFO: i32 = 0;
const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: i32 = 1;
const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: i32 = 2;
const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: i32 = 3;
const VK_STRUCTURE_TYPE_SUBMIT_INFO: i32 = 4;
const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: i32 = 5;
const VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE: i32 = 6;
const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: i32 = 8;
const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: i32 = 12;
const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: i32 = 14;
const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: i32 = 39;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: i32 = 40;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: i32 = 42;
const VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER: i32 = 44;
const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER: i32 = 45;
#[cfg(target_os = "android")]
const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO: i32 = 1_000_072_001;
#[cfg(target_os = "android")]
const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: i32 = 1_000_127_001;
const VK_STRUCTURE_TYPE_HEADLESS_SURFACE_CREATE_INFO_EXT: i32 = 1_000_256_000;
#[cfg(target_os = "android")]
const VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR: i32 = 1_000_008_000;
#[cfg(target_os = "android")]
const VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID: i32 = 1_000_129_001;
#[cfg(target_os = "android")]
const VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID: i32 = 1_000_129_003;
#[cfg(target_os = "android")]
const VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID: VkFlags = 0x0000_0400;

const VK_FORMAT_R5G6B5_UNORM_PACK16: VkFormat = 4;
const VK_FORMAT_R8G8B8A8_UNORM: VkFormat = 37;
const VK_FORMAT_R8G8B8A8_SRGB: VkFormat = 43;
const VK_FORMAT_B8G8R8A8_UNORM: VkFormat = 44;
const VK_FORMAT_B8G8R8A8_SRGB: VkFormat = 50;

const VK_IMAGE_LAYOUT_UNDEFINED: VkImageLayout = 0;
const VK_IMAGE_LAYOUT_GENERAL: VkImageLayout = 1;
const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: VkImageLayout = 6;
const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: VkImageLayout = 7;

const VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: u32 = 1;
const VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: u32 = 2;
const VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: u32 = 3;
const VK_PHYSICAL_DEVICE_TYPE_CPU: u32 = 4;

const VK_QUEUE_GRAPHICS_BIT: VkFlags = 0x0000_0001;
const VK_QUEUE_COMPUTE_BIT: VkFlags = 0x0000_0002;

const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: VkFlags = 0x0000_0002;
const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: VkFlags = 0x0000_0004;
const VK_MEMORY_PROPERTY_HOST_CACHED_BIT: VkFlags = 0x0000_0008;

const VK_IMAGE_TYPE_2D: i32 = 1;
const VK_IMAGE_TILING_OPTIMAL: i32 = 0;
const VK_SHARING_MODE_EXCLUSIVE: i32 = 0;
const VK_SAMPLE_COUNT_1_BIT: VkFlags = 1;
const VK_IMAGE_ASPECT_COLOR_BIT: VkFlags = 1;
const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
const VK_IMAGE_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
#[cfg(target_os = "android")]
const VK_IMAGE_USAGE_SAMPLED_BIT: VkFlags = 0x0000_0004;
#[cfg(target_os = "android")]
const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: VkFlags = 0x0000_0010;
const VK_BUFFER_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;

const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: VkFlags = 0x0000_0002;
const VK_COMMAND_BUFFER_LEVEL_PRIMARY: i32 = 0;
const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: VkFlags = 0x0000_0001;
const VK_FENCE_CREATE_SIGNALED_BIT: VkFlags = 0x0000_0001;
const VK_FILTER_NEAREST: i32 = 0;

const VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT: VkFlags = 0x0000_0001;
const VK_PIPELINE_STAGE_TRANSFER_BIT: VkFlags = 0x0000_1000;
const VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT: VkFlags = 0x0000_2000;
const VK_PIPELINE_STAGE_HOST_BIT: VkFlags = 0x0000_4000;
const VK_PIPELINE_STAGE_ALL_COMMANDS_BIT: VkFlags = 0x0001_0000;

const VK_ACCESS_TRANSFER_READ_BIT: VkFlags = 0x0000_0800;
const VK_ACCESS_TRANSFER_WRITE_BIT: VkFlags = 0x0000_1000;
const VK_ACCESS_HOST_READ_BIT: VkFlags = 0x0000_2000;
const VK_ACCESS_MEMORY_READ_BIT: VkFlags = 0x0000_8000;
const VK_ACCESS_MEMORY_WRITE_BIT: VkFlags = 0x0001_0000;

#[cfg(target_os = "android")]
const AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM: u32 = 1;
#[cfg(target_os = "android")]
const AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE: u64 = 1 << 8;
#[cfg(target_os = "android")]
const AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER: u64 = 1 << 9;
#[cfg(target_os = "android")]
const AIMAGE_FORMAT_RGBA_8888: i32 = 0x1;

#[cfg(target_os = "android")]
const EGL_NATIVE_BUFFER_ANDROID: u32 = 0x3140;
#[cfg(target_os = "android")]
const EGL_IMAGE_PRESERVED_KHR: i32 = 0x30d2;
#[cfg(target_os = "android")]
const EGL_EXTENSIONS: i32 = 0x3055;
#[cfg(target_os = "android")]
const EGL_NONE: i32 = 0x3038;
#[cfg(target_os = "android")]
const EGL_TRUE: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkApplicationInfo {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub p_application_name: *const c_char,
    pub application_version: u32,
    pub p_engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkInstanceCreateInfo {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_application_info: *const VkApplicationInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceFeatures {
    pub features: [VkBool32; 55],
}

impl Default for VkPhysicalDeviceFeatures {
    fn default() -> Self {
        Self { features: [VK_FALSE; 55] }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkPhysicalDeviceProperties {
    api_version: u32,
    driver_version: u32,
    vendor_id: u32,
    device_id: u32,
    device_type: u32,
    device_name: [c_char; 256],
    pipeline_cache_uuid: [u8; 16],
    limits: [u64; 63],
    sparse_properties: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkMemoryType {
    property_flags: VkFlags,
    heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkMemoryHeap {
    size: VkDeviceSize,
    flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkPhysicalDeviceMemoryProperties {
    memory_type_count: u32,
    memory_types: [VkMemoryType; 32],
    memory_heap_count: u32,
    memory_heaps: [VkMemoryHeap; 16],
}

impl Default for VkPhysicalDeviceMemoryProperties {
    fn default() -> Self {
        Self {
            memory_type_count: 0,
            memory_types: [VkMemoryType::default(); 32],
            memory_heap_count: 0,
            memory_heaps: [VkMemoryHeap::default(); 16],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkExtent3D {
    width: u32,
    height: u32,
    depth: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkOffset3D {
    x: i32,
    y: i32,
    z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkQueueFamilyProperties {
    queue_flags: VkFlags,
    queue_count: u32,
    timestamp_valid_bits: u32,
    min_image_transfer_granularity: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkExtensionProperties {
    extension_name: [c_char; 256],
    spec_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceQueueCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    queue_family_index: u32,
    queue_count: u32,
    p_queue_priorities: *const f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceCreateInfo {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_create_info_count: u32,
    pub p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
    pub p_enabled_features: *const VkPhysicalDeviceFeatures,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkSubmitInfo {
    s_type: i32,
    p_next: *const c_void,
    wait_semaphore_count: u32,
    p_wait_semaphores: *const VkSemaphore,
    p_wait_dst_stage_mask: *const VkFlags,
    command_buffer_count: u32,
    p_command_buffers: *const VkCommandBuffer,
    signal_semaphore_count: u32,
    p_signal_semaphores: *const VkSemaphore,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkComponentMapping {
    pub r: i32,
    pub g: i32,
    pub b: i32,
    pub a: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresourceRange {
    pub aspect_mask: VkFlags,
    pub base_mip_level: u32,
    pub level_count: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkImageSubresourceLayers {
    aspect_mask: VkFlags,
    mip_level: u32,
    base_array_layer: u32,
    layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageViewCreateInfo {
    pub s_type: i32,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image: VkImage,
    pub view_type: i32,
    pub format: VkFormat,
    pub components: VkComponentMapping,
    pub subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkImageCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    image_type: i32,
    format: VkFormat,
    extent: VkExtent3D,
    mip_levels: u32,
    array_layers: u32,
    samples: VkFlags,
    tiling: i32,
    usage: VkFlags,
    sharing_mode: i32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
    initial_layout: VkImageLayout,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkMemoryRequirements {
    size: VkDeviceSize,
    alignment: VkDeviceSize,
    memory_type_bits: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryAllocateInfo {
    s_type: i32,
    p_next: *const c_void,
    allocation_size: VkDeviceSize,
    memory_type_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMappedMemoryRange {
    s_type: i32,
    p_next: *const c_void,
    memory: VkDeviceMemory,
    offset: VkDeviceSize,
    size: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkBufferCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    size: VkDeviceSize,
    usage: VkFlags,
    sharing_mode: i32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkCommandPoolCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    queue_family_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkCommandBufferAllocateInfo {
    s_type: i32,
    p_next: *const c_void,
    command_pool: VkCommandPool,
    level: i32,
    command_buffer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkCommandBufferBeginInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    p_inheritance_info: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkFenceCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkImageMemoryBarrier {
    s_type: i32,
    p_next: *const c_void,
    src_access_mask: VkFlags,
    dst_access_mask: VkFlags,
    old_layout: VkImageLayout,
    new_layout: VkImageLayout,
    src_queue_family_index: u32,
    dst_queue_family_index: u32,
    image: VkImage,
    subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkBufferMemoryBarrier {
    s_type: i32,
    p_next: *const c_void,
    src_access_mask: VkFlags,
    dst_access_mask: VkFlags,
    src_queue_family_index: u32,
    dst_queue_family_index: u32,
    buffer: VkBuffer,
    offset: VkDeviceSize,
    size: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkImageCopy {
    src_subresource: VkImageSubresourceLayers,
    src_offset: VkOffset3D,
    dst_subresource: VkImageSubresourceLayers,
    dst_offset: VkOffset3D,
    extent: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkImageBlit {
    src_subresource: VkImageSubresourceLayers,
    src_offsets: [VkOffset3D; 2],
    dst_subresource: VkImageSubresourceLayers,
    dst_offsets: [VkOffset3D; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkBufferImageCopy {
    buffer_offset: VkDeviceSize,
    buffer_row_length: u32,
    buffer_image_height: u32,
    image_subresource: VkImageSubresourceLayers,
    image_offset: VkOffset3D,
    image_extent: VkExtent3D,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct VkExternalMemoryImageCreateInfo {
    s_type: i32,
    p_next: *const c_void,
    handle_types: VkFlags,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryDedicatedAllocateInfo {
    s_type: i32,
    p_next: *const c_void,
    image: VkImage,
    buffer: VkBuffer,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkHeadlessSurfaceCreateInfoEXT {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct VkAndroidSurfaceCreateInfoKHR {
    s_type: i32,
    p_next: *const c_void,
    flags: VkFlags,
    window: *mut c_void,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct VkAndroidHardwareBufferPropertiesANDROID {
    s_type: i32,
    p_next: *mut c_void,
    allocation_size: VkDeviceSize,
    memory_type_bits: u32,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct VkImportAndroidHardwareBufferInfoANDROID {
    s_type: i32,
    p_next: *const c_void,
    buffer: *mut c_void,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AHardwareBufferDesc {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    stride: u32,
    rfu0: u32,
    rfu1: u64,
}

// Compile-time ABI checks against Android NDK 27 aarch64-linux-android26 headers.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::size_of;
    assert!(size_of::<VkApplicationInfo>() == 48);
    assert!(size_of::<VkInstanceCreateInfo>() == 64);
    assert!(size_of::<VkPhysicalDeviceFeatures>() == 220);
    assert!(size_of::<VkPhysicalDeviceProperties>() == 824);
    assert!(size_of::<VkPhysicalDeviceMemoryProperties>() == 520);
    assert!(size_of::<VkQueueFamilyProperties>() == 24);
    assert!(size_of::<VkExtensionProperties>() == 260);
    assert!(size_of::<VkDeviceQueueCreateInfo>() == 40);
    assert!(size_of::<VkDeviceCreateInfo>() == 72);
    assert!(size_of::<VkSubmitInfo>() == 72);
    assert!(size_of::<VkImageCreateInfo>() == 88);
    assert!(size_of::<VkImageViewCreateInfo>() == 80);
    assert!(size_of::<VkMemoryRequirements>() == 24);
    assert!(size_of::<VkMemoryAllocateInfo>() == 32);
    assert!(size_of::<VkMappedMemoryRange>() == 40);
    assert!(size_of::<VkBufferCreateInfo>() == 56);
    assert!(size_of::<VkCommandPoolCreateInfo>() == 24);
    assert!(size_of::<VkCommandBufferAllocateInfo>() == 32);
    assert!(size_of::<VkCommandBufferBeginInfo>() == 32);
    assert!(size_of::<VkFenceCreateInfo>() == 24);
    assert!(size_of::<VkImageMemoryBarrier>() == 72);
    assert!(size_of::<VkBufferMemoryBarrier>() == 56);
    assert!(size_of::<VkImageCopy>() == 68);
    assert!(size_of::<VkImageBlit>() == 80);
    assert!(size_of::<VkBufferImageCopy>() == 56);
    assert!(size_of::<VkExternalMemoryImageCreateInfo>() == 24);
    assert!(size_of::<VkMemoryDedicatedAllocateInfo>() == 32);
    assert!(size_of::<VkAndroidHardwareBufferPropertiesANDROID>() == 32);
    assert!(size_of::<VkImportAndroidHardwareBufferInfoANDROID>() == 24);
    assert!(size_of::<VkAndroidSurfaceCreateInfoKHR>() == 32);
    assert!(size_of::<VkHeadlessSurfaceCreateInfoEXT>() == 24);
    assert!(size_of::<AHardwareBufferDesc>() == 40);
};

// ---- libretro_vulkan.h interface structs -----------------------------------------------------------

pub type PfnVkVoidFunction = Option<unsafe extern "C" fn()>;
pub type PfnVkGetInstanceProcAddr = unsafe extern "C" fn(VkInstance, *const c_char) -> PfnVkVoidFunction;
pub type PfnVkGetDeviceProcAddr = unsafe extern "C" fn(VkDevice, *const c_char) -> PfnVkVoidFunction;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroVulkanImage {
    pub image_view: VkImageView,
    pub image_layout: VkImageLayout,
    pub create_info: VkImageViewCreateInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RetroVulkanContext {
    pub gpu: VkPhysicalDevice,
    pub device: VkDevice,
    pub queue: VkQueue,
    pub queue_family_index: u32,
    pub presentation_queue: VkQueue,
    pub presentation_queue_family_index: u32,
}

pub type RetroVulkanGetApplicationInfoFn = unsafe extern "C" fn() -> *const VkApplicationInfo;
pub type RetroVulkanCreateDeviceFn = unsafe extern "C" fn(
    context: *mut RetroVulkanContext,
    instance: VkInstance,
    gpu: VkPhysicalDevice,
    surface: VkSurfaceKHR,
    get_instance_proc_addr: PfnVkGetInstanceProcAddr,
    required_device_extensions: *const *const c_char,
    num_required_device_extensions: c_uint,
    required_device_layers: *const *const c_char,
    num_required_device_layers: c_uint,
    required_features: *const VkPhysicalDeviceFeatures,
) -> bool;
pub type RetroVulkanDestroyDeviceFn = unsafe extern "C" fn();
pub type RetroVulkanCreateInstanceWrapperFn = unsafe extern "C" fn(*mut c_void, *const VkInstanceCreateInfo) -> VkInstance;
pub type RetroVulkanCreateInstanceFn = unsafe extern "C" fn(
    get_instance_proc_addr: PfnVkGetInstanceProcAddr,
    app: *const VkApplicationInfo,
    create_instance_wrapper: RetroVulkanCreateInstanceWrapperFn,
    opaque: *mut c_void,
) -> VkInstance;
pub type RetroVulkanCreateDeviceWrapperFn = unsafe extern "C" fn(VkPhysicalDevice, *mut c_void, *const VkDeviceCreateInfo) -> VkDevice;
pub type RetroVulkanCreateDevice2Fn = unsafe extern "C" fn(
    context: *mut RetroVulkanContext,
    instance: VkInstance,
    gpu: VkPhysicalDevice,
    surface: VkSurfaceKHR,
    get_instance_proc_addr: PfnVkGetInstanceProcAddr,
    create_device_wrapper: RetroVulkanCreateDeviceWrapperFn,
    opaque: *mut c_void,
) -> bool;

/// Prefix shared by every `retro_hw_render_context_negotiation_interface` (query and set).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NegotiationHeader {
    pub interface_type: c_uint,
    pub interface_version: c_uint,
}

/// v1 layout (5 fields). Never read past this when `interface_version == 1`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NegotiationV1 {
    pub interface_type: c_uint,
    pub interface_version: c_uint,
    pub get_application_info: Option<RetroVulkanGetApplicationInfoFn>,
    pub create_device: Option<RetroVulkanCreateDeviceFn>,
    pub destroy_device: Option<RetroVulkanDestroyDeviceFn>,
}

/// v2 layout (7 fields).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NegotiationV2 {
    pub v1: NegotiationV1,
    pub create_instance: Option<RetroVulkanCreateInstanceFn>,
    pub create_device2: Option<RetroVulkanCreateDevice2Fn>,
}

/// Stored copy of the core's context negotiation callbacks.
#[derive(Clone, Copy, Default)]
pub struct Negotiation {
    #[allow(dead_code)]
    pub version: c_uint,
    pub get_application_info: Option<RetroVulkanGetApplicationInfoFn>,
    pub create_device: Option<RetroVulkanCreateDeviceFn>,
    pub destroy_device: Option<RetroVulkanDestroyDeviceFn>,
    pub create_instance: Option<RetroVulkanCreateInstanceFn>,
    pub create_device2: Option<RetroVulkanCreateDevice2Fn>,
}

/// `struct retro_hw_render_interface_vulkan` (version 5).
#[repr(C)]
pub struct RetroHwRenderInterfaceVulkan {
    pub interface_type: c_uint,
    pub interface_version: c_uint,
    pub handle: *mut c_void,
    pub instance: VkInstance,
    pub gpu: VkPhysicalDevice,
    pub device: VkDevice,
    pub get_device_proc_addr: PfnVkGetDeviceProcAddr,
    pub get_instance_proc_addr: PfnVkGetInstanceProcAddr,
    pub queue: VkQueue,
    pub queue_index: c_uint,
    pub set_image: unsafe extern "C" fn(*mut c_void, *const RetroVulkanImage, u32, *const VkSemaphore, u32),
    pub get_sync_index: unsafe extern "C" fn(*mut c_void) -> u32,
    pub get_sync_index_mask: unsafe extern "C" fn(*mut c_void) -> u32,
    pub set_command_buffers: unsafe extern "C" fn(*mut c_void, u32, *const VkCommandBuffer),
    pub wait_sync_index: unsafe extern "C" fn(*mut c_void),
    pub lock_queue: unsafe extern "C" fn(*mut c_void),
    pub unlock_queue: unsafe extern "C" fn(*mut c_void),
    pub set_signal_semaphore: unsafe extern "C" fn(*mut c_void, VkSemaphore),
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::size_of;
    assert!(size_of::<RetroVulkanImage>() == 96);
    assert!(size_of::<RetroVulkanContext>() == 48);
    assert!(size_of::<RetroHwRenderInterfaceVulkan>() == 136);
};

// ---- Negotiation policy & availability probe (pure functions for host tests + runtime) -------------

/// Cores that are built with Vulkan support and benefit from preferring `RETRO_HW_CONTEXT_VULKAN`
/// when `libvulkan.so` is present on the device.
///
/// GLES-only builds (such as `yabasanshiro`, GLideN64-only `mupen64plus_next`, or a `USE_VULKAN=OFF`
/// `flycast`) keep `RETRO_HW_CONTEXT_OPENGLES3` as preferred so cores whose Vulkan entry point is
/// compiled out never fail `retro_load_game`. Any core that explicitly calls
/// `SET_HW_RENDER(RETRO_HW_CONTEXT_VULKAN)` is still accepted whenever Vulkan is available.
pub fn core_supports_vulkan(core_id: &str) -> bool {
    matches!(
        core_id,
        "ppsspp" | "swanstation" | "dolphin" | "azahar" | "citra" | "parallel_n64" | "beetle_psx_hw" | "kronos"
    )
}

/// Decides what `RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER` returns.
/// Returns `RETRO_HW_CONTEXT_VULKAN` (6) when Vulkan is available on the device and the loaded core
/// supports Vulkan (or an explicit QA override asks for Vulkan); otherwise `RETRO_HW_CONTEXT_OPENGLES3` (4).
pub fn preferred_hw_render(vulkan_available: bool, core_id: &str, force_gles: bool) -> c_uint {
    if vulkan_available && !force_gles && core_supports_vulkan(core_id) {
        CONTEXT_VULKAN
    } else {
        4 // RETRO_HW_CONTEXT_OPENGLES3
    }
}

/// Validates a `SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE` struct and copies its callbacks
/// strictly according to `interface_version` (never reading v2 fields from a v1 struct).
///
/// # Safety
/// `data` must point to a valid `NegotiationV1` (or `NegotiationV2` when `interface_version >= 2`).
pub unsafe fn parse_negotiation(data: *const c_void, vulkan_available: bool) -> Option<Negotiation> {
    if data.is_null() || !vulkan_available {
        return None;
    }
    let head = &*data.cast::<NegotiationHeader>();
    if head.interface_type != CONTEXT_NEGOTIATION_INTERFACE_VULKAN || head.interface_version == 0 {
        return None;
    }
    let v1 = &*data.cast::<NegotiationV1>();
    if head.interface_version >= 2 {
        let v2 = &*data.cast::<NegotiationV2>();
        Some(Negotiation {
            version: head.interface_version,
            get_application_info: v2.v1.get_application_info,
            create_device: v2.v1.create_device,
            destroy_device: v2.v1.destroy_device,
            create_instance: v2.create_instance,
            create_device2: v2.create_device2,
        })
    } else {
        Some(Negotiation {
            version: head.interface_version,
            get_application_info: v1.get_application_info,
            create_device: v1.create_device,
            destroy_device: v1.destroy_device,
            create_instance: None,
            create_device2: None,
        })
    }
}

/// Answers `RETRO_ENVIRONMENT_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT` (`73 | 0x10000`).
///
/// # Safety
/// `data` must point to a valid `NegotiationHeader`.
pub unsafe fn query_negotiation_support(data: *mut c_void, vulkan_available: bool) -> bool {
    if data.is_null() {
        return false;
    }
    let head = &mut *data.cast::<NegotiationHeader>();
    head.interface_version = if head.interface_type == CONTEXT_NEGOTIATION_INTERFACE_VULKAN && vulkan_available {
        CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION
    } else {
        0
    };
    true
}

/// Optional test/QA override for Vulkan availability: 0 = real probe, 1 = force unavailable, 2 = force available.
static AVAILABILITY_OVERRIDE: AtomicU8 = AtomicU8::new(0);
/// Set once the probe was green but an unnamed core's Vulkan renderer could not be built.
static START_FAILED: AtomicBool = AtomicBool::new(false);
/// Per-core Vulkan failure memory: if one core fails Vulkan in `:player`, only that core retries and stays on
/// OpenGL ES instead of poisoning unrelated cores launched later in the same `:player` process.
static FAILED_CORES: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

fn failed_cores() -> &'static Mutex<std::collections::HashSet<String>> {
    FAILED_CORES.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Makes every later negotiation in this process answer as a device without Vulkan (used when no core id is known).
pub fn disable_after_failed_start() {
    START_FAILED.store(true, Ordering::SeqCst);
}

/// Disables Vulkan for `core_id` after its Vulkan start failed, without disabling Vulkan for other cores in `:player`.
pub fn disable_after_failed_start_for(core_id: &str) {
    if core_id.is_empty() {
        disable_after_failed_start();
    } else {
        failed_cores().lock().unwrap_or_else(|e| e.into_inner()).insert(core_id.to_string());
    }
}

/// The start under way (`starting`), with what an earlier one left for it.
struct StartNote {
    file: PathBuf,
    core_id: String,
    /// The core's file as it is now: another one may do better.
    core_file: String,
    game: String,
    /// An earlier start noted that this core, or this game in it, doesn't start on Vulkan here.
    denied: bool,
}

static STARTING: Mutex<Option<StartNote>> = Mutex::new(None);

/// The notes on the card: the app that wrote them, and for each core the file they are about.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Notes {
    app: String,
    #[serde(default)]
    cores: std::collections::BTreeMap<String, CoreNotes>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct CoreNotes {
    file: String,
    /// The core itself doesn't start on Vulkan here.
    #[serde(default)]
    all: bool,
    #[serde(default)]
    games: std::collections::BTreeSet<String>,
}

impl Notes {
    /// What this version of the app noted in `file`; an unreadable file and another version's say nothing.
    fn read(file: &Path) -> Notes {
        let app = app_version();
        std::fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Notes>(&b).ok())
            .filter(|n| n.app == app)
            .unwrap_or_else(|| Notes { app, cores: Default::default() })
    }
}

fn app_version() -> String {
    #[cfg(test)]
    if let Some(v) = TEST_APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return v;
    }
    option_env!("POCKETUI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).to_string()
}

#[cfg(test)]
static TEST_APP: Mutex<Option<String>> = Mutex::new(None);

/// Another version of the app (None: this one), in a process that has just started.
#[cfg(test)]
pub fn new_process_for_test(app: Option<&str>) {
    *TEST_APP.lock().unwrap_or_else(|e| e.into_inner()) = app.map(str::to_string);
    *STARTING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    clear_failed_start_for_test();
}

/// Before a core loads: whether an earlier start of it, or of `game` in it, failed on Vulkan in a way that ended its process
/// (`note_start`). It gets OpenGL ES then. The note is about this file of the core and this version of the app only.
pub fn starting(file: &Path, core: &Path, core_id: &str, game: &str) {
    let core_file = std::fs::metadata(core).map_or_else(
        |_| String::new(),
        |m| {
            let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            format!("{}-{at}", m.len())
        },
    );
    let denied = Notes::read(file).cores.get(core_id).is_some_and(|c| c.file == core_file && (c.all || c.games.contains(game)));
    if denied {
        eprintln!("Vulkan failed for core={core_id} at an earlier start; it gets OpenGL ES");
    }
    *STARTING.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(StartNote { file: file.into(), core_id: core_id.into(), core_file, game: game.into(), denied });
}

/// The start under way failed and its process ends: what the next one does about Vulkan. On the card when this returns. True
/// when the next start goes another way.
pub fn note_start(note: VulkanNote) -> bool {
    let mut starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = starting.as_mut().filter(|_| note != VulkanNote::None) else { return false };
    let mut notes = Notes::read(&s.file);
    let core = notes.cores.entry(s.core_id.clone()).or_default();
    if core.file != s.core_file {
        *core = CoreNotes { file: s.core_file.clone(), ..Default::default() };
    }
    match note {
        VulkanNote::ThisCore => core.all = true,
        VulkanNote::ThisGame => drop(core.games.insert(s.game.clone())),
        VulkanNote::None => {}
    }
    s.denied = true;
    let written = serde_json::to_vec(&notes).map_err(std::io::Error::other).and_then(|b| crate::fsutil::write_atomic(&s.file, &b));
    if let Err(e) = &written {
        eprintln!("the note about Vulkan wasn't written: {e}");
    }
    written.is_ok()
}

/// Returns whether Vulkan is available for `core_id` (respecting per-core failure isolation, and what an earlier start of the
/// core or its game noted, `starting`).
pub fn available_for(core_id: &str) -> bool {
    if STARTING.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.denied && s.core_id == core_id) {
        return false;
    }
    if !core_id.is_empty() && failed_cores().lock().unwrap_or_else(|e| e.into_inner()).contains(core_id) {
        return false;
    }
    available()
}

#[cfg(test)]
pub fn clear_failed_start_for_test() {
    START_FAILED.store(false, Ordering::SeqCst);
    failed_cores().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
pub fn set_availability_override_for_test(mode: Option<bool>) {
    AVAILABILITY_OVERRIDE.store(
        match mode {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::SeqCst,
    );
}

/// Returns whether a QA kill-switch disabled Vulkan (`debug.pocketui.vulkan=0` on Android, or `POCKET_ANDROID_VK=0`).
pub fn vulkan_disabled_by_config() -> bool {
    #[cfg(target_os = "android")]
    if crate::render_scale::android_property("debug.pocketui.vulkan") == "0" {
        return true;
    }
    std::env::var("POCKET_ANDROID_VK").is_ok_and(|v| v == "0")
}

/// Dynamic probe for a usable Vulkan loader + hardware graphics device (`dlopen("libvulkan.so")`).
/// Cached once per process; returns `false` cleanly on devices without Vulkan or with only a CPU ICD.
/// After a real Vulkan start failed in this process (`disable_after_failed_start`), cores get OpenGL ES.
pub fn available() -> bool {
    if START_FAILED.load(Ordering::SeqCst) {
        return false;
    }
    match AVAILABILITY_OVERRIDE.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    if vulkan_disabled_by_config() {
        return false;
    }
    static PROBED: OnceLock<bool> = OnceLock::new();
    *PROBED.get_or_init(probe_hardware_vulkan)
}

fn load_vulkan_library() -> Option<(libloading::Library, PfnVkGetInstanceProcAddr)> {
    unsafe {
        let lib = libloading::Library::new("libvulkan.so")
            .or_else(|_| libloading::Library::new("libvulkan.so.1"))
            .ok()?;
        let sym: libloading::Symbol<PfnVkGetInstanceProcAddr> = lib.get(b"vkGetInstanceProcAddr\0").ok()?;
        let gipa = *sym;
        Some((lib, gipa))
    }
}

unsafe fn proc_instance<T: Copy>(gipa: PfnVkGetInstanceProcAddr, inst: VkInstance, name: &'static CStr) -> Option<T> {
    let f = gipa(inst, name.as_ptr())?;
    Some(std::mem::transmute_copy(&f))
}

unsafe fn proc_device<T: Copy>(gdpa: PfnVkGetDeviceProcAddr, dev: VkDevice, name: &'static CStr) -> Option<T> {
    let f = gdpa(dev, name.as_ptr())?;
    Some(std::mem::transmute_copy(&f))
}

fn probe_hardware_vulkan() -> bool {
    unsafe {
        let Some((_lib, gipa)) = load_vulkan_library() else {
            return false;
        };
        let Some(create_instance): Option<
            unsafe extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut VkInstance) -> VkResult,
        > = proc_instance(gipa, ptr::null_mut(), c"vkCreateInstance")
        else {
            return false;
        };
        let app = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: c"pocket-ui".as_ptr(),
            application_version: 1,
            p_engine_name: c"pocket-core".as_ptr(),
            engine_version: 1,
            api_version: VK_API_VERSION_1_0,
        };
        let ci = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
        };
        let mut inst: VkInstance = ptr::null_mut();
        if create_instance(&ci, ptr::null(), &mut inst) != VK_SUCCESS || inst.is_null() {
            return false;
        }
        let destroy_instance: Option<unsafe extern "C" fn(VkInstance, *const c_void)> =
            proc_instance(gipa, inst, c"vkDestroyInstance");
        let ok = (|| -> bool {
            let enum_phys: unsafe extern "C" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult =
                match proc_instance(gipa, inst, c"vkEnumeratePhysicalDevices") {
                    Some(f) => f,
                    None => return false,
                };
            let get_props: unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties) =
                match proc_instance(gipa, inst, c"vkGetPhysicalDeviceProperties") {
                    Some(f) => f,
                    None => return false,
                };
            let get_queues: unsafe extern "C" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties) =
                match proc_instance(gipa, inst, c"vkGetPhysicalDeviceQueueFamilyProperties") {
                    Some(f) => f,
                    None => return false,
                };
            let mut count = 0u32;
            if enum_phys(inst, &mut count, ptr::null_mut()) != VK_SUCCESS || count == 0 {
                return false;
            }
            let mut gpus = vec![ptr::null_mut(); count as usize];
            if enum_phys(inst, &mut count, gpus.as_mut_ptr()) != VK_SUCCESS {
                return false;
            }
            for &gpu in &gpus[..count as usize] {
                let mut props: VkPhysicalDeviceProperties = std::mem::zeroed();
                get_props(gpu, &mut props);
                if props.device_type == VK_PHYSICAL_DEVICE_TYPE_CPU {
                    continue;
                }
                let mut qcount = 0u32;
                get_queues(gpu, &mut qcount, ptr::null_mut());
                if qcount == 0 {
                    continue;
                }
                let mut qprops = vec![VkQueueFamilyProperties::default(); qcount as usize];
                get_queues(gpu, &mut qcount, qprops.as_mut_ptr());
                if qprops[..qcount as usize]
                    .iter()
                    .any(|q| q.queue_count > 0 && (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0)
                {
                    return true;
                }
            }
            false
        })();
        if let Some(destroy) = destroy_instance {
            destroy(inst, ptr::null());
        }
        ok
    }
}

// ---- Global active Vulkan interface (answered in `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE`) ------

static ACTIVE_INTERFACE: AtomicPtr<RetroHwRenderInterfaceVulkan> = AtomicPtr::new(ptr::null_mut());
static ACTIVE_SHARED: AtomicPtr<SharedVulkan> = AtomicPtr::new(ptr::null_mut());

/// Answers `RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE` (`41 | 0x10000`).
///
/// # Safety
/// `data` must point to a `*const RetroHwRenderInterfaceVulkan` slot owned by the core.
pub unsafe fn get_hw_render_interface(data: *mut c_void) -> bool {
    if data.is_null() {
        return false;
    }
    let iface = ACTIVE_INTERFACE.load(Ordering::Acquire);
    if iface.is_null() {
        return false;
    }
    *data.cast::<*const RetroHwRenderInterfaceVulkan>() = iface;
    true
}

/// Called from `video_refresh` when `data == RETRO_HW_FRAME_BUFFER_VALID` while a Vulkan context is active.
pub fn on_video_refresh_hw(width: u32, height: u32) -> bool {
    let ptr = ACTIVE_SHARED.load(Ordering::Acquire);
    if ptr.is_null() {
        return false;
    }
    // SAFETY: `ACTIVE_SHARED` points to the heap-pinned `SharedVulkan` owned by the live `VulkanContext`
    // and cleared before `VulkanContext` drops.
    let shared = unsafe { &*ptr };
    shared.refresh(Some((width, height)));
    true
}

/// Called from `video_refresh` when `data == NULL` (duped frame). The core's command buffers and signal semaphore
/// still go through the slot's fenced submit; nothing is copied.
pub fn on_video_refresh_dupe() {
    let ptr = ACTIVE_SHARED.load(Ordering::Acquire);
    if ptr.is_null() {
        return;
    }
    let shared = unsafe { &*ptr };
    shared.refresh(None);
}

// ---- Resolved Vulkan device functions --------------------------------------------------------------

#[derive(Clone, Copy)]
struct VkFns {
    destroy_instance: unsafe extern "C" fn(VkInstance, *const c_void),
    destroy_device: unsafe extern "C" fn(VkDevice, *const c_void),
    destroy_surface_khr: Option<unsafe extern "C" fn(VkInstance, VkSurfaceKHR, *const c_void)>,
    device_wait_idle: unsafe extern "C" fn(VkDevice) -> VkResult,
    create_command_pool: unsafe extern "C" fn(VkDevice, *const VkCommandPoolCreateInfo, *const c_void, *mut VkCommandPool) -> VkResult,
    destroy_command_pool: unsafe extern "C" fn(VkDevice, VkCommandPool, *const c_void),
    allocate_command_buffers: unsafe extern "C" fn(VkDevice, *const VkCommandBufferAllocateInfo, *mut VkCommandBuffer) -> VkResult,
    reset_command_buffer: unsafe extern "C" fn(VkCommandBuffer, VkFlags) -> VkResult,
    begin_command_buffer: unsafe extern "C" fn(VkCommandBuffer, *const VkCommandBufferBeginInfo) -> VkResult,
    end_command_buffer: unsafe extern "C" fn(VkCommandBuffer) -> VkResult,
    create_fence: unsafe extern "C" fn(VkDevice, *const VkFenceCreateInfo, *const c_void, *mut VkFence) -> VkResult,
    destroy_fence: unsafe extern "C" fn(VkDevice, VkFence, *const c_void),
    wait_for_fences: unsafe extern "C" fn(VkDevice, u32, *const VkFence, VkBool32, u64) -> VkResult,
    reset_fences: unsafe extern "C" fn(VkDevice, u32, *const VkFence) -> VkResult,
    queue_submit: unsafe extern "C" fn(VkQueue, u32, *const VkSubmitInfo, VkFence) -> VkResult,
    create_image: unsafe extern "C" fn(VkDevice, *const VkImageCreateInfo, *const c_void, *mut VkImage) -> VkResult,
    destroy_image: unsafe extern "C" fn(VkDevice, VkImage, *const c_void),
    get_image_memory_requirements: unsafe extern "C" fn(VkDevice, VkImage, *mut VkMemoryRequirements),
    allocate_memory: unsafe extern "C" fn(VkDevice, *const VkMemoryAllocateInfo, *const c_void, *mut VkDeviceMemory) -> VkResult,
    free_memory: unsafe extern "C" fn(VkDevice, VkDeviceMemory, *const c_void),
    bind_image_memory: unsafe extern "C" fn(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) -> VkResult,
    create_buffer: unsafe extern "C" fn(VkDevice, *const VkBufferCreateInfo, *const c_void, *mut VkBuffer) -> VkResult,
    destroy_buffer: unsafe extern "C" fn(VkDevice, VkBuffer, *const c_void),
    get_buffer_memory_requirements: unsafe extern "C" fn(VkDevice, VkBuffer, *mut VkMemoryRequirements),
    bind_buffer_memory: unsafe extern "C" fn(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) -> VkResult,
    map_memory: unsafe extern "C" fn(VkDevice, VkDeviceMemory, VkDeviceSize, VkDeviceSize, VkFlags, *mut *mut c_void) -> VkResult,
    unmap_memory: unsafe extern "C" fn(VkDevice, VkDeviceMemory),
    invalidate_mapped_memory_ranges: unsafe extern "C" fn(VkDevice, u32, *const VkMappedMemoryRange) -> VkResult,
    cmd_pipeline_barrier: unsafe extern "C" fn(
        VkCommandBuffer,
        VkFlags,
        VkFlags,
        VkFlags,
        u32,
        *const c_void,
        u32,
        *const c_void,
        u32,
        *const VkImageMemoryBarrier,
    ),
    cmd_copy_image: unsafe extern "C" fn(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, u32, *const VkImageCopy),
    cmd_blit_image: unsafe extern "C" fn(VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, u32, *const VkImageBlit, i32),
    cmd_copy_image_to_buffer: unsafe extern "C" fn(VkCommandBuffer, VkImage, VkImageLayout, VkBuffer, u32, *const VkBufferImageCopy),
    #[cfg(target_os = "android")]
    get_ahb_properties: Option<unsafe extern "C" fn(VkDevice, *const c_void, *mut VkAndroidHardwareBufferPropertiesANDROID) -> VkResult>,
}

// ---- Dynamic Android AHardwareBuffer + EGLImage interop loader -------------------------------------

#[cfg(target_os = "android")]
struct AhbApi {
    _libandroid: libloading::Library,
    allocate: unsafe extern "C" fn(*const AHardwareBufferDesc, *mut *mut c_void) -> c_int,
    release: unsafe extern "C" fn(*mut c_void),
    egl_get_native_client_buffer: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    egl_create_image: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, *const i32) -> *mut c_void,
    egl_destroy_image: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32,
    gl_egl_image_target_texture_2d: unsafe extern "C" fn(u32, *mut c_void),
}

#[cfg(target_os = "android")]
unsafe impl Send for AhbApi {}
#[cfg(target_os = "android")]
unsafe impl Sync for AhbApi {}

#[cfg(target_os = "android")]
impl AhbApi {
    unsafe fn load(display: *mut c_void) -> Option<Self> {
        extern "C" {
            fn eglGetProcAddress(name: *const c_char) -> *const c_void;
            fn eglQueryString(display: *mut c_void, name: i32) -> *const c_char;
        }
        let exts_ptr = eglQueryString(display, EGL_EXTENSIONS);
        if exts_ptr.is_null() {
            return None;
        }
        let exts = CStr::from_ptr(exts_ptr).to_string_lossy();
        if !exts.contains("EGL_ANDROID_image_native_buffer")
            || !exts.contains("EGL_ANDROID_get_native_client_buffer")
            || !exts.contains("EGL_KHR_image_base")
        {
            return None;
        }
        let lib = libloading::Library::new("libandroid.so").ok()?;
        let allocate = *lib
            .get::<unsafe extern "C" fn(*const AHardwareBufferDesc, *mut *mut c_void) -> c_int>(b"AHardwareBuffer_allocate\0")
            .ok()?;
        let release = *lib.get::<unsafe extern "C" fn(*mut c_void)>(b"AHardwareBuffer_release\0").ok()?;
        let resolve = |name: &'static CStr| -> Option<*const c_void> {
            let p = eglGetProcAddress(name.as_ptr());
            (!p.is_null()).then_some(p)
        };
        let egl_get_native_client_buffer = std::mem::transmute(resolve(c"eglGetNativeClientBufferANDROID")?);
        let egl_create_image = std::mem::transmute(resolve(c"eglCreateImageKHR")?);
        let egl_destroy_image = std::mem::transmute(resolve(c"eglDestroyImageKHR")?);
        let gl_egl_image_target_texture_2d = std::mem::transmute(resolve(c"glEGLImageTargetTexture2DOES")?);
        Some(Self {
            _libandroid: lib,
            allocate,
            release,
            egl_get_native_client_buffer,
            egl_create_image,
            egl_destroy_image,
            gl_egl_image_target_texture_2d,
        })
    }
}

#[cfg(target_os = "android")]
struct DummyImageReader {
    _libmedia: libloading::Library,
    reader: *mut c_void,
    delete: unsafe extern "C" fn(*mut c_void),
}

#[cfg(target_os = "android")]
impl DummyImageReader {
    unsafe fn create() -> Option<(Self, *mut c_void)> {
        let lib = libloading::Library::new("libmediandk.so").ok()?;
        let new_fn = *lib
            .get::<unsafe extern "C" fn(i32, i32, i32, i32, *mut *mut c_void) -> i32>(b"AImageReader_new\0")
            .ok()?;
        let get_win = *lib
            .get::<unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32>(b"AImageReader_getWindow\0")
            .ok()?;
        let delete = *lib.get::<unsafe extern "C" fn(*mut c_void)>(b"AImageReader_delete\0").ok()?;
        let mut reader: *mut c_void = ptr::null_mut();
        if new_fn(1, 1, AIMAGE_FORMAT_RGBA_8888, 2, &mut reader) != 0 || reader.is_null() {
            return None;
        }
        let mut window: *mut c_void = ptr::null_mut();
        if get_win(reader, &mut window) != 0 || window.is_null() {
            delete(reader);
            return None;
        }
        Some((Self { _libmedia: lib, reader, delete }, window))
    }
}

#[cfg(target_os = "android")]
impl Drop for DummyImageReader {
    fn drop(&mut self) {
        if !self.reader.is_null() {
            unsafe { (self.delete)(self.reader) };
        }
    }
}

// ---- Per-slot Vulkan transfer resources ------------------------------------------------------------

#[derive(Clone, Copy)]
struct PendingImage {
    image: VkImage,
    format: VkFormat,
    layout: VkImageLayout,
    src_queue_family: u32,
}

#[derive(Default)]
struct StagingTarget {
    size: (u32, u32),
    bytes: usize,
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    /// The whole allocation is mapped, so invalidating `VK_WHOLE_SIZE` stays inside the mapping on non-coherent memory
    /// whatever `nonCoherentAtomSize` rounds to.
    mapped: *mut u8,
    coherent: bool,
    /// Optional RGBA8 intermediate image when source format is neither RGBA8 nor BGRA8 nor RGB565.
    convert_image: VkImage,
    convert_memory: VkDeviceMemory,
}

#[cfg(target_os = "android")]
struct AhbTarget {
    size: (u32, u32),
    ahb: *mut c_void,
    vk_image: VkImage,
    vk_memory: VkDeviceMemory,
    /// EGLImage + GLES texture bound on the Activity EGL thread on first use or size change.
    egl_image: *mut c_void,
    gl_texture: Option<glow::Texture>,
    egl_dirty: bool,
    /// Set when the Vulkan image was (re)created: its contents are undefined and GLES never held it.
    fresh: bool,
}

#[cfg(target_os = "android")]
impl Default for AhbTarget {
    fn default() -> Self {
        Self {
            size: (0, 0),
            ahb: ptr::null_mut(),
            vk_image: VK_NULL_HANDLE,
            vk_memory: VK_NULL_HANDLE,
            egl_image: ptr::null_mut(),
            gl_texture: None,
            egl_dirty: false,
            fresh: false,
        }
    }
}

struct SyncSlot {
    cmd: VkCommandBuffer,
    fence: VkFence,
    in_flight: bool,
    size: (u32, u32),
    format: VkFormat,
    used_ahb: bool,
    /// Who holds the slot's shared image between frames (`SharedOwner`).
    shared_owner: SharedOwner,
    staging: StagingTarget,
    #[cfg(target_os = "android")]
    ahb: AhbTarget,
    /// Hosts have no AHardwareBuffer: a plain image can stand in for the slot's shared one.
    #[cfg(not(target_os = "android"))]
    host_shared_image: VkImage,
}

impl SyncSlot {
    fn new(cmd: VkCommandBuffer, fence: VkFence) -> Self {
        Self {
            cmd,
            fence,
            in_flight: false,
            size: (0, 0),
            format: VK_FORMAT_R8G8B8A8_UNORM,
            used_ahb: false,
            shared_owner: SharedOwner::Fresh,
            staging: StagingTarget::default(),
            #[cfg(target_os = "android")]
            ahb: AhbTarget::default(),
            #[cfg(not(target_os = "android"))]
            host_shared_image: VK_NULL_HANDLE,
        }
    }
}

/// Ownership of a slot's shared (AHardwareBuffer) image. After a copy the image is released to GLES
/// (`VK_QUEUE_FAMILY_FOREIGN_EXT`, `GENERAL`); the next copy into the same slot first acquires it back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SharedOwner {
    /// Newly created: contents undefined, nobody else has seen it.
    Fresh,
    /// Released to GLES after the last copy.
    Foreign,
}

/// The barrier that hands the shared image to the copy: (old layout, source family, destination family).
fn shared_acquire(owner: SharedOwner, queue_index: u32) -> (VkImageLayout, u32, u32) {
    match owner {
        SharedOwner::Fresh => (VK_IMAGE_LAYOUT_UNDEFINED, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED),
        SharedOwner::Foreign => (VK_IMAGE_LAYOUT_GENERAL, VK_QUEUE_FAMILY_FOREIGN_EXT, queue_index),
    }
}

/// Work the core handed over for the current refresh: submitted exactly once, with the slot's fence.
struct CoreWork {
    cmds: Vec<VkCommandBuffer>,
    waits: Vec<VkSemaphore>,
    signal: VkSemaphore,
}

impl CoreWork {
    /// Nothing to hand to the queue: no command buffers, no semaphore to wait on and none to signal.
    fn is_empty(&self) -> bool {
        self.cmds.is_empty() && self.waits.is_empty() && self.signal == VK_NULL_HANDLE
    }
}

/// Most wait semaphores `set_image` takes for one image, and most command buffers `set_command_buffers` takes. A core
/// asking for more is refused as a whole (the session ends) rather than having only part of its list waited on or run.
const MAX_WAIT_SEMAPHORES: usize = 32;
const MAX_CORE_COMMAND_BUFFERS: usize = 64;

struct FrameState {
    sync_index: usize,
    last_submitted_slot: Option<usize>,
    pending_image: Option<PendingImage>,
    wait_semaphores: Vec<VkSemaphore>,
    cmd_buffers: Vec<VkCommandBuffer>,
    signal_semaphore: VkSemaphore,
    slots: Vec<SyncSlot>,
}

/// POSIX mutex supporting both RAII guards (Rust) and split `lock_queue` / `unlock_queue` C callbacks.
struct QueueLock(std::cell::UnsafeCell<libc::pthread_mutex_t>);

unsafe impl Send for QueueLock {}
unsafe impl Sync for QueueLock {}

struct QueueGuard<'a>(&'a QueueLock);

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        self.0.unlock_raw();
    }
}

impl QueueLock {
    fn new() -> Self {
        let mut m: libc::pthread_mutex_t = unsafe { std::mem::zeroed() };
        unsafe {
            libc::pthread_mutex_init(&mut m, ptr::null());
        }
        Self(std::cell::UnsafeCell::new(m))
    }

    fn lock_raw(&self) {
        unsafe {
            libc::pthread_mutex_lock(self.0.get());
        }
    }

    fn unlock_raw(&self) {
        unsafe {
            libc::pthread_mutex_unlock(self.0.get());
        }
    }

    fn lock(&self) -> QueueGuard<'_> {
        self.lock_raw();
        QueueGuard(self)
    }
}

impl Drop for QueueLock {
    fn drop(&mut self) {
        unsafe {
            libc::pthread_mutex_destroy(self.0.get());
        }
    }
}

/// Heap-pinned state shared between the libretro Vulkan callbacks (any thread) and `VulkanContext`.
struct SharedVulkan {
    device: VkDevice,
    queue: VkQueue,
    queue_index: u32,
    fns: VkFns,
    mem_props: VkPhysicalDeviceMemoryProperties,
    /// `VK_EXT_queue_family_foreign` is enabled on the running device (required for zero-copy).
    has_foreign_queue: bool,
    ahb_enabled: AtomicBool,
    /// The device was lost (or a fence hung): nothing is recorded or submitted any more and the player ends.
    lost: AtomicBool,
    #[cfg(target_os = "android")]
    ahb_api: Option<AhbApi>,
    queue_lock: QueueLock,
    state: Mutex<FrameState>,
    /// Ends the player when the core would otherwise be told a busy slot is free (`wait_current_sync_index`).
    stop_session: fn(),
}

// SAFETY: All Vulkan/AHB handles inside `SharedVulkan` are synchronized via `queue_lock` and `state` mutexes.
unsafe impl Send for SharedVulkan {}
unsafe impl Sync for SharedVulkan {}

impl SharedVulkan {
    fn find_memory_type(&self, bits: u32, required: VkFlags, preferred: VkFlags) -> Option<(u32, bool)> {
        let count = (self.mem_props.memory_type_count as usize).min(32);
        for want in [required | preferred, required] {
            for i in 0..count {
                if (bits & (1u32 << i)) != 0 && (self.mem_props.memory_types[i].property_flags & want) == want {
                    let coherent = (self.mem_props.memory_types[i].property_flags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
                    return Some((i as u32, coherent));
                }
            }
        }
        None
    }

    unsafe fn free_staging(&self, st: &mut StagingTarget) {
        if !st.mapped.is_null() && st.memory != VK_NULL_HANDLE {
            (self.fns.unmap_memory)(self.device, st.memory);
            st.mapped = ptr::null_mut();
        }
        if st.buffer != VK_NULL_HANDLE {
            (self.fns.destroy_buffer)(self.device, st.buffer, ptr::null());
            st.buffer = VK_NULL_HANDLE;
        }
        if st.memory != VK_NULL_HANDLE {
            (self.fns.free_memory)(self.device, st.memory, ptr::null());
            st.memory = VK_NULL_HANDLE;
        }
        if st.convert_image != VK_NULL_HANDLE {
            (self.fns.destroy_image)(self.device, st.convert_image, ptr::null());
            st.convert_image = VK_NULL_HANDLE;
        }
        if st.convert_memory != VK_NULL_HANDLE {
            (self.fns.free_memory)(self.device, st.convert_memory, ptr::null());
            st.convert_memory = VK_NULL_HANDLE;
        }
        st.size = (0, 0);
        st.bytes = 0;
    }

    unsafe fn ensure_staging(&self, st: &mut StagingTarget, width: u32, height: u32, need_convert: bool) -> bool {
        if !frame_within_budget(width, height) {
            return false;
        }
        let bytes = width as usize * height as usize * 4;
        if st.size == (width, height)
            && st.buffer != VK_NULL_HANDLE
            && (!need_convert || st.convert_image != VK_NULL_HANDLE)
        {
            return true;
        }
        self.free_staging(st);
        let bci = VkBufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size: bytes as VkDeviceSize,
            usage: VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        if (self.fns.create_buffer)(self.device, &bci, ptr::null(), &mut st.buffer) != VK_SUCCESS {
            return false;
        }
        let mut req = VkMemoryRequirements::default();
        (self.fns.get_buffer_memory_requirements)(self.device, st.buffer, &mut req);
        let Some((mem_idx, coherent)) = self.find_memory_type(
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
            VK_MEMORY_PROPERTY_HOST_CACHED_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        ) else {
            self.free_staging(st);
            return false;
        };
        let mai = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: req.size,
            memory_type_index: mem_idx,
        };
        if (self.fns.allocate_memory)(self.device, &mai, ptr::null(), &mut st.memory) != VK_SUCCESS
            || (self.fns.bind_buffer_memory)(self.device, st.buffer, st.memory, 0) != VK_SUCCESS
        {
            self.free_staging(st);
            return false;
        }
        let mut mapped: *mut c_void = ptr::null_mut();
        if (self.fns.map_memory)(self.device, st.memory, 0, VK_WHOLE_SIZE, 0, &mut mapped) != VK_SUCCESS || mapped.is_null() {
            self.free_staging(st);
            return false;
        }
        st.mapped = mapped.cast();
        st.coherent = coherent;
        st.size = (width, height);
        st.bytes = bytes;

        if need_convert {
            let ici = VkImageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                image_type: VK_IMAGE_TYPE_2D,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                extent: VkExtent3D { width, height, depth: 1 },
                mip_levels: 1,
                array_layers: 1,
                samples: VK_SAMPLE_COUNT_1_BIT,
                tiling: VK_IMAGE_TILING_OPTIMAL,
                usage: VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
                sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            };
            if (self.fns.create_image)(self.device, &ici, ptr::null(), &mut st.convert_image) != VK_SUCCESS {
                self.free_staging(st);
                return false;
            }
            let mut ireq = VkMemoryRequirements::default();
            (self.fns.get_image_memory_requirements)(self.device, st.convert_image, &mut ireq);
            let Some((imem_idx, _)) = self.find_memory_type(ireq.memory_type_bits, 0, 1) else {
                self.free_staging(st);
                return false;
            };
            let imai = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: ptr::null(),
                allocation_size: ireq.size,
                memory_type_index: imem_idx,
            };
            if (self.fns.allocate_memory)(self.device, &imai, ptr::null(), &mut st.convert_memory) != VK_SUCCESS
                || (self.fns.bind_image_memory)(self.device, st.convert_image, st.convert_memory, 0) != VK_SUCCESS
            {
                self.free_staging(st);
                return false;
            }
        }
        true
    }

    #[cfg(target_os = "android")]
    unsafe fn free_ahb_vk(&self, target: &mut AhbTarget) {
        if target.vk_image != VK_NULL_HANDLE {
            (self.fns.destroy_image)(self.device, target.vk_image, ptr::null());
            target.vk_image = VK_NULL_HANDLE;
        }
        if target.vk_memory != VK_NULL_HANDLE {
            (self.fns.free_memory)(self.device, target.vk_memory, ptr::null());
            target.vk_memory = VK_NULL_HANDLE;
        }
        if !target.ahb.is_null() {
            if let Some(api) = &self.ahb_api {
                (api.release)(target.ahb);
            }
            target.ahb = ptr::null_mut();
        }
        target.size = (0, 0);
        target.egl_dirty = true;
        target.fresh = true;
    }

    #[cfg(target_os = "android")]
    unsafe fn ensure_ahb_vk(&self, target: &mut AhbTarget, width: u32, height: u32) -> bool {
        if !self.ahb_enabled.load(Ordering::Relaxed) {
            return false;
        }
        let (Some(api), Some(get_ahb_props)) = (&self.ahb_api, self.fns.get_ahb_properties) else {
            self.ahb_enabled.store(false, Ordering::Relaxed);
            return false;
        };
        if target.size == (width, height) && target.vk_image != VK_NULL_HANDLE && !target.ahb.is_null() {
            return true;
        }
        self.free_ahb_vk(target);
        let desc = AHardwareBufferDesc {
            width,
            height,
            layers: 1,
            format: AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM,
            usage: AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER,
            stride: 0,
            rfu0: 0,
            rfu1: 0,
        };
        let mut ahb: *mut c_void = ptr::null_mut();
        if (api.allocate)(&desc, &mut ahb) != 0 || ahb.is_null() {
            self.ahb_enabled.store(false, Ordering::Relaxed);
            eprintln!("Vulkan AHardwareBuffer allocation failed; falling back to CPU staging");
            return false;
        }
        let mut props = VkAndroidHardwareBufferPropertiesANDROID {
            s_type: VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
            p_next: ptr::null_mut(),
            allocation_size: 0,
            memory_type_bits: 0,
        };
        if get_ahb_props(self.device, ahb, &mut props) != VK_SUCCESS || props.memory_type_bits == 0 {
            (api.release)(ahb);
            self.ahb_enabled.store(false, Ordering::Relaxed);
            eprintln!("vkGetAndroidHardwareBufferPropertiesANDROID failed; falling back to CPU staging");
            return false;
        }
        let ext_info = VkExternalMemoryImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            handle_types: VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID,
        };
        let ici = VkImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
            p_next: (&ext_info as *const VkExternalMemoryImageCreateInfo).cast(),
            flags: 0,
            image_type: VK_IMAGE_TYPE_2D,
            format: VK_FORMAT_R8G8B8A8_UNORM,
            extent: VkExtent3D { width, height, depth: 1 },
            mip_levels: 1,
            array_layers: 1,
            samples: VK_SAMPLE_COUNT_1_BIT,
            tiling: VK_IMAGE_TILING_OPTIMAL,
            usage: VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        };
        let mut vk_image: VkImage = VK_NULL_HANDLE;
        if (self.fns.create_image)(self.device, &ici, ptr::null(), &mut vk_image) != VK_SUCCESS {
            (api.release)(ahb);
            self.ahb_enabled.store(false, Ordering::Relaxed);
            return false;
        }
        let import_info = VkImportAndroidHardwareBufferInfoANDROID {
            s_type: VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
            p_next: ptr::null(),
            buffer: ahb,
        };
        let dedicated = VkMemoryDedicatedAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
            p_next: (&import_info as *const VkImportAndroidHardwareBufferInfoANDROID).cast(),
            image: vk_image,
            buffer: VK_NULL_HANDLE,
        };
        let mem_idx = props.memory_type_bits.trailing_zeros();
        let mai = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: (&dedicated as *const VkMemoryDedicatedAllocateInfo).cast(),
            allocation_size: props.allocation_size,
            memory_type_index: mem_idx,
        };
        let mut vk_memory: VkDeviceMemory = VK_NULL_HANDLE;
        if (self.fns.allocate_memory)(self.device, &mai, ptr::null(), &mut vk_memory) != VK_SUCCESS
            || (self.fns.bind_image_memory)(self.device, vk_image, vk_memory, 0) != VK_SUCCESS
        {
            if vk_memory != VK_NULL_HANDLE {
                (self.fns.free_memory)(self.device, vk_memory, ptr::null());
            }
            (self.fns.destroy_image)(self.device, vk_image, ptr::null());
            (api.release)(ahb);
            self.ahb_enabled.store(false, Ordering::Relaxed);
            eprintln!("Vulkan AHardwareBuffer import failed; falling back to CPU staging");
            return false;
        }
        target.ahb = ahb;
        target.vk_image = vk_image;
        target.vk_memory = vk_memory;
        target.size = (width, height);
        target.egl_dirty = true;
        target.fresh = true;
        true
    }

    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    fn mark_lost(&self, why: &str) {
        if !self.lost.swap(true, Ordering::AcqRel) {
            eprintln!("Vulkan session lost: {why}");
        }
    }

    /// Drains all pending GPU work on the device, logging any non-`VK_SUCCESS` result and marking the session lost on
    /// `VK_ERROR_DEVICE_LOST` instead of discarding the status silently.
    fn wait_device_idle(&self, phase: &str) -> bool {
        let res = unsafe { (self.fns.device_wait_idle)(self.device) };
        match res {
            VK_SUCCESS => true,
            VK_ERROR_DEVICE_LOST => {
                self.mark_lost(&format!("vkDeviceWaitIdle ({phase}) returned VK_ERROR_DEVICE_LOST"));
                false
            }
            other => {
                eprintln!("vkDeviceWaitIdle ({phase}) failed ({other})");
                false
            }
        }
    }

    /// Waits until the slot's last submit has finished and frees it (`vkResetFences`, `in_flight = false`) only after
    /// `VK_SUCCESS`. A timeout keeps waiting with the slot busy; a lost device, an error, or a fence that hangs past
    /// `SLOT_HANG_LIMIT_NS` marks the session lost and returns `false` with the slot still busy.
    fn wait_slot_locked(&self, slot: &mut SyncSlot) -> bool {
        if self.is_lost() {
            return false;
        }
        if !slot.in_flight {
            return true;
        }
        let mut waited = 0u64;
        loop {
            let res = unsafe { (self.fns.wait_for_fences)(self.device, 1, &slot.fence, VK_TRUE, FENCE_TIMEOUT_NS) };
            match res {
                VK_SUCCESS => break,
                VK_TIMEOUT if waited + FENCE_TIMEOUT_NS < SLOT_HANG_LIMIT_NS => waited += FENCE_TIMEOUT_NS,
                VK_TIMEOUT => {
                    self.mark_lost("a frame fence never signalled");
                    return false;
                }
                VK_ERROR_DEVICE_LOST => {
                    self.mark_lost("VK_ERROR_DEVICE_LOST");
                    return false;
                }
                other => {
                    self.mark_lost(&format!("vkWaitForFences returned {other}"));
                    return false;
                }
            }
        }
        if unsafe { (self.fns.reset_fences)(self.device, 1, &slot.fence) } != VK_SUCCESS {
            // The work is done, but an unreset fence can never be submitted with again.
            self.mark_lost("vkResetFences failed");
            return false;
        }
        slot.in_flight = false;
        true
    }

    /// The core's `wait_sync_index`: returns only once the current slot is free. When it never will be (lost device,
    /// hung fence) the session ends here instead of letting the core reuse resources the GPU may still read.
    fn wait_current_sync_index(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let idx = st.sync_index;
        if !self.wait_slot_locked(&mut st.slots[idx]) {
            drop(st);
            (self.stop_session)();
        }
    }

    unsafe fn image_barrier(&self, cmd: VkCommandBuffer, src_stage: VkFlags, dst_stage: VkFlags, barrier: VkImageMemoryBarrier) {
        (self.fns.cmd_pipeline_barrier)(cmd, src_stage, dst_stage, 0, 0, ptr::null(), 0, ptr::null(), 1, &barrier);
    }

    /// The slot's shared (AHardwareBuffer) image for zero-copy, when the device has the foreign queue family enabled.
    #[cfg(target_os = "android")]
    unsafe fn prepare_shared_target(&self, slot: &mut SyncSlot, width: u32, height: u32) -> Option<VkImage> {
        if !self.has_foreign_queue || !self.ensure_ahb_vk(&mut slot.ahb, width, height) {
            return None;
        }
        if std::mem::take(&mut slot.ahb.fresh) {
            slot.shared_owner = SharedOwner::Fresh;
        }
        Some(slot.ahb.vk_image)
    }

    #[cfg(not(target_os = "android"))]
    unsafe fn prepare_shared_target(&self, slot: &mut SyncSlot, _width: u32, _height: u32) -> Option<VkImage> {
        (self.has_foreign_queue && self.ahb_enabled.load(Ordering::Relaxed) && slot.host_shared_image != VK_NULL_HANDLE)
            .then_some(slot.host_shared_image)
    }

    /// Records the copy of the core's image into the slot (shared image or CPU staging buffer) in the slot's own command
    /// buffer. `None` when nothing could be recorded; the core's work is then still submitted without it.
    unsafe fn record_copy(&self, slot: &mut SyncSlot, src: PendingImage, width: u32, height: u32, waits_on_core: bool) -> Option<Copied> {
        if !frame_within_budget(width, height) {
            return None;
        }
        let transfer_ownership = src.src_queue_family != VK_QUEUE_FAMILY_IGNORED && src.src_queue_family != self.queue_index;
        if transfer_ownership && !waits_on_core {
            // Acquiring an image from another queue family is only ordered after the core's release by its semaphores.
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!("Vulkan core image of queue family {} arrived without semaphores; frame skipped", src.src_queue_family);
            }
            return None;
        }
        let shared_image = self.prepare_shared_target(slot, width, height);
        let direct_cpu_format = matches!(
            src.format,
            VK_FORMAT_R8G8B8A8_UNORM | VK_FORMAT_R8G8B8A8_SRGB | VK_FORMAT_B8G8R8A8_UNORM | VK_FORMAT_B8G8R8A8_SRGB | VK_FORMAT_R5G6B5_UNORM_PACK16
        );
        if shared_image.is_none() && !self.ensure_staging(&mut slot.staging, width, height, !direct_cpu_format) {
            return None;
        }

        let cmd = slot.cmd;
        if (self.fns.reset_command_buffer)(cmd, 0) != VK_SUCCESS {
            return None;
        }
        let begin = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            p_inheritance_info: ptr::null(),
        };
        if (self.fns.begin_command_buffer)(cmd, &begin) != VK_SUCCESS {
            return None;
        }

        let range = VkImageSubresourceRange {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let layers = VkImageSubresourceLayers {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        };
        let barrier = |image: VkImage, old: VkImageLayout, new: VkImageLayout, src_access: VkFlags, dst_access: VkFlags, src_q: u32, dst_q: u32| {
            VkImageMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: src_access,
                dst_access_mask: dst_access,
                old_layout: old,
                new_layout: new,
                src_queue_family_index: src_q,
                dst_queue_family_index: dst_q,
                image,
                subresource_range: range,
            }
        };
        // Per libretro_vulkan.h: never transition an image in VK_IMAGE_LAYOUT_GENERAL.
        let src_copy_layout = if src.layout == VK_IMAGE_LAYOUT_GENERAL {
            VK_IMAGE_LAYOUT_GENERAL
        } else {
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
        };

        if transfer_ownership {
            // Acquire half of the core's release: same layout on both sides, no transition inside the transfer.
            self.image_barrier(
                cmd,
                VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                barrier(src.image, src.layout, src.layout, 0, VK_ACCESS_TRANSFER_READ_BIT, src.src_queue_family, self.queue_index),
            );
        }
        self.image_barrier(
            cmd,
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            barrier(
                src.image,
                src.layout,
                src_copy_layout,
                VK_ACCESS_MEMORY_WRITE_BIT,
                VK_ACCESS_TRANSFER_READ_BIT,
                VK_QUEUE_FAMILY_IGNORED,
                VK_QUEUE_FAMILY_IGNORED,
            ),
        );

        let full = [VkOffset3D::default(), VkOffset3D { x: width as i32, y: height as i32, z: 1 }];
        if let Some(dst_img) = shared_image {
            // Take the image back from GLES when the previous round handed it over (the GLES fence on this slot was
            // waited before the core rendered), or start from undefined contents on a new image.
            let (old_layout, src_q, dst_q) = shared_acquire(slot.shared_owner, self.queue_index);
            self.image_barrier(
                cmd,
                VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                barrier(dst_img, old_layout, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 0, VK_ACCESS_TRANSFER_WRITE_BIT, src_q, dst_q),
            );
            if matches!(src.format, VK_FORMAT_R8G8B8A8_UNORM | VK_FORMAT_R8G8B8A8_SRGB) {
                let region = VkImageCopy {
                    src_subresource: layers,
                    src_offset: VkOffset3D::default(),
                    dst_subresource: layers,
                    dst_offset: VkOffset3D::default(),
                    extent: VkExtent3D { width, height, depth: 1 },
                };
                (self.fns.cmd_copy_image)(cmd, src.image, src_copy_layout, dst_img, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);
            } else {
                let region = VkImageBlit { src_subresource: layers, src_offsets: full, dst_subresource: layers, dst_offsets: full };
                (self.fns.cmd_blit_image)(
                    cmd,
                    src.image,
                    src_copy_layout,
                    dst_img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &region,
                    VK_FILTER_NEAREST,
                );
            }
            // Release to GLES.
            self.image_barrier(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                barrier(
                    dst_img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_IMAGE_LAYOUT_GENERAL,
                    VK_ACCESS_TRANSFER_WRITE_BIT,
                    0,
                    self.queue_index,
                    VK_QUEUE_FAMILY_FOREIGN_EXT,
                ),
            );
        } else {
            let copy_region = VkBufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: layers,
                image_offset: VkOffset3D::default(),
                image_extent: VkExtent3D { width, height, depth: 1 },
            };
            if direct_cpu_format {
                (self.fns.cmd_copy_image_to_buffer)(cmd, src.image, src_copy_layout, slot.staging.buffer, 1, &copy_region);
            } else {
                let conv = slot.staging.convert_image;
                self.image_barrier(
                    cmd,
                    VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    barrier(
                        conv,
                        VK_IMAGE_LAYOUT_UNDEFINED,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        0,
                        VK_ACCESS_TRANSFER_WRITE_BIT,
                        VK_QUEUE_FAMILY_IGNORED,
                        VK_QUEUE_FAMILY_IGNORED,
                    ),
                );
                let blit = VkImageBlit { src_subresource: layers, src_offsets: full, dst_subresource: layers, dst_offsets: full };
                (self.fns.cmd_blit_image)(cmd, src.image, src_copy_layout, conv, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &blit, VK_FILTER_NEAREST);
                self.image_barrier(
                    cmd,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    barrier(
                        conv,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        VK_ACCESS_TRANSFER_WRITE_BIT,
                        VK_ACCESS_TRANSFER_READ_BIT,
                        VK_QUEUE_FAMILY_IGNORED,
                        VK_QUEUE_FAMILY_IGNORED,
                    ),
                );
                (self.fns.cmd_copy_image_to_buffer)(cmd, conv, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, slot.staging.buffer, 1, &copy_region);
            }
            // Make the transfer's writes visible to the host read after the fence.
            let host_read = VkBufferMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                dst_access_mask: VK_ACCESS_HOST_READ_BIT,
                src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                buffer: slot.staging.buffer,
                offset: 0,
                size: VK_WHOLE_SIZE,
            };
            (self.fns.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_HOST_BIT,
                0,
                0,
                ptr::null(),
                1,
                (&host_read as *const VkBufferMemoryBarrier).cast(),
                0,
                ptr::null(),
            );
        }

        if src_copy_layout != src.layout {
            self.image_barrier(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                barrier(
                    src.image,
                    src_copy_layout,
                    src.layout,
                    VK_ACCESS_TRANSFER_READ_BIT,
                    VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
                    VK_QUEUE_FAMILY_IGNORED,
                    VK_QUEUE_FAMILY_IGNORED,
                ),
            );
        }
        if transfer_ownership {
            // Release back to the core's family with the layout it handed over.
            self.image_barrier(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                barrier(src.image, src.layout, src.layout, VK_ACCESS_TRANSFER_READ_BIT, 0, self.queue_index, src.src_queue_family),
            );
        }

        if (self.fns.end_command_buffer)(cmd) != VK_SUCCESS {
            return None;
        }
        Some(Copied {
            size: (width, height),
            format: if direct_cpu_format { src.format } else { VK_FORMAT_R8G8B8A8_UNORM },
            shared: shared_image.is_some(),
        })
    }

    /// One `video_refresh` of the core: `frame` is the size of a new frame, `None` a duped one. The core's work
    /// (command buffers, semaphores) is taken exactly once and submitted together with the copy of a new frame, all
    /// under this slot's fence, so `wait_sync_index` covers everything the core handed over.
    ///
    /// A new frame's wait semaphores are always waited on, also when its copy is dropped (over the pixel budget, no
    /// staging memory, a recording error): the binary semaphores are unsignalled again for the core's next frame and
    /// its signal semaphore never fires before the work it was meant to follow. An image released by another queue
    /// family still gets its acquire and its release back; when even that cannot be recorded the session ends.
    fn refresh(&self, frame: Option<(u32, u32)>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let st = &mut *guard;
        let idx = st.sync_index;
        let mut work = CoreWork {
            cmds: std::mem::take(&mut st.cmd_buffers),
            waits: std::mem::take(&mut st.wait_semaphores),
            signal: std::mem::replace(&mut st.signal_semaphore, VK_NULL_HANDLE),
        };
        if frame.is_none() {
            // Per libretro_vulkan.h: wait semaphores passed to set_image must be skipped on duped frames so an
            // unsignalled semaphore cannot stall this slot or the queue.
            work.waits.clear();
        }
        let pending = st.pending_image.filter(|p| p.image != VK_NULL_HANDLE);
        if !self.wait_slot_locked(&mut st.slots[idx]) {
            // Lost: the GPU runs nothing any more, and the player ends at its next picture.
            return;
        }
        let slot = &mut st.slots[idx];
        // The core's semaphores order its image before our copy; a core that submits its own command buffers through
        // us orders them in the same batch instead.
        let waits_on_core = frame.is_some() && work.cmds.is_empty() && !work.waits.is_empty();
        let copy = match (frame, pending) {
            (Some((w, h)), Some(src)) if frame_within_budget(w, h) => unsafe {
                self.record_copy(slot, src, w, h, waits_on_core)
            },
            _ => None,
        };
        // No copy of a new frame whose image another queue family released to us after its semaphores: the image is
        // still taken over and handed back, so the core's next acquire matches a release.
        let mut returned = false;
        if let (Some(_), None, Some(src)) = (frame, &copy, pending) {
            if waits_on_core && self.releases_to_us(src) {
                if unsafe { self.record_ownership_return(slot, src) } {
                    returned = true;
                } else {
                    self.mark_lost("a dropped frame's image could not be handed back to the core's queue family");
                    return;
                }
            }
        }
        if copy.is_none() && !returned && work.is_empty() {
            return;
        }
        let waits = std::mem::take(&mut work.waits);
        let mut cmds = work.cmds;
        if copy.is_some() || returned {
            cmds.push(slot.cmd);
        }
        // Wait at ALL_COMMANDS rather than TRANSFER: acquiring an image from another queue family without
        // VK_KHR_maintenance8 and the ALL_COMMANDS -> TRANSFER layout barrier both require the semaphore wait to
        // order before all stages of our copy command buffer.
        let wait_stages = vec![VK_PIPELINE_STAGE_ALL_COMMANDS_BIT; waits.len()];
        let submit = VkSubmitInfo {
            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: waits.len() as u32,
            p_wait_semaphores: if waits.is_empty() { ptr::null() } else { waits.as_ptr() },
            p_wait_dst_stage_mask: if waits.is_empty() { ptr::null() } else { wait_stages.as_ptr() },
            command_buffer_count: cmds.len() as u32,
            p_command_buffers: if cmds.is_empty() { ptr::null() } else { cmds.as_ptr() },
            signal_semaphore_count: u32::from(work.signal != VK_NULL_HANDLE),
            p_signal_semaphores: if work.signal != VK_NULL_HANDLE { &work.signal } else { ptr::null() },
        };
        let res = {
            let _q = self.queue_lock.lock();
            unsafe { (self.fns.queue_submit)(self.queue, 1, &submit, slot.fence) }
        };
        match res {
            VK_SUCCESS => {
                slot.in_flight = true;
                if let Some(c) = copy {
                    slot.size = c.size;
                    slot.format = c.format;
                    slot.used_ahb = c.shared;
                    if c.shared {
                        slot.shared_owner = SharedOwner::Foreign;
                    }
                    st.last_submitted_slot = Some(idx);
                }
                st.sync_index = (idx + 1) % SYNC_SLOTS;
            }
            VK_ERROR_DEVICE_LOST => self.mark_lost("vkQueueSubmit returned VK_ERROR_DEVICE_LOST"),
            // A failed submit leaves its semaphores as they were: a signalled wait semaphore or a signal the core waits
            // for would break the core's next frame, so the session ends instead.
            other if !waits.is_empty() || work.signal != VK_NULL_HANDLE => {
                self.mark_lost(&format!("vkQueueSubmit failed ({other}) with the core's semaphores pending"))
            }
            other => eprintln!("vkQueueSubmit failed ({other}); frame dropped"),
        }
    }

    /// Whether `src` was released by another queue family and has to be acquired (and released back) on ours.
    fn releases_to_us(&self, src: PendingImage) -> bool {
        src.src_queue_family != VK_QUEUE_FAMILY_IGNORED && src.src_queue_family != self.queue_index
    }

    /// Records only the acquire of the core's image from its queue family and the release back, layout unchanged, into
    /// the slot's command buffer: the ownership round trip of a frame whose copy was dropped.
    unsafe fn record_ownership_return(&self, slot: &mut SyncSlot, src: PendingImage) -> bool {
        let cmd = slot.cmd;
        if (self.fns.reset_command_buffer)(cmd, 0) != VK_SUCCESS {
            return false;
        }
        let begin = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            p_inheritance_info: ptr::null(),
        };
        if (self.fns.begin_command_buffer)(cmd, &begin) != VK_SUCCESS {
            return false;
        }
        let barrier = |src_access, dst_access, src_q, dst_q| VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: src_access,
            dst_access_mask: dst_access,
            old_layout: src.layout,
            new_layout: src.layout,
            src_queue_family_index: src_q,
            dst_queue_family_index: dst_q,
            image: src.image,
            subresource_range: VkImageSubresourceRange {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        self.image_barrier(
            cmd,
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            barrier(0, 0, src.src_queue_family, self.queue_index),
        );
        self.image_barrier(
            cmd,
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
            barrier(0, 0, self.queue_index, src.src_queue_family),
        );
        (self.fns.end_command_buffer)(cmd) == VK_SUCCESS
    }

    /// Reads a finished CPU staging slot. `None` (no frame at all, never a stale or torn one) when the slot holds no
    /// staging copy of this size or the mapped memory could not be invalidated.
    fn read_staging(&self, slot: &SyncSlot, width: u32, height: u32, bottom_left: bool) -> Option<crate::libretro::Frame> {
        let st = &slot.staging;
        if st.mapped.is_null() || st.size != (width, height) {
            return None;
        }
        unsafe {
            if !st.coherent {
                let range = VkMappedMemoryRange {
                    s_type: VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,
                    p_next: ptr::null(),
                    memory: st.memory,
                    offset: 0,
                    size: VK_WHOLE_SIZE,
                };
                if (self.fns.invalidate_mapped_memory_ranges)(self.device, 1, &range) != VK_SUCCESS {
                    return None;
                }
            }
            if slot.format == VK_FORMAT_R5G6B5_UNORM_PACK16 {
                let len = width as usize * height as usize * 2;
                let mut data = std::slice::from_raw_parts(st.mapped, len).to_vec();
                if bottom_left {
                    flip_rows(&mut data, width as usize * 2, height as usize);
                }
                return Some(crate::libretro::Frame {
                    width,
                    height,
                    pitch: width as usize * 2,
                    format: crate::libretro::PIXEL_RGB565,
                    data,
                });
            }
            let len = width as usize * height as usize * 4;
            let mut data = std::slice::from_raw_parts(st.mapped, len).to_vec();
            // PIXEL_XRGB8888 is little-endian [B, G, R, X]; swap R/B when source was RGBA8.
            if !matches!(slot.format, VK_FORMAT_B8G8R8A8_UNORM | VK_FORMAT_B8G8R8A8_SRGB) {
                for px in data.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            if bottom_left {
                flip_rows(&mut data, width as usize * 4, height as usize);
            }
            Some(crate::libretro::Frame {
                width,
                height,
                pitch: width as usize * 4,
                format: crate::libretro::PIXEL_XRGB8888,
                data,
            })
        }
    }
}

/// What a recorded copy put into its slot.
#[derive(Clone, Copy)]
struct Copied {
    size: (u32, u32),
    format: VkFormat,
    shared: bool,
}

// ---- libretro_vulkan.h extern "C" callback trampolines ---------------------------------------------

unsafe extern "C" fn cb_set_image(
    handle: *mut c_void,
    image: *const RetroVulkanImage,
    num_semaphores: u32,
    semaphores: *const VkSemaphore,
    src_queue_family: u32,
) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if image.is_null() {
        st.pending_image = None;
        st.wait_semaphores.clear();
        return;
    }
    let img = &*image;
    st.pending_image = Some(PendingImage {
        image: img.create_info.image,
        format: img.create_info.format,
        layout: img.image_layout,
        src_queue_family,
    });
    st.wait_semaphores.clear();
    if num_semaphores as usize > MAX_WAIT_SEMAPHORES {
        // Waiting on only part of them would let the copy run before the rest of the core's work.
        st.pending_image = None;
        drop(st);
        shared.mark_lost(&format!("set_image named {num_semaphores} wait semaphores (at most {MAX_WAIT_SEMAPHORES})"));
        return;
    }
    if num_semaphores > 0 && !semaphores.is_null() {
        st.wait_semaphores.extend_from_slice(std::slice::from_raw_parts(semaphores, num_semaphores as usize));
    }
}

unsafe extern "C" fn cb_get_sync_index(handle: *mut c_void) -> u32 {
    if handle.is_null() {
        return 0;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    shared.state.lock().unwrap_or_else(|e| e.into_inner()).sync_index as u32
}

unsafe extern "C" fn cb_get_sync_index_mask(_handle: *mut c_void) -> u32 {
    SYNC_INDEX_MASK
}

unsafe extern "C" fn cb_set_command_buffers(handle: *mut c_void, num_cmd: u32, cmd: *const VkCommandBuffer) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    st.cmd_buffers.clear();
    if num_cmd as usize > MAX_CORE_COMMAND_BUFFERS {
        // Running only part of the core's command buffers would show a half-made frame and skip its own syncs.
        drop(st);
        shared.mark_lost(&format!("set_command_buffers named {num_cmd} command buffers (at most {MAX_CORE_COMMAND_BUFFERS})"));
        return;
    }
    if num_cmd > 0 && !cmd.is_null() {
        st.cmd_buffers.extend_from_slice(std::slice::from_raw_parts(cmd, num_cmd as usize));
    }
}

unsafe extern "C" fn cb_wait_sync_index(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    shared.wait_current_sync_index();
}

unsafe extern "C" fn cb_lock_queue(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    shared.queue_lock.lock_raw();
}

unsafe extern "C" fn cb_unlock_queue(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    shared.queue_lock.unlock_raw();
}

unsafe extern "C" fn cb_set_signal_semaphore(handle: *mut c_void, semaphore: VkSemaphore) {
    if handle.is_null() {
        return;
    }
    let shared = &*handle.cast::<SharedVulkan>();
    shared.state.lock().unwrap_or_else(|e| e.into_inner()).signal_semaphore = semaphore;
}

// ---- Negotiation v2 wrapper helpers ----------------------------------------------------------------

struct InstanceWrapperState {
    create_instance: unsafe extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut VkInstance) -> VkResult,
    extra_exts: Vec<CString>,
}

unsafe extern "C" fn create_instance_wrapper(opaque: *mut c_void, info: *const VkInstanceCreateInfo) -> VkInstance {
    if opaque.is_null() || info.is_null() {
        return ptr::null_mut();
    }
    let state = &*opaque.cast::<InstanceWrapperState>();
    let mut ci = *info;
    let mut exts: Vec<*const c_char> = if ci.enabled_extension_count > 0 && !ci.pp_enabled_extension_names.is_null() {
        std::slice::from_raw_parts(ci.pp_enabled_extension_names, ci.enabled_extension_count as usize).to_vec()
    } else {
        Vec::new()
    };
    for extra in &state.extra_exts {
        let already = exts
            .iter()
            .any(|&p| !p.is_null() && CStr::from_ptr(p).to_bytes() == extra.as_bytes());
        if !already {
            exts.push(extra.as_ptr());
        }
    }
    ci.enabled_extension_count = exts.len() as u32;
    ci.pp_enabled_extension_names = if exts.is_empty() { ptr::null() } else { exts.as_ptr() };
    let mut inst: VkInstance = ptr::null_mut();
    if (state.create_instance)(&ci, ptr::null(), &mut inst) == VK_SUCCESS {
        inst
    } else {
        ptr::null_mut()
    }
}

struct DeviceWrapperState {
    create_device: unsafe extern "C" fn(VkPhysicalDevice, *const VkDeviceCreateInfo, *const c_void, *mut VkDevice) -> VkResult,
    enum_dev_exts: unsafe extern "C" fn(VkPhysicalDevice, *const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult,
    desired_exts: Vec<CString>,
    /// The extension list of the device creation that succeeded through this wrapper.
    enabled: Vec<String>,
}

unsafe extern "C" fn create_device_wrapper(
    gpu: VkPhysicalDevice,
    opaque: *mut c_void,
    info: *const VkDeviceCreateInfo,
) -> VkDevice {
    if gpu.is_null() || opaque.is_null() || info.is_null() {
        return ptr::null_mut();
    }
    let state = &mut *opaque.cast::<DeviceWrapperState>();
    let supported = enumerate_device_extensions(state.enum_dev_exts, gpu);
    let mut ci = *info;
    let mut exts: Vec<*const c_char> = if ci.enabled_extension_count > 0 && !ci.pp_enabled_extension_names.is_null() {
        std::slice::from_raw_parts(ci.pp_enabled_extension_names, ci.enabled_extension_count as usize).to_vec()
    } else {
        Vec::new()
    };
    for extra in &state.desired_exts {
        let name = extra.to_str().unwrap_or("");
        if supported.iter().any(|s| s == name)
            && !exts
                .iter()
                .any(|&p| !p.is_null() && CStr::from_ptr(p).to_bytes() == extra.as_bytes())
        {
            exts.push(extra.as_ptr());
        }
    }
    ci.enabled_extension_count = exts.len() as u32;
    ci.pp_enabled_extension_names = if exts.is_empty() { ptr::null() } else { exts.as_ptr() };
    let mut dev: VkDevice = ptr::null_mut();
    if (state.create_device)(gpu, &ci, ptr::null(), &mut dev) == VK_SUCCESS {
        state.enabled = exts
            .iter()
            .filter(|p| !p.is_null())
            .map(|&p| CStr::from_ptr(p).to_string_lossy().into_owned())
            .collect();
        dev
    } else {
        ptr::null_mut()
    }
}

unsafe fn enumerate_instance_extensions(
    enum_fn: unsafe extern "C" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult,
) -> Vec<String> {
    let mut count = 0u32;
    if enum_fn(ptr::null(), &mut count, ptr::null_mut()) != VK_SUCCESS || count == 0 {
        return Vec::new();
    }
    let mut props: Vec<VkExtensionProperties> = vec![std::mem::zeroed(); count as usize];
    if enum_fn(ptr::null(), &mut count, props.as_mut_ptr()) != VK_SUCCESS {
        return Vec::new();
    }
    props[..count as usize]
        .iter()
        .map(|p| CStr::from_ptr(p.extension_name.as_ptr()).to_string_lossy().into_owned())
        .collect()
}

unsafe fn enumerate_device_extensions(
    enum_fn: unsafe extern "C" fn(VkPhysicalDevice, *const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult,
    gpu: VkPhysicalDevice,
) -> Vec<String> {
    let mut count = 0u32;
    if enum_fn(gpu, ptr::null(), &mut count, ptr::null_mut()) != VK_SUCCESS || count == 0 {
        return Vec::new();
    }
    let mut props: Vec<VkExtensionProperties> = vec![std::mem::zeroed(); count as usize];
    if enum_fn(gpu, ptr::null(), &mut count, props.as_mut_ptr()) != VK_SUCCESS {
        return Vec::new();
    }
    props[..count as usize]
        .iter()
        .map(|p| CStr::from_ptr(p.extension_name.as_ptr()).to_string_lossy().into_owned())
        .collect()
}

const AHB_EXTENSION: &str = "VK_ANDROID_external_memory_android_hardware_buffer";
const FOREIGN_QUEUE_EXTENSION: &str = "VK_EXT_queue_family_foreign";

/// Device extensions to ask for zero-copy Android AHardwareBuffer export (filtered per physical device). Zero-copy
/// hands every frame to GLES through the foreign queue family, so without that extension nothing is asked for.
fn desired_ahb_extensions(supported: &[String]) -> Vec<CString> {
    let has = |name: &str| supported.iter().any(|s| s == name);
    if !has(AHB_EXTENSION) || !has(FOREIGN_QUEUE_EXTENSION) {
        return Vec::new();
    }
    [
        AHB_EXTENSION,
        "VK_KHR_external_memory",
        FOREIGN_QUEUE_EXTENSION,
        "VK_KHR_dedicated_allocation",
        "VK_KHR_get_memory_requirements2",
        "VK_KHR_sampler_ycbcr_conversion",
        "VK_KHR_bind_memory2",
        "VK_KHR_maintenance1",
    ]
    .into_iter()
    .filter(|&ext| has(ext))
    .map(|ext| CString::new(ext).unwrap())
    .collect()
}

/// Whether the running device can share frames with GLES without a copy: the AHardwareBuffer import and the foreign
/// queue family must both be enabled on it (not merely supported). Returns (zero-copy, foreign queue family).
fn zero_copy_enabled(enabled: &[String]) -> (bool, bool) {
    let has = |name: &str| enabled.iter().any(|s| s == name);
    let foreign = has(FOREIGN_QUEUE_EXTENSION);
    (has(AHB_EXTENSION) && foreign, foreign)
}

// ---- VulkanContext: owns the Vulkan instance/device/bridge + Activity GLES interop objects ---------

/// A GLES texture that is deleted unless `keep` hands it over.
struct GlTextureGuard<'a> {
    gl: &'a glow::Context,
    texture: Option<glow::Texture>,
}

impl GlTextureGuard<'_> {
    fn keep(mut self) -> Option<glow::Texture> {
        self.texture.take()
    }
}

impl Drop for GlTextureGuard<'_> {
    fn drop(&mut self) {
        if let Some(texture) = self.texture.take() {
            unsafe { self.gl.delete_texture(texture) };
        }
    }
}

/// A GLES framebuffer that is deleted unless `keep` hands it over.
struct GlFramebufferGuard<'a> {
    gl: &'a glow::Context,
    fbo: Option<glow::Framebuffer>,
}

impl GlFramebufferGuard<'_> {
    fn keep(mut self) -> Option<glow::Framebuffer> {
        self.fbo.take()
    }
}

impl Drop for GlFramebufferGuard<'_> {
    fn drop(&mut self) {
        if let Some(fbo) = self.fbo.take() {
            unsafe { self.gl.delete_framebuffer(fbo) };
        }
    }
}

/// An EGLImage that is destroyed unless `keep` hands it over.
#[cfg(target_os = "android")]
struct EglImageGuard<'a> {
    api: &'a AhbApi,
    display: *mut c_void,
    image: *mut c_void,
}

#[cfg(target_os = "android")]
impl EglImageGuard<'_> {
    fn keep(mut self) -> *mut c_void {
        std::mem::replace(&mut self.image, ptr::null_mut())
    }
}

#[cfg(target_os = "android")]
impl Drop for EglImageGuard<'_> {
    fn drop(&mut self) {
        if !self.image.is_null() {
            unsafe { (self.api.egl_destroy_image)(self.display, self.image) };
        }
    }
}

#[derive(Clone, Copy)]
struct MipCrop {
    texture: glow::Texture,
    fbo: glow::Framebuffer,
    size: (u32, u32),
    serial: u64,
}

/// What the renderer made while it was being built. A core that boots on a thread of its own may already use it, so a start of
/// one that fails leaves it as it is (`FirstContext::watched`); the process ends then.
struct Building<T> {
    made: Option<T>,
    stays: bool,
}

impl<T> Building<T> {
    fn done(mut self) -> Option<T> {
        self.made.take()
    }
}

impl<T> Drop for Building<T> {
    fn drop(&mut self) {
        if self.stays {
            std::mem::forget(self.made.take());
        }
    }
}

pub struct VulkanContext {
    _lib: Option<libloading::Library>,
    instance: VkInstance,
    surface: VkSurfaceKHR,
    #[cfg(target_os = "android")]
    _dummy_reader: Option<DummyImageReader>,
    cmd_pool: VkCommandPool,
    shared: Box<SharedVulkan>,
    _interface: Box<RetroHwRenderInterfaceVulkan>,
    #[allow(dead_code)]
    egl_display: *mut c_void,
    /// The EGL context generation (`super::egl_generation`) the GL and EGL objects below were made in.
    egl_generation: u32,
    gl: glow::Context,
    bottom_left: bool,
    lifecycle: LifecycleGuard,
    serial: Cell<u64>,
    captures: Cell<u64>,
    last_presented_slot: Cell<Option<usize>>,
    sampled_fences: [Cell<Option<glow::Fence>>; SYNC_SLOTS],
    mip_crop: Cell<Option<MipCrop>>,
    read_fbo: Cell<Option<glow::Framebuffer>>,
    last_cpu: std::cell::RefCell<Option<(u64, crate::libretro::Frame)>>,
}

impl VulkanContext {
    /// `first`: the right to the core's first `context_reset`; the calls that make its instance and device belong to it.
    pub fn create(
        bottom_left: bool,
        reset_cb: Option<Callback>,
        destroy_cb: Option<Callback>,
        negotiation: Option<Negotiation>,
        first: FirstContext,
    ) -> Result<Self, String> {
        let (lib, gipa) = load_vulkan_library().ok_or_else(|| "Vulkan loader (libvulkan.so) unavailable".to_string())?;
        Self::create_with(Some(lib), gipa, bottom_left, reset_cb, destroy_cb, negotiation, first)
    }

    fn create_with(
        lib: Option<libloading::Library>,
        gipa: PfnVkGetInstanceProcAddr,
        bottom_left: bool,
        reset_cb: Option<Callback>,
        destroy_cb: Option<Callback>,
        negotiation: Option<Negotiation>,
        first: FirstContext,
    ) -> Result<Self, String> {
        // Nothing the core may have a thread in is taken down after a failure.
        let stays = first.watched();
        let ended = |e: CoreEnded| e.to_string();
        let lib = Building { made: lib, stays };
        unsafe {
            let create_inst: unsafe extern "C" fn(*const VkInstanceCreateInfo, *const c_void, *mut VkInstance) -> VkResult =
                proc_instance(gipa, ptr::null_mut(), c"vkCreateInstance")
                    .ok_or_else(|| "vkCreateInstance missing".to_string())?;
            let enum_inst_ext: Option<unsafe extern "C" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult> =
                proc_instance(gipa, ptr::null_mut(), c"vkEnumerateInstanceExtensionProperties");
            let enum_inst_ver: Option<unsafe extern "C" fn(*mut u32) -> VkResult> =
                proc_instance(gipa, ptr::null_mut(), c"vkEnumerateInstanceVersion");

            let mut loader_version = VK_API_VERSION_1_0;
            if let Some(f) = enum_inst_ver {
                let mut v = 0u32;
                if f(&mut v) == VK_SUCCESS && v >= VK_API_VERSION_1_1 {
                    loader_version = v;
                }
            }

            let core_app = negotiation
                .and_then(|n| n.get_application_info)
                .map(|f| first.step(|| f()))
                .transpose()
                .map_err(ended)?
                .filter(|p| !p.is_null())
                .map(|p| *p);
            let mut app = core_app.unwrap_or(VkApplicationInfo {
                s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
                p_next: ptr::null(),
                p_application_name: c"pocket-ui".as_ptr(),
                application_version: 1,
                p_engine_name: c"pocket-core".as_ptr(),
                engine_version: 1,
                api_version: VK_API_VERSION_1_1.min(loader_version),
            });
            if app.api_version < VK_API_VERSION_1_1 && loader_version >= VK_API_VERSION_1_1 {
                app.api_version = VK_API_VERSION_1_1;
            } else if app.api_version > loader_version {
                app.api_version = loader_version;
            }

            let supported_inst_exts = enum_inst_ext
                .map(|f| enumerate_instance_extensions(f))
                .unwrap_or_default();
            let has_inst_ext = |name: &str| supported_inst_exts.iter().any(|s| s == name);
            let use_headless_surface = has_inst_ext("VK_KHR_surface") && has_inst_ext("VK_EXT_headless_surface");
            #[cfg(target_os = "android")]
            let use_android_surface = has_inst_ext("VK_KHR_surface") && has_inst_ext("VK_KHR_android_surface");
            #[cfg(not(target_os = "android"))]
            let use_android_surface = false;

            let mut inst_ext_names: Vec<CString> = Vec::new();
            if use_headless_surface || use_android_surface {
                inst_ext_names.push(CString::new("VK_KHR_surface").unwrap());
            }
            if use_headless_surface {
                inst_ext_names.push(CString::new("VK_EXT_headless_surface").unwrap());
            }
            if use_android_surface {
                inst_ext_names.push(CString::new("VK_KHR_android_surface").unwrap());
            }
            for ext in ["VK_KHR_get_physical_device_properties2", "VK_KHR_external_memory_capabilities"] {
                if has_inst_ext(ext) {
                    inst_ext_names.push(CString::new(ext).unwrap());
                }
            }

            let instance_created_by_core = negotiation.and_then(|n| n.create_instance).is_some();
            let instance: VkInstance = if let Some(create_fn) = negotiation.and_then(|n| n.create_instance) {
                let mut wrapper_state = InstanceWrapperState {
                    create_instance: create_inst,
                    extra_exts: inst_ext_names.clone(),
                };
                let inst = first
                    .step(|| create_fn(gipa, &app, create_instance_wrapper, (&mut wrapper_state as *mut InstanceWrapperState).cast()))
                    .map_err(ended)?;
                if inst.is_null() {
                    return Err("Core Vulkan create_instance failed".into());
                }
                inst
            } else {
                let ptrs: Vec<*const c_char> = inst_ext_names.iter().map(|s| s.as_ptr()).collect();
                let ci = VkInstanceCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    p_application_info: &app,
                    enabled_layer_count: 0,
                    pp_enabled_layer_names: ptr::null(),
                    enabled_extension_count: ptrs.len() as u32,
                    pp_enabled_extension_names: if ptrs.is_empty() { ptr::null() } else { ptrs.as_ptr() },
                };
                let mut inst: VkInstance = ptr::null_mut();
                let res = create_inst(&ci, ptr::null(), &mut inst);
                if res != VK_SUCCESS || inst.is_null() {
                    return Err(format!("vkCreateInstance failed ({res})"));
                }
                inst
            };

            // The negotiation's destroy_device also frees what the core made in create_instance (v2), so it runs before
            // the instance goes whenever the core made the instance or the device.
            let destroy_device_cb = negotiation.and_then(|n| n.destroy_device);
            let core_cleanup = || {
                if let Some(dd) = destroy_device_cb.filter(|_| !stays) {
                    dd();
                }
            };
            let destroy_instance: unsafe extern "C" fn(VkInstance, *const c_void) =
                match proc_instance(gipa, instance, c"vkDestroyInstance") {
                    Some(f) => f,
                    None => {
                        if instance_created_by_core {
                            core_cleanup();
                        }
                        return Err("vkDestroyInstance missing".to_string());
                    }
                };
            let destroy_surface_khr: Option<unsafe extern "C" fn(VkInstance, VkSurfaceKHR, *const c_void)> =
                proc_instance(gipa, instance, c"vkDestroySurfaceKHR");

            // Create an offscreen VkSurfaceKHR (never colliding with the Activity's EGL surface) so legacy
            // Vulkan cores such as PPSSPP can query real driver surface capabilities without failing.
            let mut surface: VkSurfaceKHR = VK_NULL_HANDLE;
            #[cfg(target_os = "android")]
            let mut dummy_reader: Building<DummyImageReader> = Building { made: None, stays };
            if use_headless_surface {
                if let Some(create_headless) = proc_instance::<
                    unsafe extern "C" fn(VkInstance, *const VkHeadlessSurfaceCreateInfoEXT, *const c_void, *mut VkSurfaceKHR) -> VkResult,
                >(gipa, instance, c"vkCreateHeadlessSurfaceEXT")
                {
                    let info = VkHeadlessSurfaceCreateInfoEXT {
                        s_type: VK_STRUCTURE_TYPE_HEADLESS_SURFACE_CREATE_INFO_EXT,
                        p_next: ptr::null(),
                        flags: 0,
                    };
                    let _ = create_headless(instance, &info, ptr::null(), &mut surface);
                }
            }
            #[cfg(target_os = "android")]
            if surface == VK_NULL_HANDLE && use_android_surface {
                if let Some(create_android) = proc_instance::<
                    unsafe extern "C" fn(VkInstance, *const VkAndroidSurfaceCreateInfoKHR, *const c_void, *mut VkSurfaceKHR) -> VkResult,
                >(gipa, instance, c"vkCreateAndroidSurfaceKHR")
                {
                    if let Some((reader, window)) = DummyImageReader::create() {
                        let info = VkAndroidSurfaceCreateInfoKHR {
                            s_type: VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR,
                            p_next: ptr::null(),
                            flags: 0,
                            window,
                        };
                        if create_android(instance, &info, ptr::null(), &mut surface) == VK_SUCCESS {
                            dummy_reader.made = Some(reader);
                        }
                    }
                }
            }

            let destroy_surface_and_instance = |surface: VkSurfaceKHR| {
                if stays {
                    return;
                }
                if surface != VK_NULL_HANDLE {
                    if let Some(ds) = destroy_surface_khr {
                        ds(instance, surface, ptr::null());
                    }
                }
                destroy_instance(instance, ptr::null());
            };
            let cleanup_instance = |surface: VkSurfaceKHR| {
                if instance_created_by_core {
                    core_cleanup();
                }
                destroy_surface_and_instance(surface);
            };

            let enum_phys: unsafe extern "C" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult =
                match proc_instance(gipa, instance, c"vkEnumeratePhysicalDevices") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkEnumeratePhysicalDevices missing".into());
                    }
                };
            let get_props: unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties) =
                match proc_instance(gipa, instance, c"vkGetPhysicalDeviceProperties") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkGetPhysicalDeviceProperties missing".into());
                    }
                };
            let get_mem_props: unsafe extern "C" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties) =
                match proc_instance(gipa, instance, c"vkGetPhysicalDeviceMemoryProperties") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkGetPhysicalDeviceMemoryProperties missing".into());
                    }
                };
            let get_queues: unsafe extern "C" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties) =
                match proc_instance(gipa, instance, c"vkGetPhysicalDeviceQueueFamilyProperties") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkGetPhysicalDeviceQueueFamilyProperties missing".into());
                    }
                };
            let enum_dev_exts: unsafe extern "C" fn(VkPhysicalDevice, *const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult =
                match proc_instance(gipa, instance, c"vkEnumerateDeviceExtensionProperties") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkEnumerateDeviceExtensionProperties missing".into());
                    }
                };
            let create_dev: unsafe extern "C" fn(VkPhysicalDevice, *const VkDeviceCreateInfo, *const c_void, *mut VkDevice) -> VkResult =
                match proc_instance(gipa, instance, c"vkCreateDevice") {
                    Some(f) => f,
                    None => {
                        cleanup_instance(surface);
                        return Err("vkCreateDevice missing".into());
                    }
                };
            let gdpa: PfnVkGetDeviceProcAddr = match proc_instance(gipa, instance, c"vkGetDeviceProcAddr") {
                Some(f) => f,
                None => {
                    cleanup_instance(surface);
                    return Err("vkGetDeviceProcAddr missing".into());
                }
            };

            let mut gpu_count = 0u32;
            if enum_phys(instance, &mut gpu_count, ptr::null_mut()) != VK_SUCCESS || gpu_count == 0 {
                cleanup_instance(surface);
                return Err("No Vulkan physical devices available".into());
            }
            let mut gpus = vec![ptr::null_mut(); gpu_count as usize];
            if enum_phys(instance, &mut gpu_count, gpus.as_mut_ptr()) != VK_SUCCESS {
                cleanup_instance(surface);
                return Err("Failed to enumerate Vulkan physical devices".into());
            }

            // Pick the highest-priority hardware GPU with a graphics queue (preferring graphics+compute).
            let mut chosen: Option<(VkPhysicalDevice, u32, i32, String)> = None;
            for &cand in &gpus[..gpu_count as usize] {
                let mut props: VkPhysicalDeviceProperties = std::mem::zeroed();
                get_props(cand, &mut props);
                let mut qcount = 0u32;
                get_queues(cand, &mut qcount, ptr::null_mut());
                if qcount == 0 {
                    continue;
                }
                let mut qprops = vec![VkQueueFamilyProperties::default(); qcount as usize];
                get_queues(cand, &mut qcount, qprops.as_mut_ptr());
                let qfam = qprops[..qcount as usize]
                    .iter()
                    .position(|q| q.queue_count > 0 && (q.queue_flags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) == (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT))
                    .or_else(|| {
                        qprops[..qcount as usize]
                            .iter()
                            .position(|q| q.queue_count > 0 && (q.queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0)
                    });
                let Some(qfam) = qfam else { continue };
                let score = match props.device_type {
                    VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => 4,
                    VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => 3,
                    VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => 2,
                    VK_PHYSICAL_DEVICE_TYPE_CPU => 1,
                    _ => 2,
                };
                if chosen.as_ref().is_none_or(|(_, _, best, _)| score > *best) {
                    let name = CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().into_owned();
                    chosen = Some((cand, qfam as u32, score, name));
                }
            }
            let Some((mut gpu, mut queue_index, _, gpu_name)) = chosen else {
                cleanup_instance(surface);
                return Err("No Vulkan GPU with a graphics queue".into());
            };

            let supported_dev_exts = enumerate_device_extensions(enum_dev_exts, gpu);
            let ahb_ext_names = desired_ahb_extensions(&supported_dev_exts);
            let ahb_ext_strings: Vec<String> = ahb_ext_names.iter().map(|s| s.to_string_lossy().into_owned()).collect();
            // The extensions really enabled on the device that runs (decides zero-copy below).
            let mut enabled_dev_exts: Vec<String> = Vec::new();

            // Negotiate logical VkDevice creation (v2 create_device2 -> v1 create_device -> default).
            let mut retro_ctx = RetroVulkanContext {
                gpu: ptr::null_mut(),
                device: ptr::null_mut(),
                queue: ptr::null_mut(),
                queue_family_index: 0,
                presentation_queue: ptr::null_mut(),
                presentation_queue_family_index: 0,
            };
            let mut device_created_by_core = false;
            if let Some(create2) = negotiation.and_then(|n| n.create_device2) {
                let mut wrapper_state = DeviceWrapperState {
                    create_device: create_dev,
                    enum_dev_exts,
                    desired_exts: ahb_ext_names.clone(),
                    enabled: Vec::new(),
                };
                let mut create = |gpu: VkPhysicalDevice| {
                    first.step(|| {
                        create2(
                            &mut retro_ctx,
                            instance,
                            gpu,
                            surface,
                            gipa,
                            create_device_wrapper,
                            (&mut wrapper_state as *mut DeviceWrapperState).cast(),
                        )
                    })
                };
                let ok = create(gpu).map_err(ended)? || create(ptr::null_mut()).map_err(ended)?;
                if ok && !retro_ctx.device.is_null() && !retro_ctx.queue.is_null() {
                    device_created_by_core = true;
                    // Empty when the core made its device without our wrapper: then CPU staging.
                    enabled_dev_exts = std::mem::take(&mut wrapper_state.enabled);
                }
            } else if let Some(create1) = negotiation.and_then(|n| n.create_device) {
                let ext_ptrs: Vec<*const c_char> = ahb_ext_names.iter().map(|s| s.as_ptr()).collect();
                // Always pass a non-null zeroed VkPhysicalDeviceFeatures (some cores such as PPSSPP dereference it).
                let required_features = VkPhysicalDeviceFeatures::default();
                let mut create = |retro_ctx: &mut RetroVulkanContext, exts: &[*const c_char]| {
                    first.step(|| {
                        create1(
                            retro_ctx,
                            instance,
                            gpu,
                            surface,
                            gipa,
                            if exts.is_empty() { ptr::null() } else { exts.as_ptr() },
                            exts.len() as c_uint,
                            ptr::null(),
                            0,
                            &required_features,
                        )
                    })
                };
                let mut ok = create(&mut retro_ctx, &ext_ptrs).map_err(ended)?;
                let with_exts = ok && !retro_ctx.device.is_null() && !retro_ctx.queue.is_null();
                if with_exts {
                    // A v1 core must enable the required extensions it accepts.
                    enabled_dev_exts = ahb_ext_strings.clone();
                }
                if !with_exts && !ext_ptrs.is_empty() {
                    // Retry without AHB extensions so cores still keep their own features via CPU staging.
                    ok = create(&mut retro_ctx, &[]).map_err(ended)?;
                }
                if ok && !retro_ctx.device.is_null() && !retro_ctx.queue.is_null() {
                    device_created_by_core = true;
                }
            }

            let (device, queue) = if device_created_by_core {
                if !retro_ctx.gpu.is_null() && retro_ctx.gpu != gpu {
                    gpu = retro_ctx.gpu;
                    let exts = enumerate_device_extensions(enum_dev_exts, gpu);
                    enabled_dev_exts.retain(|e| exts.contains(e));
                }
                queue_index = retro_ctx.queue_family_index;
                (retro_ctx.device, retro_ctx.queue)
            } else {
                let prio = 1.0f32;
                let qci = VkDeviceQueueCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    queue_family_index: queue_index,
                    queue_count: 1,
                    p_queue_priorities: &prio,
                };
                let ext_ptrs: Vec<*const c_char> = ahb_ext_names.iter().map(|s| s.as_ptr()).collect();
                let dci = VkDeviceCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    queue_create_info_count: 1,
                    p_queue_create_infos: &qci,
                    enabled_layer_count: 0,
                    pp_enabled_layer_names: ptr::null(),
                    enabled_extension_count: ext_ptrs.len() as u32,
                    pp_enabled_extension_names: if ext_ptrs.is_empty() { ptr::null() } else { ext_ptrs.as_ptr() },
                    p_enabled_features: ptr::null(),
                };
                let mut dev: VkDevice = ptr::null_mut();
                let res = create_dev(gpu, &dci, ptr::null(), &mut dev);
                if res != VK_SUCCESS || dev.is_null() {
                    cleanup_instance(surface);
                    return Err(format!("vkCreateDevice failed ({res})"));
                }
                let get_queue: unsafe extern "C" fn(VkDevice, u32, u32, *mut VkQueue) =
                    match proc_device(gdpa, dev, c"vkGetDeviceQueue") {
                        Some(f) => f,
                        None => {
                            if let Some(dd) = proc_device::<unsafe extern "C" fn(VkDevice, *const c_void)>(gdpa, dev, c"vkDestroyDevice").filter(|_| !stays) {
                                dd(dev, ptr::null());
                            }
                            cleanup_instance(surface);
                            return Err("vkGetDeviceQueue missing".into());
                        }
                    };
                let mut q: VkQueue = ptr::null_mut();
                get_queue(dev, queue_index, 0, &mut q);
                enabled_dev_exts = ahb_ext_strings.clone();
                (dev, q)
            };
            let (has_ahb, has_foreign_queue) = zero_copy_enabled(&enabled_dev_exts);
            let core_resources = instance_created_by_core || device_created_by_core;

            let fail_device = |msg: String| -> Result<Self, String> {
                if stays {
                    return Err(msg);
                }
                if core_resources {
                    core_cleanup();
                }
                if let Some(dd) = proc_device::<unsafe extern "C" fn(VkDevice, *const c_void)>(gdpa, device, c"vkDestroyDevice") {
                    dd(device, ptr::null());
                }
                destroy_surface_and_instance(surface);
                Err(msg)
            };

            macro_rules! dev_fn {
                ($name:literal) => {
                    match proc_device(gdpa, device, $name) {
                        Some(f) => f,
                        None => return fail_device(format!("Missing Vulkan function {:?}", $name)),
                    }
                };
            }

            let fns = VkFns {
                destroy_instance,
                destroy_device: dev_fn!(c"vkDestroyDevice"),
                destroy_surface_khr,
                device_wait_idle: dev_fn!(c"vkDeviceWaitIdle"),
                create_command_pool: dev_fn!(c"vkCreateCommandPool"),
                destroy_command_pool: dev_fn!(c"vkDestroyCommandPool"),
                allocate_command_buffers: dev_fn!(c"vkAllocateCommandBuffers"),
                reset_command_buffer: dev_fn!(c"vkResetCommandBuffer"),
                begin_command_buffer: dev_fn!(c"vkBeginCommandBuffer"),
                end_command_buffer: dev_fn!(c"vkEndCommandBuffer"),
                create_fence: dev_fn!(c"vkCreateFence"),
                destroy_fence: dev_fn!(c"vkDestroyFence"),
                wait_for_fences: dev_fn!(c"vkWaitForFences"),
                reset_fences: dev_fn!(c"vkResetFences"),
                queue_submit: dev_fn!(c"vkQueueSubmit"),
                create_image: dev_fn!(c"vkCreateImage"),
                destroy_image: dev_fn!(c"vkDestroyImage"),
                get_image_memory_requirements: dev_fn!(c"vkGetImageMemoryRequirements"),
                allocate_memory: dev_fn!(c"vkAllocateMemory"),
                free_memory: dev_fn!(c"vkFreeMemory"),
                bind_image_memory: dev_fn!(c"vkBindImageMemory"),
                create_buffer: dev_fn!(c"vkCreateBuffer"),
                destroy_buffer: dev_fn!(c"vkDestroyBuffer"),
                get_buffer_memory_requirements: dev_fn!(c"vkGetBufferMemoryRequirements"),
                bind_buffer_memory: dev_fn!(c"vkBindBufferMemory"),
                map_memory: dev_fn!(c"vkMapMemory"),
                unmap_memory: dev_fn!(c"vkUnmapMemory"),
                invalidate_mapped_memory_ranges: dev_fn!(c"vkInvalidateMappedMemoryRanges"),
                cmd_pipeline_barrier: dev_fn!(c"vkCmdPipelineBarrier"),
                cmd_copy_image: dev_fn!(c"vkCmdCopyImage"),
                cmd_blit_image: dev_fn!(c"vkCmdBlitImage"),
                cmd_copy_image_to_buffer: dev_fn!(c"vkCmdCopyImageToBuffer"),
                #[cfg(target_os = "android")]
                get_ahb_properties: proc_device(gdpa, device, c"vkGetAndroidHardwareBufferPropertiesANDROID"),
            };

            let mut mem_props = VkPhysicalDeviceMemoryProperties::default();
            get_mem_props(gpu, &mut mem_props);

            let cpci = VkCommandPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                queue_family_index: queue_index,
            };
            let mut cmd_pool: VkCommandPool = VK_NULL_HANDLE;
            if (fns.create_command_pool)(device, &cpci, ptr::null(), &mut cmd_pool) != VK_SUCCESS {
                return fail_device("vkCreateCommandPool failed".into());
            }

            let cbai = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: ptr::null(),
                command_pool: cmd_pool,
                level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                command_buffer_count: SYNC_SLOTS as u32,
            };
            let mut cmds = [ptr::null_mut(); SYNC_SLOTS];
            if (fns.allocate_command_buffers)(device, &cbai, cmds.as_mut_ptr()) != VK_SUCCESS {
                (fns.destroy_command_pool)(device, cmd_pool, ptr::null());
                return fail_device("vkAllocateCommandBuffers failed".into());
            }

            let fci = VkFenceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: VK_FENCE_CREATE_SIGNALED_BIT,
            };
            let mut slots: Vec<SyncSlot> = Vec::with_capacity(SYNC_SLOTS);
            for &cmd in &cmds {
                let mut fence: VkFence = VK_NULL_HANDLE;
                if (fns.create_fence)(device, &fci, ptr::null(), &mut fence) != VK_SUCCESS {
                    for s in &slots {
                        (fns.destroy_fence)(device, s.fence, ptr::null());
                    }
                    (fns.destroy_command_pool)(device, cmd_pool, ptr::null());
                    return fail_device("vkCreateFence failed".into());
                }
                let _ = (fns.reset_fences)(device, 1, &fence);
                slots.push(SyncSlot::new(cmd, fence));
            }

            extern "C" {
                fn eglGetCurrentDisplay() -> *mut c_void;
                fn eglGetProcAddress(name: *const c_char) -> *const c_void;
            }
            let egl_display = eglGetCurrentDisplay();
            let gl = glow::Context::from_loader_function_cstr(|n| eglGetProcAddress(n.as_ptr()));
            #[cfg(target_os = "android")]
            let ahb_api = if has_ahb && fns.get_ahb_properties.is_some() && !egl_display.is_null() {
                AhbApi::load(egl_display)
            } else {
                None
            };
            #[cfg(target_os = "android")]
            let ahb_ready = ahb_api.is_some();
            #[cfg(not(target_os = "android"))]
            let ahb_ready = false;

            #[cfg(not(target_os = "android"))]
            let _ = has_ahb;
            let shared = Box::new(SharedVulkan {
                device,
                queue,
                queue_index,
                fns,
                mem_props,
                has_foreign_queue,
                ahb_enabled: AtomicBool::new(ahb_ready),
                lost: AtomicBool::new(false),
                #[cfg(target_os = "android")]
                ahb_api,
                queue_lock: QueueLock::new(),
                state: Mutex::new(FrameState {
                    sync_index: 0,
                    last_submitted_slot: None,
                    pending_image: None,
                    wait_semaphores: Vec::new(),
                    cmd_buffers: Vec::new(),
                    signal_semaphore: VK_NULL_HANDLE,
                    slots,
                }),
                stop_session: || super::stop_lost_vulkan_device(),
            });
            let shared_ptr: *mut SharedVulkan = &*shared as *const SharedVulkan as *mut SharedVulkan;

            let interface = Box::new(RetroHwRenderInterfaceVulkan {
                interface_type: HW_RENDER_INTERFACE_VULKAN,
                interface_version: HW_RENDER_INTERFACE_VULKAN_VERSION,
                handle: shared_ptr.cast(),
                instance,
                gpu,
                device,
                get_device_proc_addr: gdpa,
                get_instance_proc_addr: gipa,
                queue,
                queue_index,
                set_image: cb_set_image,
                get_sync_index: cb_get_sync_index,
                get_sync_index_mask: cb_get_sync_index_mask,
                set_command_buffers: cb_set_command_buffers,
                wait_sync_index: cb_wait_sync_index,
                lock_queue: cb_lock_queue,
                unlock_queue: cb_unlock_queue,
                set_signal_semaphore: cb_set_signal_semaphore,
            });
            let iface_ptr: *mut RetroHwRenderInterfaceVulkan =
                &*interface as *const RetroHwRenderInterfaceVulkan as *mut RetroHwRenderInterfaceVulkan;

            ACTIVE_SHARED.store(shared_ptr, Ordering::Release);
            ACTIVE_INTERFACE.store(iface_ptr, Ordering::Release);

            super::clear_shutdown_requested();
            let lifecycle = match LifecycleGuard::start(first, reset_cb, destroy_cb, destroy_device_cb, core_resources) {
                Ok(l) => l,
                Err(e) => {
                    // Only a core with a thread of its own ends here, and that may be in any of it.
                    std::mem::forget((shared, interface));
                    return Err(e.to_string());
                }
            };

            let ctx = Self {
                _lib: lib.done(),
                instance,
                surface,
                #[cfg(target_os = "android")]
                _dummy_reader: dummy_reader.done(),
                cmd_pool,
                shared,
                _interface: interface,
                egl_display,
                egl_generation: super::egl_generation(),
                gl,
                bottom_left,
                lifecycle,
                serial: Cell::new(0),
                captures: Cell::new(0),
                last_presented_slot: Cell::new(None),
                sampled_fences: [const { Cell::new(None) }; SYNC_SLOTS],
                mip_crop: Cell::new(None),
                read_fbo: Cell::new(None),
                last_cpu: std::cell::RefCell::new(None),
            };
            if super::shutdown_requested() || ctx.shared.is_lost() {
                if stays { std::mem::forget(ctx) } else { drop(ctx) }
                return Err("Vulkan context_reset failed".into());
            }

            eprintln!(
                "Android core Vulkan renderer: {gpu_name} ({})",
                if ahb_ready { "AHardwareBuffer zero-copy" } else { "CPU staging fallback" }
            );

            Ok(ctx)
        }
    }

    /// Waits on the GLES sampling fence of the next Vulkan sync slot before the core renders into it.
    /// Must be called on the Activity's EGL thread.
    pub fn wait_next_slot_sampled(&self) {
        if !self.shared() {
            return;
        }
        let next = self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).sync_index;
        if let Some(fence) = self.sampled_fences[next].take() {
            unsafe {
                let wait = self.gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, FENCE_TIMEOUT_NS as i32);
                self.gl.delete_sync(fence);
                if wait == glow::TIMEOUT_EXPIRED || wait == glow::WAIT_FAILED {
                    self.gl.finish();
                }
            }
        }
    }

    pub fn shared(&self) -> bool {
        self.shared.ahb_enabled.load(Ordering::Relaxed)
    }

    /// The Vulkan device was lost (or a frame fence hung): the session can't go on.
    pub fn device_lost(&self) -> bool {
        self.shared.is_lost()
    }

    pub fn use_cpu_capture(&self) {
        self.shared.ahb_enabled.store(false, Ordering::Relaxed);
    }

    pub fn captures(&self) -> u64 {
        self.captures.get()
    }

    pub fn renderer_label(&self) -> &'static str {
        if self.shared() {
            "Vulkan (AHardwareBuffer zero-copy)"
        } else {
            "Vulkan (CPU staging fallback)"
        }
    }

    /// Consumes the latest Vulkan frame submitted during `video_refresh`.
    /// Must be called on the Activity's EGL thread (with the frontend GLES context current).
    pub fn picture(&self, expected_size: (u32, u32)) -> Option<Picture> {
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let idx = st.last_submitted_slot?;
        if !self.shared.wait_slot_locked(&mut st.slots[idx]) {
            return None;
        }
        let slot = &mut st.slots[idx];
        let (width, height) = if slot.size.0 > 0 && slot.size.1 > 0 { slot.size } else { expected_size };
        if width == 0 || height == 0 {
            return None;
        }
        let serial = self.serial.get() + 1;
        self.serial.set(serial);

        #[cfg(target_os = "android")]
        if slot.used_ahb && self.shared() {
            if let Some(tex) = self.bind_ahb_to_gles(&mut slot.ahb) {
                self.last_presented_slot.set(Some(idx));
                return Some(Picture {
                    texture: tex,
                    size: (width, height),
                    bottom_left: self.bottom_left,
                    texture_size: (width, height),
                    serial,
                });
            }
            // EGLImage import failed: switch to CPU staging cleanly for subsequent frames.
            self.shared.ahb_enabled.store(false, Ordering::Relaxed);
            return None;
        }

        // CPU staging path: read pixels out of mapped Vulkan staging buffer.
        if let Some(frame) = self.read_staging_slot(slot, width, height) {
            *self.last_cpu.borrow_mut() = Some((serial, frame));
            return Some(Picture {
                texture: glow::NativeTexture(NonZeroU32::MIN),
                size: (width, height),
                bottom_left: self.bottom_left,
                texture_size: (width, height),
                serial,
            });
        }
        None
    }

    #[cfg(target_os = "android")]
    fn bind_ahb_to_gles(&self, target: &mut AhbTarget) -> Option<glow::Texture> {
        let api = self.shared.ahb_api.as_ref()?;
        if target.ahb.is_null() || self.egl_display.is_null() {
            return None;
        }
        if !target.egl_dirty {
            if let Some(tex) = target.gl_texture {
                return Some(tex);
            }
        }
        unsafe {
            if !target.egl_image.is_null() {
                (api.egl_destroy_image)(self.egl_display, target.egl_image);
                target.egl_image = ptr::null_mut();
            }
            let client = (api.egl_get_native_client_buffer)(target.ahb);
            if client.is_null() {
                return None;
            }
            let attrs = [EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE];
            // Owned by guards until the import fully succeeded: any failure below frees what was made here.
            let egl_image = EglImageGuard {
                api,
                display: self.egl_display,
                image: (api.egl_create_image)(self.egl_display, ptr::null_mut(), EGL_NATIVE_BUFFER_ANDROID, client, attrs.as_ptr()),
            };
            if egl_image.image.is_null() {
                return None;
            }
            let new_texture = match target.gl_texture {
                Some(_) => None,
                None => Some(GlTextureGuard { gl: &self.gl, texture: Some(self.gl.create_texture().ok()?) }),
            };
            let tex = target.gl_texture.or_else(|| new_texture.as_ref().and_then(|g| g.texture))?;
            let prev = self.gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            self.gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            (api.gl_egl_image_target_texture_2d)(glow::TEXTURE_2D, egl_image.image);
            let err = self.gl.get_error();
            self.gl.bind_texture(glow::TEXTURE_2D, NonZeroU32::new(prev as u32).map(glow::NativeTexture));
            if err != glow::NO_ERROR {
                return None;
            }
            target.egl_image = egl_image.keep();
            if let Some(guard) = new_texture {
                target.gl_texture = guard.keep();
            }
            target.egl_dirty = false;
            Some(tex)
        }
    }

    fn read_staging_slot(&self, slot: &SyncSlot, width: u32, height: u32) -> Option<crate::libretro::Frame> {
        self.shared.read_staging(slot, width, height, self.bottom_left)
    }

    /// Copies the AHB-backed EGLImage texture into a regular mipmap-capable GLES texture when CRT or
    /// SoftGlow effects request mipmaps (EGLImage textures do not allow direct `glGenerateMipmap`).
    pub fn picture_for_mipmaps(&self, picture: Picture) -> Option<Picture> {
        if !self.shared() {
            return None;
        }
        let gl = &self.gl;
        let existing = match self.mip_crop.get() {
            Some(c) if c.serial == picture.serial => {
                return Some(Picture { texture: c.texture, texture_size: c.size, ..picture });
            }
            other => other,
        };
        // Newly created GL objects stay with guards until the copy succeeds, so any failure frees them immediately.
        let mut new_texture = None;
        let mut new_fbo = None;
        let (texture, fbo, prev_size) = match existing {
            Some(c) => (c.texture, c.fbo, c.size),
            None => unsafe {
                let t = GlTextureGuard { gl, texture: Some(gl.create_texture().ok()?) };
                let f = GlFramebufferGuard { gl, fbo: Some(gl.create_framebuffer().ok()?) };
                let ids = (t.texture?, f.fbo?, (0, 0));
                new_texture = Some(t);
                new_fbo = Some(f);
                ids
            },
        };
        unsafe {
            let old_read = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
            let old_tex = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(picture.texture), 0);
            let complete = gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            let ok = if complete {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                let (w, h) = (picture.size.0 as i32, picture.size.1 as i32);
                if prev_size != picture.size {
                    gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8, 0, 0, w, h, 0);
                } else {
                    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
                }
                gl.get_error() == glow::NO_ERROR
            } else {
                false
            };
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, NonZeroU32::new(old_read as u32).map(glow::NativeFramebuffer));
            gl.bind_texture(glow::TEXTURE_2D, NonZeroU32::new(old_tex as u32).map(glow::NativeTexture));
            if !ok {
                if let Some(mut crop) = existing {
                    // The texture's size is unknown after a failed copy: the next call allocates it again.
                    crop.size = (0, 0);
                    crop.serial = 0;
                    self.mip_crop.set(Some(crop));
                }
                return None;
            }
        }
        let committed_tex = match new_texture {
            Some(guard) => guard.keep()?,
            None => texture,
        };
        let committed_fbo = match new_fbo {
            Some(guard) => guard.keep()?,
            None => fbo,
        };
        let crop = MipCrop { texture: committed_tex, fbo: committed_fbo, size: picture.size, serial: picture.serial };
        self.mip_crop.set(Some(crop));
        Some(Picture { texture: crop.texture, texture_size: crop.size, ..picture })
    }

    /// Called on the Activity GLES context after the frame texture was sampled.
    /// Inserts a GLES sync fence on the sampled slot so Vulkan never overwrites an AHB still in flight.
    pub fn after_sampling(&self) {
        if !self.shared() {
            return;
        }
        unsafe {
            if let Some(slot) = self.last_presented_slot.get() {
                if let Some(old) = self.sampled_fences[slot].take() {
                    self.gl.delete_sync(old);
                }
                match super::created_fence(self.gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)) {
                    Some(fence) => {
                        self.gl.flush();
                        self.sampled_fences[slot].set(Some(fence));
                    }
                    None => self.gl.finish(),
                }
            } else {
                self.gl.flush();
            }
        }
    }

    /// Reads the latest frame on demand (screenshots, pause menu, Picture preview, or CPU staging fallback).
    pub fn capture(&self, picture: Picture) -> crate::libretro::Frame {
        self.captures.set(self.captures.get() + 1);
        if let Some((serial, frame)) = self.last_cpu.borrow().as_ref() {
            if *serial == picture.serial {
                return frame.clone();
            }
        }
        let (width, height) = picture.size;
        let mut data = vec![0u8; width as usize * height as usize * 4];
        if self.shared() && width > 0 && height > 0 {
            unsafe {
                let fbo = match self.read_fbo.get() {
                    Some(f) => Some(f),
                    None => {
                        let f = self.gl.create_framebuffer().ok();
                        self.read_fbo.set(f);
                        f
                    }
                };
                if let Some(fbo) = fbo {
                    let old_read = self.gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
                    let old_pack = self.gl.get_parameter_i32(glow::PIXEL_PACK_BUFFER_BINDING);
                    let packing = [glow::PACK_ALIGNMENT, glow::PACK_ROW_LENGTH, glow::PACK_SKIP_ROWS, glow::PACK_SKIP_PIXELS]
                        .map(|p| (p, self.gl.get_parameter_i32(p)));
                    self.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
                    self.gl.framebuffer_texture_2d(
                        glow::READ_FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(picture.texture),
                        0,
                    );
                    if self.gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE {
                        self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                        for (p, _) in packing {
                            self.gl.pixel_store_i32(p, if p == glow::PACK_ALIGNMENT { 1 } else { 0 });
                        }
                        self.gl.read_pixels(
                            0,
                            0,
                            width as i32,
                            height as i32,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelPackData::Slice(&mut data),
                        );
                        for (p, v) in packing {
                            self.gl.pixel_store_i32(p, v);
                        }
                        self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, NonZeroU32::new(old_pack as u32).map(glow::NativeBuffer));
                    }
                    self.gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
                    self.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, NonZeroU32::new(old_read as u32).map(glow::NativeFramebuffer));
                }
            }
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            if picture.bottom_left {
                flip_rows(&mut data, width as usize * 4, height as usize);
            }
        }
        crate::libretro::Frame {
            width,
            height,
            pitch: width as usize * 4,
            format: crate::libretro::PIXEL_XRGB8888,
            data,
        }
    }

    /// Drains GPU work, invokes the core's `context_destroy` and the negotiation's `destroy_device` (when the core made
    /// the instance or the device) while the core library and Vulkan device are still alive, and unpublishes the global
    /// interface pointer.
    pub fn destroy_callback(&mut self) {
        let shared = &self.shared;
        let ran = self.lifecycle.destroy_callback(|| {
            let _q = shared.queue_lock.lock();
            shared.wait_device_idle("teardown");
        });
        if ran {
            ACTIVE_INTERFACE.store(ptr::null_mut(), Ordering::Release);
            ACTIVE_SHARED.store(ptr::null_mut(), Ordering::Release);
        }
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        self.destroy_callback();
        // GL names and EGL images belong to the frontend's context and display; after Android replaced that context
        // they are left alone (the old context took them with it) while every Vulkan object is still freed.
        let frontend = super::FrontendCleanup::decide(self.egl_generation, super::egl_generation(), frontend_context_current());
        unsafe {
            for cell in &self.sampled_fences {
                if let Some(fence) = cell.take() {
                    if frontend.gl {
                        self.gl.delete_sync(fence);
                    }
                }
            }
            if let Some(crop) = self.mip_crop.take() {
                if frontend.gl {
                    self.gl.delete_framebuffer(crop.fbo);
                    self.gl.delete_texture(crop.texture);
                }
            }
            if let Some(fbo) = self.read_fbo.take() {
                if frontend.gl {
                    self.gl.delete_framebuffer(fbo);
                }
            }
            {
                let _q = self.shared.queue_lock.lock();
                self.shared.wait_device_idle("drop");
            }
            {
                let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                for slot in &mut st.slots {
                    self.shared.free_staging(&mut slot.staging);
                    #[cfg(target_os = "android")]
                    {
                        if !slot.ahb.egl_image.is_null() && !self.egl_display.is_null() && frontend.egl {
                            if let Some(api) = &self.shared.ahb_api {
                                (api.egl_destroy_image)(self.egl_display, slot.ahb.egl_image);
                            }
                        }
                        slot.ahb.egl_image = ptr::null_mut();
                        if let Some(tex) = slot.ahb.gl_texture.take() {
                            if frontend.gl {
                                self.gl.delete_texture(tex);
                            }
                        }
                        self.shared.free_ahb_vk(&mut slot.ahb);
                    }
                    if slot.fence != VK_NULL_HANDLE {
                        (self.shared.fns.destroy_fence)(self.shared.device, slot.fence, ptr::null());
                        slot.fence = VK_NULL_HANDLE;
                    }
                }
            }
            if self.cmd_pool != VK_NULL_HANDLE {
                (self.shared.fns.destroy_command_pool)(self.shared.device, self.cmd_pool, ptr::null());
            }
            (self.shared.fns.destroy_device)(self.shared.device, ptr::null());
            if self.surface != VK_NULL_HANDLE {
                if let Some(ds) = self.shared.fns.destroy_surface_khr {
                    ds(self.instance, self.surface, ptr::null());
                }
            }
            (self.shared.fns.destroy_instance)(self.instance, ptr::null());
        }
    }
}

/// Whether a GL context is current on this thread (the frontend's, which the player keeps current between frames).
#[cfg(target_os = "android")]
fn frontend_context_current() -> bool {
    extern "C" {
        fn eglGetCurrentContext() -> *mut c_void;
    }
    unsafe { !eglGetCurrentContext().is_null() }
}
#[cfg(not(target_os = "android"))]
fn frontend_context_current() -> bool {
    true
}

fn flip_rows(data: &mut [u8], stride: usize, height: usize) {
    for y in 0..height / 2 {
        let (a, b) = data.split_at_mut((height - 1 - y) * stride);
        a[y * stride..(y + 1) * stride].swap_with_slice(&mut b[..stride]);
    }
}

/// The core's side of the Vulkan context: `context_reset` once at the start; on teardown `context_destroy` and then the
/// negotiation's `destroy_device` (v2: it also frees what the core made in `create_instance`), each exactly once, with
/// the GPU drained before and after `context_destroy`.
pub(crate) struct LifecycleGuard {
    initialized: bool,
    /// The core made the instance or the device through the negotiation interface.
    core_resources: bool,
    destroy_cb: Option<Callback>,
    destroy_device_cb: Option<RetroVulkanDestroyDeviceFn>,
}

impl LifecycleGuard {
    /// `context_reset`, for which `first` is the right. An error: the core ended itself, nothing in it may be called again.
    pub fn start(
        first: FirstContext,
        reset_cb: Option<Callback>,
        destroy_cb: Option<Callback>,
        destroy_device_cb: Option<RetroVulkanDestroyDeviceFn>,
        core_resources: bool,
    ) -> Result<Self, CoreEnded> {
        first.start(|| {
            if let Some(reset) = reset_cb {
                unsafe { reset() };
            }
        })?;
        Ok(Self {
            initialized: true,
            core_resources,
            destroy_cb,
            destroy_device_cb,
        })
    }

    /// Returns whether this call tore the context down (only the first one does).
    pub fn destroy_callback(&mut self, mut wait_idle: impl FnMut()) -> bool {
        if !std::mem::replace(&mut self.initialized, false) {
            return false;
        }
        wait_idle();
        if let Some(destroy) = self.destroy_cb {
            unsafe { destroy() };
        }
        wait_idle();
        if self.core_resources {
            if let Some(dd) = self.destroy_device_cb.take() {
                unsafe { dd() };
            }
        }
        true
    }
}

/// The frame bridge against a recording stand-in for the Vulkan driver: what reaches the GPU (fences reset, submits,
/// barriers) and what reaches the player (frames) when fences time out, devices are lost, frames are duped, and the
/// shared image goes back and forth between Vulkan and GLES.
#[cfg(test)]
mod bridge_tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    const SHADER_READ_ONLY: VkImageLayout = 5;
    const CORE_IMAGE: VkImage = 0x500;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Barrier {
        image: VkImage,
        old: VkImageLayout,
        new: VkImageLayout,
        src_q: u32,
        dst_q: u32,
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Call {
        ResetFence(VkFence),
        ResetCmd(usize),
        Submit { cmds: Vec<usize>, waits: Vec<VkSemaphore>, wait_stages: Vec<VkFlags>, signals: Vec<VkSemaphore>, fence: VkFence },
        Image(Barrier),
        HostRead { buffer: VkBuffer, dst_stage: VkFlags, size: VkDeviceSize },
        CopyToBuffer(VkBuffer),
        CopyImage(VkImage),
        Map { offset: VkDeviceSize, size: VkDeviceSize, allocation: VkDeviceSize },
        Invalidate { size: VkDeviceSize },
        Stopped,
    }

    #[derive(Default)]
    struct Gpu {
        calls: Vec<Call>,
        fence_results: VecDeque<VkResult>,
        submit_results: VecDeque<VkResult>,
        wait_idle_result: VkResult,
        invalidate_result: VkResult,
        allocations: Vec<(VkDeviceMemory, Vec<u8>)>,
        next_handle: u64,
        buffer_size: u64,
    }

    thread_local! {
        static GPU: RefCell<Gpu> = RefCell::new(Gpu::default());
    }

    fn gpu<R>(f: impl FnOnce(&mut Gpu) -> R) -> R {
        GPU.with(|g| f(&mut g.borrow_mut()))
    }
    fn log(call: Call) {
        gpu(|g| g.calls.push(call));
    }
    fn take_calls() -> Vec<Call> {
        gpu(|g| std::mem::take(&mut g.calls))
    }
    fn next_handle() -> u64 {
        gpu(|g| {
            g.next_handle += 1;
            0x1000 + g.next_handle
        })
    }
    unsafe fn list<T: Copy>(p: *const T, n: u32) -> Vec<T> {
        if n == 0 || p.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(p, n as usize).to_vec()
        }
    }

    unsafe extern "C" fn destroy_instance(_: VkInstance, _: *const c_void) {}
    unsafe extern "C" fn destroy_device(_: VkDevice, _: *const c_void) {}
    unsafe extern "C" fn device_wait_idle(_: VkDevice) -> VkResult {
        gpu(|g| g.wait_idle_result)
    }
    unsafe extern "C" fn create_command_pool(_: VkDevice, _: *const VkCommandPoolCreateInfo, _: *const c_void, _: *mut VkCommandPool) -> VkResult {
        -1
    }
    unsafe extern "C" fn destroy_command_pool(_: VkDevice, _: VkCommandPool, _: *const c_void) {}
    unsafe extern "C" fn allocate_command_buffers(_: VkDevice, _: *const VkCommandBufferAllocateInfo, _: *mut VkCommandBuffer) -> VkResult {
        -1
    }
    unsafe extern "C" fn reset_command_buffer(cmd: VkCommandBuffer, _: VkFlags) -> VkResult {
        log(Call::ResetCmd(cmd as usize));
        VK_SUCCESS
    }
    unsafe extern "C" fn begin_command_buffer(_: VkCommandBuffer, _: *const VkCommandBufferBeginInfo) -> VkResult {
        VK_SUCCESS
    }
    unsafe extern "C" fn end_command_buffer(_: VkCommandBuffer) -> VkResult {
        VK_SUCCESS
    }
    unsafe extern "C" fn create_fence(_: VkDevice, _: *const VkFenceCreateInfo, _: *const c_void, _: *mut VkFence) -> VkResult {
        -1
    }
    unsafe extern "C" fn destroy_fence(_: VkDevice, _: VkFence, _: *const c_void) {}
    unsafe extern "C" fn wait_for_fences(_: VkDevice, _: u32, _: *const VkFence, _: VkBool32, _: u64) -> VkResult {
        gpu(|g| g.fence_results.pop_front().unwrap_or(VK_SUCCESS))
    }
    unsafe extern "C" fn reset_fences(_: VkDevice, n: u32, fences: *const VkFence) -> VkResult {
        for fence in list(fences, n) {
            log(Call::ResetFence(fence));
        }
        VK_SUCCESS
    }
    unsafe extern "C" fn queue_submit(_: VkQueue, n: u32, infos: *const VkSubmitInfo, fence: VkFence) -> VkResult {
        for i in list(infos, n) {
            log(Call::Submit {
                cmds: list(i.p_command_buffers, i.command_buffer_count).into_iter().map(|c| c as usize).collect(),
                waits: list(i.p_wait_semaphores, i.wait_semaphore_count),
                wait_stages: list(i.p_wait_dst_stage_mask, i.wait_semaphore_count),
                signals: list(i.p_signal_semaphores, i.signal_semaphore_count),
                fence,
            });
        }
        gpu(|g| g.submit_results.pop_front()).unwrap_or(VK_SUCCESS)
    }
    unsafe extern "C" fn create_image(_: VkDevice, _: *const VkImageCreateInfo, _: *const c_void, out: *mut VkImage) -> VkResult {
        *out = next_handle();
        VK_SUCCESS
    }
    unsafe extern "C" fn destroy_image(_: VkDevice, _: VkImage, _: *const c_void) {}
    unsafe extern "C" fn get_image_memory_requirements(_: VkDevice, _: VkImage, r: *mut VkMemoryRequirements) {
        *r = VkMemoryRequirements { size: 1 << 16, alignment: 256, memory_type_bits: 1 };
    }
    unsafe extern "C" fn allocate_memory(_: VkDevice, info: *const VkMemoryAllocateInfo, _: *const c_void, out: *mut VkDeviceMemory) -> VkResult {
        let handle = next_handle();
        gpu(|g| g.allocations.push((handle, vec![0; (*info).allocation_size as usize])));
        *out = handle;
        VK_SUCCESS
    }
    unsafe extern "C" fn free_memory(_: VkDevice, _: VkDeviceMemory, _: *const c_void) {}
    unsafe extern "C" fn bind_image_memory(_: VkDevice, _: VkImage, _: VkDeviceMemory, _: VkDeviceSize) -> VkResult {
        VK_SUCCESS
    }
    unsafe extern "C" fn create_buffer(_: VkDevice, info: *const VkBufferCreateInfo, _: *const c_void, out: *mut VkBuffer) -> VkResult {
        gpu(|g| g.buffer_size = (*info).size);
        *out = next_handle();
        VK_SUCCESS
    }
    unsafe extern "C" fn destroy_buffer(_: VkDevice, _: VkBuffer, _: *const c_void) {}
    unsafe extern "C" fn get_buffer_memory_requirements(_: VkDevice, _: VkBuffer, r: *mut VkMemoryRequirements) {
        // Drivers pad allocations; the padding is where a too-short mapping breaks non-coherent invalidation.
        let size = gpu(|g| g.buffer_size);
        *r = VkMemoryRequirements { size: size + 192, alignment: 256, memory_type_bits: 1 };
    }
    unsafe extern "C" fn bind_buffer_memory(_: VkDevice, _: VkBuffer, _: VkDeviceMemory, _: VkDeviceSize) -> VkResult {
        VK_SUCCESS
    }
    unsafe extern "C" fn map_memory(
        _: VkDevice,
        memory: VkDeviceMemory,
        offset: VkDeviceSize,
        size: VkDeviceSize,
        _: VkFlags,
        out: *mut *mut c_void,
    ) -> VkResult {
        let found = gpu(|g| g.allocations.iter_mut().find(|(h, _)| *h == memory).map(|(_, m)| (m.as_mut_ptr(), m.len())));
        let Some((p, len)) = found else { return -1 };
        log(Call::Map { offset, size, allocation: len as VkDeviceSize });
        *out = p.cast();
        VK_SUCCESS
    }
    unsafe extern "C" fn unmap_memory(_: VkDevice, _: VkDeviceMemory) {}
    unsafe extern "C" fn invalidate(_: VkDevice, n: u32, ranges: *const VkMappedMemoryRange) -> VkResult {
        for r in list(ranges, n) {
            log(Call::Invalidate { size: r.size });
        }
        gpu(|g| g.invalidate_result)
    }
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C" fn cmd_pipeline_barrier(
        _: VkCommandBuffer,
        _: VkFlags,
        dst_stage: VkFlags,
        _: VkFlags,
        _: u32,
        _: *const c_void,
        buffer_count: u32,
        buffers: *const c_void,
        image_count: u32,
        images: *const VkImageMemoryBarrier,
    ) {
        for b in list(buffers.cast::<VkBufferMemoryBarrier>(), buffer_count) {
            if b.src_access_mask & VK_ACCESS_TRANSFER_WRITE_BIT != 0 && b.dst_access_mask & VK_ACCESS_HOST_READ_BIT != 0 {
                log(Call::HostRead { buffer: b.buffer, dst_stage, size: b.size });
            }
        }
        for b in list(images, image_count) {
            log(Call::Image(Barrier {
                image: b.image,
                old: b.old_layout,
                new: b.new_layout,
                src_q: b.src_queue_family_index,
                dst_q: b.dst_queue_family_index,
            }));
        }
    }
    unsafe extern "C" fn cmd_copy_image(_: VkCommandBuffer, _: VkImage, _: VkImageLayout, dst: VkImage, _: VkImageLayout, _: u32, _: *const VkImageCopy) {
        log(Call::CopyImage(dst));
    }
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C" fn cmd_blit_image(_: VkCommandBuffer, _: VkImage, _: VkImageLayout, _: VkImage, _: VkImageLayout, _: u32, _: *const VkImageBlit, _: i32) {}
    unsafe extern "C" fn cmd_copy_image_to_buffer(
        _: VkCommandBuffer,
        _: VkImage,
        _: VkImageLayout,
        buffer: VkBuffer,
        _: u32,
        _: *const VkBufferImageCopy,
    ) {
        log(Call::CopyToBuffer(buffer));
        // The stand-in GPU writes a recognisable RGBA picture: pixel i = [i, 0x80, 0x40, 0xff].
        gpu(|g| {
            if let Some((_, m)) = g.allocations.last_mut() {
                for (i, px) in m.chunks_exact_mut(4).enumerate() {
                    px.copy_from_slice(&[i as u8, 0x80, 0x40, 0xff]);
                }
            }
        });
    }

    fn mock_fns() -> VkFns {
        VkFns {
            destroy_instance,
            destroy_device,
            destroy_surface_khr: None,
            device_wait_idle,
            create_command_pool,
            destroy_command_pool,
            allocate_command_buffers,
            reset_command_buffer,
            begin_command_buffer,
            end_command_buffer,
            create_fence,
            destroy_fence,
            wait_for_fences,
            reset_fences,
            queue_submit,
            create_image,
            destroy_image,
            get_image_memory_requirements,
            allocate_memory,
            free_memory,
            bind_image_memory,
            create_buffer,
            destroy_buffer,
            get_buffer_memory_requirements,
            bind_buffer_memory,
            map_memory,
            unmap_memory,
            invalidate_mapped_memory_ranges: invalidate,
            cmd_pipeline_barrier,
            cmd_copy_image,
            cmd_blit_image,
            cmd_copy_image_to_buffer,
        }
    }

    fn stop() {
        log(Call::Stopped);
    }

    fn bridge() -> Box<SharedVulkan> {
        GPU.with(|g| *g.borrow_mut() = Gpu::default());
        let mut mem_props = VkPhysicalDeviceMemoryProperties::default();
        mem_props.memory_type_count = 1;
        // Cached but not coherent: the host must invalidate before reading.
        mem_props.memory_types[0].property_flags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
        Box::new(SharedVulkan {
            device: 0x10 as VkDevice,
            queue: 0x20 as VkQueue,
            queue_index: 0,
            fns: mock_fns(),
            mem_props,
            has_foreign_queue: true,
            ahb_enabled: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            queue_lock: QueueLock::new(),
            state: Mutex::new(FrameState {
                sync_index: 0,
                last_submitted_slot: None,
                pending_image: None,
                wait_semaphores: Vec::new(),
                cmd_buffers: Vec::new(),
                signal_semaphore: VK_NULL_HANDLE,
                slots: (0..SYNC_SLOTS).map(|i| SyncSlot::new((0x100 + i) as VkCommandBuffer, 0x200 + i as u64)).collect(),
            }),
            stop_session: stop,
        })
    }

    fn handle(b: &SharedVulkan) -> *mut c_void {
        (b as *const SharedVulkan as *mut SharedVulkan).cast()
    }

    fn set_image(b: &SharedVulkan, layout: VkImageLayout, src_family: u32, semaphores: &[VkSemaphore]) {
        let mut img: RetroVulkanImage = unsafe { std::mem::zeroed() };
        img.image_layout = layout;
        img.create_info.image = CORE_IMAGE;
        img.create_info.format = VK_FORMAT_R8G8B8A8_UNORM;
        unsafe { cb_set_image(handle(b), &img, semaphores.len() as u32, semaphores.as_ptr(), src_family) };
    }

    fn submits(calls: &[Call]) -> Vec<Call> {
        calls.iter().filter(|c| matches!(c, Call::Submit { .. })).cloned().collect()
    }

    fn barriers_on(calls: &[Call], image: VkImage) -> Vec<Barrier> {
        calls
            .iter()
            .filter_map(|c| match c {
                Call::Image(b) if b.image == image => Some(*b),
                _ => None,
            })
            .collect()
    }

    fn in_flight(b: &SharedVulkan, slot: usize) -> bool {
        b.state.lock().unwrap().slots[slot].in_flight
    }

    #[test]
    fn a_slow_frame_fence_is_waited_out_and_only_then_reset() {
        let b = bridge();
        b.state.lock().unwrap().slots[0].in_flight = true;
        gpu(|g| g.fence_results = VecDeque::from(vec![VK_TIMEOUT, VK_TIMEOUT, VK_SUCCESS]));
        unsafe { cb_wait_sync_index(handle(&b)) };
        assert_eq!(take_calls(), [Call::ResetFence(0x200)], "the slot is freed once, after the GPU finished");
        assert!(!in_flight(&b, 0));
        assert!(!b.is_lost());
    }

    #[test]
    fn a_fence_that_never_signals_keeps_its_slot_busy_and_ends_the_session() {
        let b = bridge();
        b.state.lock().unwrap().slots[0].in_flight = true;
        gpu(|g| g.fence_results = VecDeque::from(vec![VK_TIMEOUT; 64]));
        unsafe { cb_wait_sync_index(handle(&b)) };
        let calls = take_calls();
        assert!(!calls.iter().any(|c| matches!(c, Call::ResetFence(_))), "a fence still pending must never be reset: {calls:?}");
        assert!(calls.contains(&Call::Stopped), "the core must not be told a busy slot is free");
        assert!(in_flight(&b, 0), "the slot stays busy");

        // Nothing is recorded into or submitted from the busy slot afterwards.
        let core_cmd = 0x300 as VkCommandBuffer;
        unsafe { cb_set_command_buffers(handle(&b), 1, &core_cmd) };
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        assert!(
            !calls.iter().any(|c| matches!(c, Call::ResetCmd(_) | Call::Submit { .. } | Call::ResetFence(_))),
            "a busy slot was reused: {calls:?}"
        );
    }

    #[test]
    fn a_lost_device_stops_all_work_without_freeing_the_slot() {
        let b = bridge();
        b.state.lock().unwrap().slots[0].in_flight = true;
        gpu(|g| g.fence_results = VecDeque::from(vec![VK_ERROR_DEVICE_LOST]));
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        assert!(calls.is_empty(), "nothing may be reset or submitted on a lost device: {calls:?}");
        assert!(b.is_lost());
        assert!(in_flight(&b, 0));
        b.refresh(None);
        assert!(take_calls().is_empty());
    }

    #[test]
    fn a_duped_frame_submits_the_cores_work_once_under_the_slot_fence() {
        let b = bridge();
        let core_cmd = 0x300 as VkCommandBuffer;
        let signal: VkSemaphore = 0x400;
        unsafe {
            cb_set_command_buffers(handle(&b), 1, &core_cmd);
            cb_set_signal_semaphore(handle(&b), signal);
        }
        b.refresh(None);
        assert_eq!(
            submits(&take_calls()),
            [Call::Submit { cmds: vec![0x300], waits: vec![], wait_stages: vec![], signals: vec![signal], fence: 0x200 }],
            "the dupe's command buffers and signal go through slot 0's fence"
        );
        assert!(in_flight(&b, 0), "wait_sync_index on this slot covers the dupe's work");
        assert_eq!(unsafe { cb_get_sync_index(handle(&b)) }, 1);

        // The next real frame never submits the core's buffer a second time.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        assert_eq!(
            submits(&take_calls()),
            [Call::Submit { cmds: vec![0x101], waits: vec![], wait_stages: vec![], signals: vec![], fence: 0x201 }]
        );
    }

    #[test]
    fn a_duped_frame_skips_set_image_wait_semaphores() {
        let b = bridge();
        let wait_sem: VkSemaphore = 0x701;
        // Core sets an image with a wait semaphore, then sends a duped frame (None):
        // per libretro_vulkan.h the wait semaphore must be skipped and not submitted.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[wait_sem]);
        b.refresh(None);
        assert!(submits(&take_calls()).is_empty(), "a dupe with only set_image waits must not submit");
        assert!(!in_flight(&b, 0), "slot 0 stays free");
        assert_eq!(unsafe { cb_get_sync_index(handle(&b)) }, 0);

        // Even when the dupe carries a signal semaphore, set_image wait semaphores must still be skipped.
        let sig: VkSemaphore = 0x702;
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[wait_sem]);
        unsafe { cb_set_signal_semaphore(handle(&b), sig) };
        b.refresh(None);
        assert_eq!(
            submits(&take_calls()),
            [Call::Submit { cmds: vec![], waits: vec![], wait_stages: vec![], signals: vec![sig], fence: 0x200 }],
            "dupe signal submits without waiting on set_image semaphores"
        );

        // A following real frame without new semaphores must not inherit cleared dupe semaphores.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        assert_eq!(
            submits(&take_calls()),
            [Call::Submit { cmds: vec![0x101], waits: vec![], wait_stages: vec![], signals: vec![], fence: 0x201 }]
        );
    }

    #[test]
    fn a_cpu_staged_frame_is_made_visible_to_the_host_and_never_delivered_torn() {
        let b = bridge();
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        let map = calls.iter().find_map(|c| match c {
            Call::Map { offset, size, allocation } => Some((*offset, *size, *allocation)),
            _ => None,
        });
        let (offset, size, _) = map.expect("the staging buffer is mapped");
        assert_eq!((offset, size), (0, VK_WHOLE_SIZE), "the whole allocation is mapped, padding included");
        let copy = calls.iter().position(|c| matches!(c, Call::CopyToBuffer(_))).expect("the frame is copied");
        let Call::CopyToBuffer(buffer) = calls[copy] else { unreachable!() };
        assert!(
            calls[copy..].contains(&Call::HostRead { buffer, dst_stage: VK_PIPELINE_STAGE_HOST_BIT, size: VK_WHOLE_SIZE }),
            "the copy's writes must be made visible to the host read: {calls:?}"
        );

        let st = b.state.lock().unwrap();
        let frame = b.read_staging(&st.slots[0], 4, 2, false).expect("a finished frame is delivered");
        assert_eq!(&frame.data[..8], &[0x40, 0x80, 0, 0xff, 0x40, 0x80, 1, 0xff], "RGBA arrives as XRGB8888");
        assert!(take_calls().contains(&Call::Invalidate { size: VK_WHOLE_SIZE }));

        gpu(|g| g.invalidate_result = -1); // VK_ERROR_OUT_OF_HOST_MEMORY
        assert!(b.read_staging(&st.slots[0], 4, 2, false).is_none(), "a frame that could not be invalidated is not shown");
    }

    #[test]
    fn the_shared_image_is_taken_back_from_gles_before_it_is_written_again() {
        let b = bridge();
        b.ahb_enabled.store(true, Ordering::Relaxed);
        {
            let mut st = b.state.lock().unwrap();
            st.slots[0].host_shared_image = 0x600;
            st.slots[1].host_shared_image = 0x601;
        }
        let fresh = Barrier {
            image: 0,
            old: VK_IMAGE_LAYOUT_UNDEFINED,
            new: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            src_q: VK_QUEUE_FAMILY_IGNORED,
            dst_q: VK_QUEUE_FAMILY_IGNORED,
        };
        let to_gles = Barrier {
            image: 0,
            old: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            new: VK_IMAGE_LAYOUT_GENERAL,
            src_q: 0,
            dst_q: VK_QUEUE_FAMILY_FOREIGN_EXT,
        };
        let back_from_gles = Barrier {
            image: 0,
            old: VK_IMAGE_LAYOUT_GENERAL,
            new: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            src_q: VK_QUEUE_FAMILY_FOREIGN_EXT,
            dst_q: 0,
        };
        for (round, image, acquire) in [(0, 0x600, fresh), (1, 0x601, fresh), (2, 0x600, back_from_gles), (3, 0x601, back_from_gles)] {
            set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
            b.refresh(Some((4, 2)));
            let calls = take_calls();
            assert!(calls.contains(&Call::CopyImage(image)), "round {round}: the frame goes into slot image {image:#x}");
            assert_eq!(
                barriers_on(&calls, image),
                [Barrier { image, ..acquire }, Barrier { image, ..to_gles }],
                "round {round}: acquire, then release to GLES"
            );
        }
    }

    #[test]
    fn zero_copy_needs_the_foreign_queue_family_enabled_on_the_device() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(zero_copy_enabled(&names(&[AHB_EXTENSION, "VK_KHR_external_memory"])), (false, false));
        assert_eq!(zero_copy_enabled(&names(&[AHB_EXTENSION, FOREIGN_QUEUE_EXTENSION])), (true, true));
        assert!(desired_ahb_extensions(&names(&[AHB_EXTENSION, "VK_KHR_external_memory"])).is_empty(), "nothing to ask for");

        // Without it the bridge copies through the CPU even when AHardwareBuffers work.
        let mut b = bridge();
        b.has_foreign_queue = false;
        b.ahb_enabled.store(true, Ordering::Relaxed);
        b.state.lock().unwrap().slots[0].host_shared_image = 0x600;
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        assert!(calls.iter().any(|c| matches!(c, Call::CopyToBuffer(_))));
        assert!(!calls.contains(&Call::CopyImage(0x600)));
    }

    #[test]
    fn an_image_from_another_queue_family_is_only_acquired_after_the_cores_semaphores() {
        let b = bridge();
        set_image(&b, SHADER_READ_ONLY, 1, &[]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        assert!(barriers_on(&calls, CORE_IMAGE).is_empty() && submits(&calls).is_empty(), "no unordered ownership transfer: {calls:?}");

        let ready: VkSemaphore = 0x700;
        set_image(&b, SHADER_READ_ONLY, 1, &[ready]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        let on_core = barriers_on(&calls, CORE_IMAGE);
        let same_layout = |src_q, dst_q| Barrier { image: CORE_IMAGE, old: SHADER_READ_ONLY, new: SHADER_READ_ONLY, src_q, dst_q };
        assert_eq!(on_core.first(), Some(&same_layout(1, 0)), "acquire keeps the layout the core released with");
        assert_eq!(on_core.last(), Some(&same_layout(0, 1)), "release hands the same layout back");
        let [Call::Submit { waits, wait_stages, .. }] = &submits(&calls)[..] else { panic!("one submit: {calls:?}") };
        assert_eq!(waits, &[ready]);
        assert_eq!(
            wait_stages,
            &[VK_PIPELINE_STAGE_ALL_COMMANDS_BIT],
            "cross-queue ownership acquire waits at ALL_COMMANDS rather than TRANSFER without VK_KHR_maintenance8"
        );
    }

    #[test]
    fn a_new_frame_whose_copy_is_dropped_still_waits_on_its_semaphores_before_the_cores_signal() {
        let b = bridge();
        let ready: VkSemaphore = 0x710;
        let done: VkSemaphore = 0x711;
        // Over the pixel budget: nothing is copied, but the core signalled `ready` for this frame and waits for `done`.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[ready]);
        unsafe { cb_set_signal_semaphore(handle(&b), done) };
        b.refresh(Some((MAX_FRAME_EDGE + 1, 2)));
        let calls = take_calls();
        assert!(!calls.iter().any(|c| matches!(c, Call::CopyImage(_) | Call::CopyToBuffer(_))), "no copy over budget: {calls:?}");
        assert_eq!(
            submits(&calls),
            [Call::Submit {
                cmds: vec![],
                waits: vec![ready],
                wait_stages: vec![VK_PIPELINE_STAGE_ALL_COMMANDS_BIT],
                signals: vec![done],
                fence: 0x200
            }],
            "the wait is consumed and the signal only follows it"
        );
        assert!(in_flight(&b, 0), "wait_sync_index covers the wait");

        // Without a signal the wait is still consumed: the core reuses `ready` for its next frame.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[ready]);
        b.refresh(Some((MAX_FRAME_EDGE + 1, 2)));
        assert_eq!(
            submits(&take_calls()),
            [Call::Submit { cmds: vec![], waits: vec![ready], wait_stages: vec![VK_PIPELINE_STAGE_ALL_COMMANDS_BIT], signals: vec![], fence: 0x201 }]
        );

        // The next frame with the same semaphore is copied and waits on it exactly once.
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[ready]);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        let [Call::Submit { waits, cmds, .. }] = &submits(&calls)[..] else { panic!("one submit: {calls:?}") };
        assert_eq!((waits.as_slice(), cmds.as_slice()), (&[ready][..], &[0x100][..]));
        assert!(!b.is_lost());
    }

    #[test]
    fn a_dropped_frame_from_another_queue_family_is_still_taken_over_and_handed_back() {
        let b = bridge();
        let ready: VkSemaphore = 0x720;
        set_image(&b, SHADER_READ_ONLY, 1, &[ready]);
        b.refresh(Some((MAX_FRAME_EDGE + 1, 2)));
        let calls = take_calls();
        let same_layout = |src_q, dst_q| Barrier { image: CORE_IMAGE, old: SHADER_READ_ONLY, new: SHADER_READ_ONLY, src_q, dst_q };
        assert_eq!(barriers_on(&calls, CORE_IMAGE), [same_layout(1, 0), same_layout(0, 1)], "acquire, then release back: {calls:?}");
        assert_eq!(
            submits(&calls),
            [Call::Submit { cmds: vec![0x100], waits: vec![ready], wait_stages: vec![VK_PIPELINE_STAGE_ALL_COMMANDS_BIT], signals: vec![], fence: 0x200 }]
        );
        assert!(!b.is_lost());
    }

    #[test]
    fn a_failed_submit_with_the_cores_semaphores_ends_the_session() {
        let b = bridge();
        gpu(|g| g.submit_results = VecDeque::from(vec![-1])); // VK_ERROR_OUT_OF_HOST_MEMORY
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[0x740]);
        b.refresh(Some((4, 2)));
        assert!(b.is_lost(), "the semaphore stays signalled: the next frame could not reuse it");
        assert!(!in_flight(&b, 0));

        // Without semaphores a failed submit only drops the frame.
        let b = bridge();
        gpu(|g| g.submit_results = VecDeque::from(vec![-1]));
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &[]);
        b.refresh(Some((4, 2)));
        assert!(!b.is_lost());
    }

    #[test]
    fn too_many_semaphores_or_command_buffers_are_refused_instead_of_cut_short() {
        let b = bridge();
        let many: Vec<VkSemaphore> = (0..MAX_WAIT_SEMAPHORES as u64 + 1).map(|i| 0x800 + i).collect();
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &many);
        assert!(b.is_lost(), "a partial wait list is never submitted");
        b.refresh(Some((4, 2)));
        assert!(submits(&take_calls()).is_empty());

        let b = bridge();
        let all: Vec<VkSemaphore> = (0..MAX_WAIT_SEMAPHORES as u64).map(|i| 0x800 + i).collect();
        set_image(&b, SHADER_READ_ONLY, VK_QUEUE_FAMILY_IGNORED, &all);
        b.refresh(Some((4, 2)));
        let calls = take_calls();
        let [Call::Submit { waits, .. }] = &submits(&calls)[..] else { panic!("one submit: {calls:?}") };
        assert_eq!(waits, &all, "the full list up to the limit is waited on");

        let b = bridge();
        let cmds: Vec<VkCommandBuffer> = (0..MAX_CORE_COMMAND_BUFFERS + 1).map(|i| (0x900 + i) as VkCommandBuffer).collect();
        unsafe { cb_set_command_buffers(handle(&b), cmds.len() as u32, cmds.as_ptr()) };
        assert!(b.is_lost(), "a partial command buffer list is never submitted");
        b.refresh(None);
        assert!(submits(&take_calls()).is_empty());
    }

    #[test]
    fn teardown_device_wait_idle_checks_errors_and_marks_device_lost() {
        let b = bridge();
        assert!(b.wait_device_idle("teardown"));
        assert!(!b.is_lost());

        gpu(|g| g.wait_idle_result = -1); // VK_ERROR_OUT_OF_HOST_MEMORY
        assert!(!b.wait_device_idle("teardown"));
        assert!(!b.is_lost());

        gpu(|g| g.wait_idle_result = VK_ERROR_DEVICE_LOST);
        assert!(!b.wait_device_idle("teardown"));
        assert!(b.is_lost(), "VK_ERROR_DEVICE_LOST during teardown wait marks the session lost");
    }
}

/// The whole start of the renderer against a stand-in driver and a core that makes its own instance and device (as PPSSPP does):
/// what is taken down after a failure, and by whom.
#[cfg(test)]
mod start_tests {
    use super::*;
    use crate::resume_gate::Life;
    use std::cell::RefCell;

    static CORE: Life = Life::new();

    #[derive(Clone, Copy, Default, PartialEq, Debug)]
    enum At {
        #[default]
        Nowhere,
        Instance,
        Device,
        Pool,
        Reset,
    }

    thread_local! {
        static CALLS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        static FAILS: Cell<At> = const { Cell::new(At::Nowhere) };
        /// The call in which the core ends itself.
        static ENDS: Cell<At> = const { Cell::new(At::Nowhere) };
    }

    fn log(call: &'static str) {
        CALLS.with_borrow_mut(|c| c.push(call));
    }
    /// Whether this call works out.
    fn at(here: At) -> bool {
        if ENDS.get() == here {
            CORE.end();
        }
        FAILS.get() != here
    }
    const THING: *mut c_void = 0x10 as *mut c_void;

    unsafe extern "C" fn nothing() -> VkResult {
        VK_SUCCESS
    }
    unsafe extern "C" fn destroy_instance(_: VkInstance, _: *const c_void) {
        log("vkDestroyInstance");
    }
    unsafe extern "C" fn destroy_device(_: VkDevice, _: *const c_void) {
        log("vkDestroyDevice");
    }
    unsafe extern "C" fn one_gpu(_: VkInstance, n: *mut u32, out: *mut VkPhysicalDevice) -> VkResult {
        *n = 1;
        if !out.is_null() {
            *out = THING.cast();
        }
        VK_SUCCESS
    }
    unsafe extern "C" fn queues(_: VkPhysicalDevice, n: *mut u32, out: *mut VkQueueFamilyProperties) {
        *n = 1;
        if !out.is_null() {
            (*out).queue_flags = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT;
            (*out).queue_count = 1;
        }
    }
    unsafe extern "C" fn no_extensions(_: VkPhysicalDevice, _: *const c_char, n: *mut u32, _: *mut VkExtensionProperties) -> VkResult {
        *n = 0;
        VK_SUCCESS
    }
    unsafe extern "C" fn pool(_: VkDevice, _: *const VkCommandPoolCreateInfo, _: *const c_void, _: *mut VkCommandPool) -> VkResult {
        if at(At::Pool) { VK_SUCCESS } else { -1 }
    }
    unsafe extern "C" fn of_device(_: VkDevice, name: *const c_char) -> PfnVkVoidFunction {
        let f: *const c_void = match CStr::from_ptr(name).to_str().unwrap() {
            "vkDestroyDevice" => destroy_device as *const c_void,
            "vkCreateCommandPool" => pool as *const c_void,
            _ => nothing as *const c_void,
        };
        std::mem::transmute(f)
    }
    unsafe extern "C" fn of_instance(_: VkInstance, name: *const c_char) -> PfnVkVoidFunction {
        let f: *const c_void = match CStr::from_ptr(name).to_str().unwrap() {
            "vkCreateInstance" | "vkCreateDevice" | "vkGetPhysicalDeviceProperties" | "vkGetPhysicalDeviceMemoryProperties" => nothing as *const c_void,
            "vkDestroyInstance" => destroy_instance as *const c_void,
            "vkEnumeratePhysicalDevices" => one_gpu as *const c_void,
            "vkGetPhysicalDeviceQueueFamilyProperties" => queues as *const c_void,
            "vkEnumerateDeviceExtensionProperties" => no_extensions as *const c_void,
            "vkGetDeviceProcAddr" => of_device as *const c_void,
            _ => return None,
        };
        std::mem::transmute(f)
    }

    unsafe extern "C" fn core_instance(_: PfnVkGetInstanceProcAddr, _: *const VkApplicationInfo, _: RetroVulkanCreateInstanceWrapperFn, _: *mut c_void) -> VkInstance {
        log("create_instance");
        if at(At::Instance) { THING.cast() } else { ptr::null_mut() }
    }
    unsafe extern "C" fn core_device(
        ctx: *mut RetroVulkanContext, _: VkInstance, gpu: VkPhysicalDevice, _: VkSurfaceKHR, _: PfnVkGetInstanceProcAddr, _: RetroVulkanCreateDeviceWrapperFn, _: *mut c_void,
    ) -> bool {
        log("create_device2");
        if !at(At::Device) {
            return false;
        }
        (*ctx).gpu = gpu;
        (*ctx).device = THING.cast();
        (*ctx).queue = THING.cast();
        true
    }
    unsafe extern "C" fn core_destroy_device() {
        log("destroy_device");
    }
    unsafe extern "C" fn core_reset() {
        log("context_reset");
        // A driver that gave up: the core asks for its end, which every frontend hears.
        if !at(At::Reset) {
            super::super::SHUTDOWN_REQUESTED.store(true, Ordering::Release);
        }
    }
    unsafe extern "C" fn core_destroy() {
        log("context_destroy");
    }

    /// One start; the calls it made, and whether the renderer was there.
    fn start(watched: bool, fails: At, ends: At) -> (Vec<&'static str>, Result<VulkanContext, String>) {
        FAILS.set(fails);
        ENDS.set(ends);
        let instance = CORE.begin();
        let first = FirstContext::new(&CORE, watched.then_some(instance));
        let made = Negotiation {
            version: 2,
            create_instance: Some(core_instance),
            create_device2: Some(core_device),
            destroy_device: Some(core_destroy_device),
            ..Default::default()
        };
        let result = VulkanContext::create_with(None, of_instance, false, Some(core_reset), Some(core_destroy), Some(made), first);
        (CALLS.take(), result)
    }

    #[test]
    fn a_failed_start_takes_nothing_from_a_core_that_may_have_a_thread_in_it() {
        let _turn = super::super::test_turn();
        let (_gl, _headless) = crate::headless_gl::context().expect("headless GLES");
        const DOWN: [&str; 3] = ["destroy_device", "vkDestroyDevice", "vkDestroyInstance"];
        for (fails, made) in [
            (At::Instance, vec!["create_instance"]),
            (At::Pool, vec!["create_instance", "create_device2"]),
            (At::Reset, vec!["create_instance", "create_device2", "context_reset"]),
        ] {
            let (calls, result) = start(true, fails, At::Nowhere);
            assert!(result.is_err(), "{fails:?}");
            assert_eq!(calls, made, "{fails:?}: nothing is taken down");
            // Every other core goes in order, and can start again.
            let (calls, result) = start(false, fails, At::Nowhere);
            assert!(result.is_err(), "{fails:?}");
            let down: Vec<_> = calls[made.len()..].iter().filter(|c| **c != "context_destroy").copied().collect();
            assert_eq!(calls[..made.len()], made[..], "{fails:?}");
            assert_eq!(down, if fails == At::Instance { vec![] } else { DOWN.to_vec() }, "{fails:?}");
        }
    }

    #[test]
    fn a_core_that_ends_itself_in_a_step_gets_no_call_after_it() {
        let _turn = super::super::test_turn();
        let (_gl, _headless) = crate::headless_gl::context().expect("headless GLES");
        for (ends, made) in [
            (At::Instance, vec!["create_instance"]),
            (At::Device, vec!["create_instance", "create_device2"]),
            (At::Reset, vec!["create_instance", "create_device2", "context_reset"]),
        ] {
            let (calls, result) = start(true, At::Nowhere, ends);
            assert_eq!(result.err().as_deref(), Some("the core ended itself"), "{ends:?}");
            assert_eq!(calls, made, "{ends:?}");
        }
        // One that starts is taken down once, in order.
        let (calls, result) = start(true, At::Nowhere, At::Nowhere);
        assert_eq!(calls, ["create_instance", "create_device2", "context_reset"]);
        drop(result.unwrap());
        assert_eq!(CALLS.take(), ["context_destroy", "destroy_device", "vkDestroyDevice", "vkDestroyInstance"]);
    }
}
