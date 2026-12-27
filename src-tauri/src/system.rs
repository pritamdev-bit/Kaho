//! Hardware / system probe for the first-run Getting Started wizard.
//!
//! The probe is intentionally dependency-free: it reads platform information through
//! `windows-sys` on Windows and `/proc` + `/sys` on Linux. It only needs enough detail to
//! recommend a Whisper model (CPU, RAM, GPU/Vulkan availability) and to show the user what
//! Kaho found on their machine.

use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SystemReport {
    pub os: String,
    pub arch: String,
    pub cpu_model: String,
    pub cpu_cores: usize,
    /// Total physical memory in GiB, or `0.0` when unknown.
    pub ram_gb: f64,
    pub gpu_model: String,
    pub vulkan_available: bool,
    pub recommended_model: String,
    pub recommended_reason: String,
    pub models_dir: String,
}

struct GpuProbe {
    model: String,
    vulkan: bool,
}

pub fn detect(models_dir: &Path) -> SystemReport {
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let cpu_model = cpu_model().unwrap_or_else(|| "Unknown CPU".to_string());
    let ram_gb = total_ram_gb().unwrap_or(0.0);
    let gpu = gpu_probe();
    let (recommended_model, recommended_reason) = recommend(gpu.vulkan, ram_gb, &gpu.model);
    SystemReport {
        os: os_name().to_string(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_model,
        cpu_cores,
        ram_gb,
        gpu_model: gpu.model,
        vulkan_available: gpu.vulkan,
        recommended_model: recommended_model.to_string(),
        recommended_reason,
        models_dir: models_dir.display().to_string(),
    }
}

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    }
}

/// Pick a model from the hardware probe. Kept pure so the rules are unit-tested on every
/// platform.
fn recommend(vulkan: bool, ram_gb: f64, gpu_model: &str) -> (&'static str, String) {
    let gpu = if gpu_model.trim().is_empty() {
        "GPU"
    } else {
        gpu_model.trim()
    };
    let ram = if ram_gb > 0.0 {
        format!("{ram_gb:.1} GB RAM")
    } else {
        "system memory".to_string()
    };
    if vulkan && (ram_gb <= 0.0 || ram_gb >= 4.0) {
        (
            "apex-hinglish-q8_0",
            format!(
                "Vulkan GPU detected ({gpu}) with {ram}. Apex gives the best Hinglish accuracy and runs on your GPU."
            ),
        )
    } else if vulkan {
        (
            "small-q8_0",
            format!(
                "Vulkan GPU detected ({gpu}) but limited memory ({ram}). Small is safer on low-memory systems."
            ),
        )
    } else if ram_gb >= 8.0 {
        (
            "medium-q8_0",
            format!(
                "No Vulkan GPU detected; {ram} is enough for CPU inference. Medium is the best CPU-only option (slower than GPU)."
            ),
        )
    } else {
        (
            "small-q8_0",
            format!("No Vulkan GPU detected with {ram}. Small is lighter for CPU-only systems."),
        )
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ,
        RegGetValueW,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    use super::GpuProbe;

    const GPU_CLASS_KEY: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_sz(subkey: &str, value: &str) -> Option<String> {
        let subkey = wide(subkey);
        let value = wide(value);
        let mut size: u32 = 0;
        // First query the required buffer size.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != 0 || size < 2 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut actual = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast::<c_void>(),
                &mut actual,
            )
        };
        if status != 0 {
            return None;
        }
        let units = (actual as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..units]);
        let text = text.trim_matches('\0').trim();
        if text.is_empty() {
            None
        } else {
            Some(text.to_string())
        }
    }

    fn reg_u64(subkey: &str, value: &str, flags: REG_ROUTINE_FLAGS) -> Option<u64> {
        let subkey = wide(subkey);
        let value = wide(value);
        let mut data: u64 = 0;
        let mut size = std::mem::size_of::<u64>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                std::ptr::null_mut(),
                (&mut data as *mut u64).cast::<c_void>(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        Some(if flags == RRF_RT_REG_DWORD {
            data & 0xffff_ffff
        } else {
            data
        })
    }

    fn adapter_memory_bytes(key: &str) -> u64 {
        reg_u64(key, "HardwareInformation.qwMemorySize", RRF_RT_REG_QWORD)
            .or_else(|| reg_u64(key, "HardwareInformation.qwMemorySize", RRF_RT_REG_DWORD))
            .unwrap_or(0)
    }

    pub fn cpu_model() -> Option<String> {
        reg_sz(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
    }

    pub fn total_ram_gb() -> Option<f64> {
        // SAFETY: `mem` is a plain data struct whose `dwLength` must be set before the call.
        unsafe {
            let mut mem: MEMORYSTATUSEX = std::mem::zeroed();
            mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut mem) != 0 {
                Some(mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0))
            } else {
                None
            }
        }
    }

    fn vulkan_loader_present() -> bool {
        let name = wide("vulkan-1.dll");
        // SAFETY: `name` is a NUL-terminated UTF-16 string. A non-null handle is released
        // immediately.
        unsafe {
            let module = LoadLibraryW(name.as_ptr());
            if module.is_null() {
                false
            } else {
                let _ = FreeLibrary(module);
                true
            }
        }
    }

    pub fn gpu_probe() -> GpuProbe {
        // The display-adapter class key has one subkey per adapter (`0000`, `0001`, ...).
        // Prefer the adapter reporting the largest dedicated memory so laptops with an
        // integrated GPU plus a discrete NVIDIA/AMD GPU show and recommend for the discrete one.
        let mut best: Option<(u64, String)> = None;
        for index in 0..8 {
            let key = format!(r"{GPU_CLASS_KEY}\{index:04}");
            let Some(name) = reg_sz(&key, "DriverDesc") else {
                continue;
            };
            let lower = name.to_lowercase();
            if lower.contains("basic display") || lower.contains("remote display") {
                continue;
            }
            let memory = adapter_memory_bytes(&key);
            if best.as_ref().is_none_or(|(best_mem, _)| memory > *best_mem) {
                best = Some((memory, name));
            }
        }
        let model = best
            .map(|(_, name)| name)
            .unwrap_or_else(|| "Unknown GPU".to_string());
        GpuProbe {
            model,
            vulkan: vulkan_loader_present(),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::fs;
    use std::path::Path;

    use super::GpuProbe;

    pub fn cpu_model() -> Option<String> {
        let text = fs::read_to_string("/proc/cpuinfo").ok()?;
        let from_field = |key: &str| {
            text.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.trim() == key {
                    let value = value.trim();
                    (!value.is_empty()).then(|| value.to_string())
                } else {
                    None
                }
            })
        };
        from_field("model name")
            .or_else(|| from_field("Hardware"))
            .or_else(|| from_field("Model"))
    }

    pub fn total_ram_gb() -> Option<f64> {
        let text = fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
        let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
        if kb > 0.0 {
            Some(kb / (1024.0 * 1024.0))
        } else {
            None
        }
    }

    fn gpu_model() -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        for entry in fs::read_dir("/sys/class/drm").ok()? {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            // Only `cardN` device nodes (not connectors such as `card0-DP-1`).
            if !file_name.starts_with("card") || file_name.contains('-') {
                continue;
            }
            let Ok(vendor) = fs::read_to_string(path.join("device/vendor")) else {
                continue;
            };
            let label = match vendor.trim().to_ascii_lowercase().as_str() {
                "0x10de" => "NVIDIA GPU".to_string(),
                "0x1002" => "AMD GPU".to_string(),
                "0x8086" => "Intel GPU".to_string(),
                "0x1af4" => "Virtio GPU".to_string(),
                other => format!("GPU ({other})"),
            };
            if !names.contains(&label) {
                names.push(label);
            }
        }
        if names.is_empty() {
            None
        } else {
            Some(names.join(" + "))
        }
    }

    fn vulkan_loader_present() -> bool {
        const PATHS: &[&str] = &[
            "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
            "/usr/lib/aarch64-linux-gnu/libvulkan.so.1",
            "/usr/lib64/libvulkan.so.1",
            "/usr/lib/libvulkan.so.1",
            "/usr/local/lib/libvulkan.so.1",
        ];
        if PATHS.iter().any(|p| Path::new(p).is_file()) {
            return true;
        }
        std::env::var_os("LD_LIBRARY_PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                dir.join("libvulkan.so.1").is_file() || dir.join("libvulkan.so").is_file()
            })
        })
    }

    pub fn gpu_probe() -> GpuProbe {
        GpuProbe {
            model: gpu_model().unwrap_or_else(|| "Unknown GPU".to_string()),
            vulkan: vulkan_loader_present(),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::GpuProbe;

    pub fn cpu_model() -> Option<String> {
        None
    }

    pub fn total_ram_gb() -> Option<f64> {
        None
    }

    pub fn gpu_probe() -> GpuProbe {
        GpuProbe {
            model: "Unknown GPU".to_string(),
            vulkan: false,
        }
    }
}

use platform::{cpu_model, gpu_probe, total_ram_gb};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_with_enough_ram_gets_apex() {
        let (model, reason) = recommend(true, 16.0, "NVIDIA GeForce RTX 2050");
        assert_eq!(model, "apex-hinglish-q8_0");
        assert!(reason.contains("Vulkan GPU detected"));
        assert!(reason.contains("16.0 GB RAM"));
    }

    #[test]
    fn no_vulkan_picks_cpu_models_by_ram() {
        assert_eq!(recommend(false, 16.0, "Unknown GPU").0, "medium-q8_0");
        assert_eq!(recommend(false, 4.0, "Unknown GPU").0, "small-q8_0");
    }

    #[test]
    fn low_memory_with_vulkan_prefers_small() {
        assert_eq!(recommend(true, 2.0, "Intel GPU").0, "small-q8_0");
    }
}
