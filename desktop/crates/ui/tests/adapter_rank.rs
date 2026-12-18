#![cfg(target_os = "linux")]

use gpui_wgpu::WgpuContext;
use gpui_wgpu::wgpu::{AdapterInfo, Backend, DeviceType};

const UBUNTU_22_04_MESA: &str = "Mesa 23.2.1-1ubuntu3.1~22.04.4 (LLVM 15.0.7)";
const UBUNTU_24_04_MESA: &str = "Mesa 25.2.8-0ubuntu0.24.04.4 (LLVM 20.1)";

fn adapter(backend: Backend, device_type: DeviceType, driver_info: &str) -> AdapterInfo {
    AdapterInfo {
        name: format!("{device_type:?} over {backend:?}"),
        vendor: 0x10005,
        device: 0,
        device_type,
        device_pci_bus_id: String::new(),
        driver: "llvmpipe".into(),
        driver_info: driver_info.into(),
        backend,
        subgroup_min_size: 8,
        subgroup_max_size: 8,
        transient_saves_memory: false,
    }
}

fn gl_llvmpipe() -> AdapterInfo {
    adapter(
        Backend::Gl,
        DeviceType::Cpu,
        "4.5 (Core Profile) Mesa 23.2.1",
    )
}

fn chosen(mut adapters: Vec<AdapterInfo>) -> (Backend, DeviceType) {
    adapters.sort_by_key(|info| WgpuContext::adapter_rank(info, None, None));
    (adapters[0].backend, adapters[0].device_type)
}

#[test]
fn software_vulkan_on_mesa_below_25_ranks_below_gl() {
    let lavapipe = adapter(Backend::Vulkan, DeviceType::Cpu, UBUNTU_22_04_MESA);
    assert_eq!(
        chosen(vec![lavapipe, gl_llvmpipe()]),
        (Backend::Gl, DeviceType::Cpu)
    );
}

#[test]
fn software_vulkan_on_mesa_25_stays_above_gl() {
    let lavapipe = adapter(Backend::Vulkan, DeviceType::Cpu, UBUNTU_24_04_MESA);
    assert_eq!(
        chosen(vec![gl_llvmpipe(), lavapipe]),
        (Backend::Vulkan, DeviceType::Cpu)
    );
}

#[test]
fn hardware_vulkan_on_old_mesa_stays_first() {
    let integrated = |backend| adapter(backend, DeviceType::IntegratedGpu, UBUNTU_22_04_MESA);
    let adapters = vec![
        gl_llvmpipe(),
        integrated(Backend::Gl),
        integrated(Backend::Vulkan),
    ];
    assert_eq!(
        chosen(adapters),
        (Backend::Vulkan, DeviceType::IntegratedGpu)
    );
}
