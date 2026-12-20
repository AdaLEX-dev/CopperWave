//! Vulkan device initialization for the CopperWave compute engine.

use crate::error::CoreError;

/// A ready-to-use Vulkan adapter, device and queue.
///
/// `wgpu` handles are reference-counted internally, so cloning the device and
/// queue into solver instances is cheap and does not duplicate GPU state.
#[derive(Clone, Debug)]
pub struct GpuContext {
    /// Information reported by the selected Vulkan physical device.
    pub adapter_info: wgpu::AdapterInfo,
    /// Logical Vulkan device (compute queue family 0).
    pub device: wgpu::Device,
    /// Default queue used for uploads, dispatches and readbacks.
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Creates a `wgpu` instance restricted to Vulkan and requests a
    /// high-performance adapter and logical device.
    ///
    /// This blocking constructor is intended for the CLI and tests; async
    /// consumers can call the underlying `wgpu` APIs directly.
    pub fn new_vulkan() -> Result<Self, CoreError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|error| CoreError::AdapterUnavailable(error.to_string()))?;

        let adapter_info = adapter.get_info();
        if adapter_info.backend != wgpu::Backend::Vulkan {
            return Err(CoreError::AdapterUnavailable(format!(
                "wgpu selected {:?} instead of Vulkan for adapter '{}'",
                adapter_info.backend, adapter_info.name
            )));
        }

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("copperwave-vulkan-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .map_err(|error| CoreError::DeviceRequest(error.to_string()))?;

        Ok(Self {
            adapter_info,
            device,
            queue,
        })
    }

    /// Human-readable adapter description for logs and benchmarks.
    pub fn adapter_summary(&self) -> String {
        format!(
            "{} [{:?}, Vulkan, vendor 0x{:04x}, device 0x{:04x}, driver {}]",
            self.adapter_info.name,
            self.adapter_info.device_type,
            self.adapter_info.vendor,
            self.adapter_info.device,
            self.adapter_info.driver_info
        )
    }
}
