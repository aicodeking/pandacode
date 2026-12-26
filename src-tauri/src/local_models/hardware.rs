use super::types::*;
use std::path::Path;

pub(super) const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

pub(super) fn sample(cache_dir: &Path) -> SystemHardware {
    let (total, available, pressure) = memory();
    let available = available.unwrap_or(0);
    let cpu = cpu_name();
    let apple = apple_silicon(&cpu);
    let (mut gpu_name, vram, vram_used) = gpu();
    #[cfg(target_os = "macos")]
    let mut vram = vram;
    if apple {
        gpu_name = Some(format!("{cpu} GPU"));
        #[cfg(target_os = "macos")]
        {
            vram = sysctl_number("iogpu.wired_limit_mb")
                .filter(|&mb| mb > 0)
                .map(|mb| mb * MIB)
                .or_else(|| (total > 0).then(|| total * 3 / 4));
        }
    }
    let bandwidth_gbs = if apple {
        apple_bandwidth(&cpu, total)
    } else {
        gpu_name.as_deref().map(|name| discrete_gpu_bandwidth(name).unwrap_or_else(|| default_gpu_bandwidth(vram)))
    };
    SystemHardware {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        cpu_name: cpu.clone(),
        is_apple_silicon: apple,
        total_ram_bytes: total,
        available_ram_bytes: available,
        used_ram_bytes: total.saturating_sub(available),
        memory_pressure: pressure,
        gpu_name,
        gpu_vram_bytes: vram,
        gpu_vram_used_bytes: vram_used,
        unified_memory: apple,
        mlx_supported: apple,
        mlx_unsupported_reason: (!apple).then(|| MLX_REQUIREMENT.into()),
        bandwidth_gbs,
        disk_free_bytes: disk_free(cache_dir),
    }
}

pub(super) fn available_ram_bytes() -> u64 {
    memory().1.unwrap_or(0)
}

impl super::LocalModelsState {
    /// Total and available bytes, and whether macOS itself reports critical pressure (elsewhere the
    /// level is only derived from the same two numbers). None when the system gave no answer.
    pub(crate) fn memory_reading() -> Option<(u64, u64, bool)> {
        let (total, available, pressure) = memory();
        reading(total, available, cfg!(target_os = "macos") && pressure == MemoryPressure::Critical)
    }
}

/// Nothing available is an answer, the shortest there is; a value the system did not give is not.
fn reading(total: u64, available: Option<u64>, critical: bool) -> Option<(u64, u64, bool)> {
    available.filter(|_| total > 0).map(|available| (total, available, critical))
}

pub(super) fn mlx_supported() -> bool {
    cfg!(target_os = "macos") && apple_silicon(&cpu_name())
}

fn apple_silicon(cpu: &str) -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || (cfg!(target_os = "macos") && cpu.starts_with("Apple M"))
}

const MLX_REQUIREMENT: &str = "MLX requires Apple Silicon (macOS), or connect a LAN Mac host";

pub(super) fn apple_bandwidth(cpu: &str, ram_bytes: u64) -> Option<f64> {
    Some(match cpu.trim() {
        "Apple M1" => 68.25,
        "Apple M2" | "Apple M3" => 100.0,
        "Apple M4" => 120.0,
        "Apple M1 Pro" | "Apple M2 Pro" => 200.0,
        "Apple M1 Max" | "Apple M2 Max" | "Apple M3 Max" => 400.0,
        "Apple M1 Ultra" | "Apple M2 Ultra" => 800.0,
        "Apple M3 Pro" => 150.0,
        "Apple M3 Ultra" => 819.0,
        "Apple M4 Pro" => 273.0,
        "Apple M4 Max" => 546.0,
        "Apple M5" => 153.0,
        "Apple M5 Pro" => 307.0,
        "Apple M5 Max" if ram_bytes >= 48 * GIB => 614.0,
        "Apple M5 Max" => 460.0,
        "Apple M5 Ultra" => 1200.0,
        _ => return None,
    })
}

fn discrete_gpu_bandwidth(name: &str) -> Option<f64> {
    discrete_gpu_profile(name).map(|(bandwidth, _)| bandwidth)
}

fn discrete_gpu_profile(name: &str) -> Option<(f64, u64)> {
    let lower = name.to_ascii_lowercase();
    let name = lower.replace("(tm)", "").replace("(r)", "").replace(['™', '®'], "");
    let find = |models: &[(&str, f64, u64)]| {
        models.iter().find_map(|&(model, bandwidth, gib)| {
            name.match_indices(model).any(|(start, _)| {
                let end = start + model.len();
                name.as_bytes().get(end).is_none_or(|byte| !byte.is_ascii_alphanumeric())
                    && (start == 0 || !name.as_bytes()[start - 1].is_ascii_alphanumeric())
            }).then_some((bandwidth, gib * GIB))
        })
    };
    let mobile_radeon = find(&[
        ("rx 7900m", 576.0, 16), ("rx 6850m xt", 432.0, 12), ("rx 6800m", 384.0, 12),
        ("rx 7700s", 288.0, 8), ("rx 7600m xt", 288.0, 8), ("rx 7600m", 256.0, 8),
        ("rx 6700m", 320.0, 10), ("rx 6600m", 224.0, 8),
    ]);
    if mobile_radeon.is_some() {
        return mobile_radeon;
    }
    if name.contains("laptop") || name.contains("mobile") {
        return find(&[
            ("rtx 4090", 576.0, 16), ("rtx 4080", 432.0, 12),
            ("rtx 4070", 256.0, 8), ("rtx 4060", 256.0, 8),
            ("rtx 3080", 448.0, 8), ("rtx 3070", 448.0, 8), ("rtx 3060", 336.0, 6),
        ]);
    }
    // Desktop bandwidth in decimal GB/s. Use the slower configuration for ambiguous
    // names shared across SKUs, including PCIe workstation and datacenter cards.
    let models = [
        ("rtx 5090", 1792.0, 32), ("rtx 5080", 960.0, 16),
        ("rtx 5070 ti", 896.0, 16), ("rtx 5070", 672.0, 12),
        ("rtx 4090", 1008.0, 24), ("rtx 4080 super", 736.0, 16), ("rtx 4080", 716.8, 16),
        ("rtx 4070 ti super", 672.0, 16), ("rtx 4070 ti", 504.0, 12), ("rtx 4070", 480.0, 12),
        ("rtx 4060 ti", 288.0, 8), ("rtx 4060", 272.0, 8),
        ("rtx 3090 ti", 1008.0, 24), ("rtx 3090", 936.0, 24),
        ("rtx 3080 ti", 912.0, 12), ("rtx 3080", 760.0, 10),
        ("rtx 3070 ti", 608.0, 8), ("rtx 3070", 448.0, 8),
        ("rtx 3060 ti", 448.0, 8), ("rtx 3060", 240.0, 8),
        ("h100", 2000.0, 80), ("a100", 1555.0, 40), ("l40s", 864.0, 48), ("rtx 6000 ada", 960.0, 48),
        ("rx 9070 xt", 640.0, 16), ("rx 7900 xtx", 960.0, 24), ("rx 7900 xt", 800.0, 20),
        ("rx 7800 xt", 624.0, 16), ("rx 7700 xt", 432.0, 12),
        ("arc b580", 456.0, 12), ("arc a770", 512.0, 8),
    ];
    find(&models)
}

fn default_gpu_bandwidth(vram: Option<u64>) -> f64 {
    match vram.unwrap_or(0).div_ceil(GIB) {
        0..=8 => 256.0,
        9..=12 => 360.0,
        13..=16 => 448.0,
        17..=24 => 672.0,
        _ => 900.0,
    }
}

fn gpu_bandwidth(hw: &SystemHardware) -> Option<f64> {
    (hw.gpu_vram_bytes.is_some() || hw.gpu_name.is_some()).then(|| {
        hw.gpu_name.as_deref().and_then(discrete_gpu_bandwidth)
            .or(hw.bandwidth_gbs)
            .unwrap_or_else(|| default_gpu_bandwidth(hw.gpu_vram_bytes))
    })
}

fn offload_bandwidth(required: u64, vram: u64, gpu: f64, cpu: f64) -> f64 {
    let fraction = vram.min(required) as f64 / required as f64;
    1.0 / (fraction / gpu + (1.0 - fraction) / cpu)
}

fn cpu_bandwidth(cpu: &str) -> f64 {
    // CPU generation is only a hint. These conservative dual-channel estimates
    // avoid assuming a particular DIMM speed when the OS cannot report it.
    let cpu = cpu.to_ascii_lowercase();
    let amd_am5 = cpu.split_ascii_whitespace().skip_while(|field| *field != "ryzen")
        .nth(2).is_some_and(|sku| {
            sku.get(..4).and_then(|model| model.parse::<u32>().ok()).is_some_and(|model| {
                (7000..10000).contains(&model) && matches!(&sku[4..], "" | "x" | "x3d" | "g" | "f")
            })
        });
    let ddr5 = cpu.contains("core ultra") || amd_am5;
    if ddr5 { 55.0 } else { 36.0 }
}

fn estimate_speed(model: &LocalCatalogModel, bandwidth: f64) -> Option<f64> {
    let fraction = model.active_params_billions
        .filter(|active| *active > 0.0 && *active <= model.params_billions)
        .map_or(1.0, |active| active / model.params_billions);
    (model.download_bytes > 0).then(|| bandwidth * 1e9 * 0.55 / (model.download_bytes as f64 * fraction))
}

pub(super) fn evaluate_compatibility(
    model: &LocalCatalogModel,
    hw: &SystemHardware,
    host_scope: EndpointScope,
) -> ModelCompatibility {
    evaluate_with_undetected_vram(
        model,
        hw,
        host_scope,
        cfg!(any(target_os = "windows", target_os = "linux")),
    )
}

pub(super) fn evaluate_lan(
    model: &LocalCatalogModel,
    ram_gb: Option<f64>,
    bandwidth_gbs: Option<f64>,
    vram_gb: Option<u32>,
) -> ModelCompatibility {
    let valid = |value: &f64| (1.0..=16_384.0).contains(value);
    let bandwidth = bandwidth_gbs.filter(valid);
    let Some(ram) = ram_gb.filter(valid) else {
        let mut result = evaluate_compatibility(model, &SystemHardware::default(), EndpointScope::Lan);
        result.estimated_tok_per_sec = bandwidth.and_then(|bandwidth| estimate_speed(model, bandwidth));
        return result;
    };
    let total = (ram * GIB as f64) as u64;
    let vram = vram_gb.map(|gb| u64::from(gb) * GIB);
    let hw = SystemHardware {
        mlx_supported: vram.is_none(),
        unified_memory: vram.is_none(),
        gpu_vram_bytes: vram,
        bandwidth_gbs: bandwidth,
        total_ram_bytes: total,
        available_ram_bytes: total * 9 / 10,
        ..Default::default()
    };
    let mut result = evaluate_with_undetected_vram(model, &hw, EndpointScope::Loopback, vram.is_some());
    if bandwidth.is_none() {
        result.estimated_tok_per_sec = None;
    }
    result
}

pub(super) fn evaluate_with_undetected_vram(
    model: &LocalCatalogModel,
    hw: &SystemHardware,
    host_scope: EndpointScope,
    estimate_undetected: bool,
) -> ModelCompatibility {
    use CompatibilityTier::*;
    let weights = model.download_bytes;
    let required = model.ram_required_bytes.max(weights);
    let decision = |tier, label: &str, reason: &str| ModelCompatibility {
        tier,
        label: label.into(),
        reason: reason.into(),
        required_memory_bytes: required,
        estimated_tok_per_sec: None,
        fits_in_gpu: false,
    };
    if host_scope != EndpointScope::Loopback {
        return decision(
            Unknown,
            "Unknown fit",
            "The remote host has not reported its hardware capacity.",
        );
    }
    if model.runtime == LocalRuntime::Mlx && !hw.mlx_supported {
        return decision(Incompatible, "Requires Apple Silicon", MLX_REQUIREMENT);
    }
    if required == 0 || hw.total_ram_bytes == 0 {
        return decision(
            Good,
            "Memory estimate unavailable",
            "The model or hardware did not report its memory requirements.",
        );
    }

    if !hw.unified_memory && hw.gpu_vram_bytes.is_none() && required > hw.total_ram_bytes {
        return decision(
            Tight,
            "GPU VRAM unknown",
            &format!(
                "Discrete GPU VRAM could not be detected; requires ~{:.0} GB VRAM or system RAM",
                required as f64 / GIB as f64,
            ),
        );
    }
    if estimate_undetected && !hw.unified_memory && hw.gpu_vram_bytes.is_none() {
        let comfortable = required <= hw.total_ram_bytes.saturating_mul(3) / 5
            && required <= hw.available_ram_bytes
            && hw.memory_pressure != MemoryPressure::Critical;
        let (tier, label) = if comfortable {
            (Good, "Fits in system memory")
        } else {
            (Tight, "Tight on memory")
        };
        let mut result = decision(tier, label, "GPU VRAM undetected; estimated from system RAM");
        let cpu = cpu_bandwidth(&hw.cpu_name);
        // Keep fit uncertain while modeling the GPU portion with a conservative capacity.
        let speed = gpu_bandwidth(hw).map_or(cpu, |gpu| offload_bandwidth(required, 4 * GIB, gpu, cpu));
        result.estimated_tok_per_sec = estimate_speed(model, speed);
        return result;
    }

    let available_vram = hw.gpu_vram_bytes.map(|total| {
        if hw.unified_memory {
            total
        } else {
            hw.gpu_vram_used_bytes
                .map_or(total.saturating_mul(85) / 100, |used| total.saturating_sub(used))
        }
    });
    let fits = available_vram.map(|vram| required <= vram);
    let total = if hw.unified_memory && model.runtime == LocalRuntime::Mlx {
        hw.gpu_vram_bytes
            .unwrap_or(hw.total_ram_bytes)
            .min(hw.total_ram_bytes)
    } else if hw.unified_memory {
        hw.total_ram_bytes
    } else {
        // Discrete devices can offload part of an Ollama model. Leave room for the OS.
        hw.total_ram_bytes
            .saturating_sub(2 * GIB)
            .saturating_add(available_vram.unwrap_or(0))
    };
    let live = if hw.unified_memory {
        hw.available_ram_bytes
    } else {
        hw.available_ram_bytes.saturating_add(available_vram.unwrap_or(0))
    }
    .min(total);
    let mut result = if required > total {
        decision(
            Incompatible,
            "Insufficient memory",
            "The weights and runtime overhead exceed usable memory.",
        )
    } else if required > live || hw.memory_pressure == MemoryPressure::Critical {
        decision(
            Tight,
            "Tight on memory",
            "Close other apps or unload models to free memory.",
        )
    } else if required > live * 3 / 4
        || hw.memory_pressure == MemoryPressure::Warn
        || (!hw.unified_memory && fits == Some(false))
    {
        decision(
            Good,
            "Fits with limited headroom",
            "Use a shorter context if memory pressure rises.",
        )
    } else {
        decision(
            Great,
            "Fits comfortably",
            "There is room for model weights and runtime overhead.",
        )
    };
    result.fits_in_gpu = fits.unwrap_or(false);
    if result.tier != Incompatible && weights > 0 {
        let cpu = cpu_bandwidth(&hw.cpu_name);
        let bandwidth = if hw.unified_memory {
            hw.bandwidth_gbs.unwrap_or(cpu)
        } else if let Some(gpu) = gpu_bandwidth(hw) {
            let vram = available_vram.unwrap_or(4 * GIB);
            offload_bandwidth(required, vram, gpu, cpu)
        } else {
            cpu
        };
        result.estimated_tok_per_sec = estimate_speed(model, bandwidth);
    }
    result
}

#[cfg(target_os = "macos")]
fn sysctl(key: &str) -> Option<Vec<u8>> {
    let key = std::ffi::CString::new(key).ok()?;
    let mut len = 0;
    // SAFETY: first asks for the length, then provides a writable buffer of that length.
    unsafe {
        if libc::sysctlbyname(
            key.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        let mut bytes = vec![0u8; len];
        if libc::sysctlbyname(
            key.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        bytes.truncate(len);
        Some(bytes)
    }
}

#[cfg(target_os = "macos")]
fn sysctl_number(key: &str) -> Option<u64> {
    let bytes = sysctl(key)?;
    if let Ok(value) = <[u8; 8]>::try_from(bytes.as_slice()) {
        Some(u64::from_ne_bytes(value))
    } else {
        Some(u32::from_ne_bytes(bytes.try_into().ok()?).into())
    }
}

#[cfg(target_os = "macos")]
fn cpu_name() -> String {
    sysctl("machdep.cpu.brand_string")
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .trim_end_matches('\0')
                .to_owned()
        })
        .unwrap_or_else(|| std::env::consts::ARCH.into())
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc supplies the Mach host and task port APIs on macOS.
/// The available bytes are None when they could not be read.
fn memory() -> (u64, Option<u64>, MemoryPressure) {
    let total = sysctl_number("hw.memsize").unwrap_or(0);
    extern "C" {
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
    }
    // SAFETY: host_statistics64 receives its exact info type and length. Release our send right.
    let available = unsafe {
        let host = libc::mach_host_self();
        let mut stats = std::mem::zeroed::<libc::vm_statistics64>();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let result = libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        );
        mach_port_deallocate(libc::mach_task_self(), host);
        // sysconf answers -1 when it fails.
        let page = libc::sysconf(libc::_SC_PAGESIZE);
        if result == 0 && page > 0 {
            let page = page as u64;
            let reclaimable = u64::from(stats.inactive_count);
            let free = u64::from(stats.free_count);
            let occupied = (u64::from(stats.active_count)
                + u64::from(stats.wire_count)
                + u64::from(stats.compressor_page_count))
            .saturating_mul(page);
            Some((free + reclaimable + u64::from(stats.purgeable_count))
                .saturating_mul(page)
                .min(total.saturating_sub(
                    occupied.saturating_sub(u64::from(stats.purgeable_count) * page),
                )))
        } else {
            None
        }
    };
    let pressure = match sysctl_number("kern.memorystatus_vm_pressure_level") {
        Some(1) => MemoryPressure::Normal,
        Some(2) => MemoryPressure::Warn,
        Some(4) => MemoryPressure::Critical,
        _ => pressure_for(total, available.unwrap_or(0)),
    };
    (total, available, pressure)
}

#[cfg(target_os = "linux")]
fn cpu_name() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                matches!(key.trim(), "model name" | "Hardware").then(|| value.trim().to_owned())
            })
        })
        .unwrap_or_else(|| std::env::consts::ARCH.into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn cpu_name() -> String {
    std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| std::env::consts::ARCH.into())
}

#[cfg(target_os = "linux")]
fn memory() -> (u64, Option<u64>, MemoryPressure) {
    let (total, available) = meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
    (total, available, pressure_for(total, available.unwrap_or(0)))
}

/// Total and available bytes from /proc/meminfo; available is None when it has no such line.
#[cfg(any(target_os = "linux", test))]
fn meminfo(info: &str) -> (u64, Option<u64>) {
    let read = |key| {
        info.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name != key {
                return None;
            }
            value
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
                .map(|kib| kib * 1024)
        })
    };
    let total = read("MemTotal").unwrap_or(0);
    let available = read("MemAvailable")
        .or_else(|| read("MemFree"))
        .map(|available| available.min(total));
    (total, available)
}

#[cfg(windows)]
fn memory() -> (u64, Option<u64>, MemoryPressure) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: initialized length and writable memory of the Windows ABI type.
    if unsafe { GlobalMemoryStatusEx(&mut memory) }.is_err() {
        return (0, None, MemoryPressure::Normal);
    }
    (
        memory.ullTotalPhys,
        Some(memory.ullAvailPhys),
        pressure_for(memory.ullTotalPhys, memory.ullAvailPhys),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn memory() -> (u64, Option<u64>, MemoryPressure) {
    (0, None, MemoryPressure::Normal)
}

fn pressure_for(total: u64, available: u64) -> MemoryPressure {
    if available < total / 20 {
        MemoryPressure::Critical
    } else if available < total / 10 {
        MemoryPressure::Warn
    } else {
        MemoryPressure::Normal
    }
}

#[cfg(any(target_os = "linux", windows))]
type Gpu = (Option<String>, Option<u64>, Option<u64>);

#[cfg(any(target_os = "linux", windows))]
fn gpu() -> Gpu {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    static NVIDIA: Mutex<Option<(Instant, Option<Gpu>)>> = Mutex::new(None);
    let mut cache = super::lock(&NVIDIA);
    if cache.as_ref().is_none_or(|(at, reading)| {
        at.elapsed()
            >= if reading.is_some() {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(60)
            }
    }) {
        let reading = nvidia_gpu();
        *cache = Some((Instant::now(), reading));
    }
    let reading = cache.as_ref().and_then(|(_, reading)| reading.clone());
    drop(cache);
    #[cfg(windows)]
    let reading = reading.or_else(windows_gpu);
    #[cfg(target_os = "linux")]
    if let Some(amd) = linux_discrete_gpu() {
        if reading.as_ref().is_none_or(|nvidia| amd.1 > nvidia.1) {
            return amd;
        }
    }
    reading.unwrap_or_default()
}

#[cfg(any(target_os = "linux", windows))]
fn nvidia_gpu() -> Option<Gpu> {
    let path = super::installer::find_executable("nvidia-smi")?;
    let mut command = std::process::Command::new(path);
    command.args([
        "--query-gpu=name,memory.total,memory.used",
        "--format=csv,noheader,nounits",
    ]);
    let result = crate::workspace::run_process(
        command,
        "nvidia-smi",
        8192,
        std::time::Duration::from_millis(700),
    )
    .ok()?;
    if !result.status.success() || result.stdout.truncated {
        return None;
    }
    String::from_utf8_lossy(&result.stdout.bytes)
        .lines()
        .filter_map(|line| {
            let mut fields = line.rsplitn(3, ',').map(str::trim);
            let used = fields
                .next()?
                .parse::<u64>()
                .ok()
                .map(|mb| mb.saturating_mul(MIB));
            let total = fields.next()?.parse::<u64>().ok()?.saturating_mul(MIB);
            let name = fields.next()?.to_owned();
            Some((Some(name), Some(total), used))
        })
        .max_by_key(|gpu| gpu.1)
}

#[cfg(target_os = "linux")]
fn linux_discrete_gpu() -> Option<Gpu> {
    std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path().join("device");
            let read = |name| std::fs::read_to_string(path.join(name)).ok();
            let total: u64 = read("mem_info_vram_total").or_else(|| read("lmem_total_bytes"))
                .and_then(|value| value.trim().parse().ok()).unwrap_or_default();
            let used = read("mem_info_vram_used").and_then(|value| value.trim().parse().ok());
            let product = read("product_name").map(|value| value.trim().to_owned());
            let vendor = read("vendor");
            let device = read("device");
            let name = match (vendor.as_deref().map(str::trim), device.as_deref().map(str::trim), total / GIB) {
                (Some("0x8086"), Some("0xe20b"), _) => Some("Intel Arc B580".into()),
                (Some("0x8086"), Some("0x56a0"), _) => Some("Intel Arc A770".into()),
                (Some("0x1002"), Some("0x744c"), 24) => Some("AMD Radeon RX 7900 XTX".into()),
                (Some("0x1002"), Some("0x744c"), 20) => Some("AMD Radeon RX 7900 XT".into()),
                _ => product,
            };
            let bytes = (total > 0).then_some(total).or_else(|| name.as_deref().and_then(discrete_gpu_profile).map(|(_, bytes)| bytes));
            (name.is_some() || bytes.is_some()).then_some((name, bytes, used))
        })
        .max_by_key(|gpu| gpu.1)
}

#[cfg(windows)]
fn windows_gpu() -> Option<Gpu> {
    static ADAPTER: std::sync::OnceLock<Option<Gpu>> = std::sync::OnceLock::new();
    cached_adapter(&ADAPTER, read_windows_gpu)
}

#[cfg(any(windows, test))]
fn cached_adapter<T: Clone>(cache: &std::sync::OnceLock<Option<T>>, read: impl FnOnce() -> Option<T>) -> Option<T> {
    cache.get_or_init(read).clone()
}

#[cfg(windows)]
fn read_windows_gpu() -> Option<Gpu> {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("powershell.exe");
    command.creation_flags(0x0800_0000).args([
        "-NoProfile", "-NonInteractive", "-Command",
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new(); Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name",
    ]);
    let output = crate::workspace::run_process(command, "Graphics adapter lookup", 8192,
        std::time::Duration::from_secs(2)).ok()?;
    if !output.status.success() || output.stdout.truncated {
        return None;
    }
    String::from_utf8_lossy(&output.stdout.bytes).lines().map(str::trim)
        .filter_map(|name| {
            let profile = discrete_gpu_profile(name);
            let lower = name.to_ascii_lowercase();
            let discrete = ["geforce rtx ", "geforce gtx ", "radeon rx ", "radeon pro ", "intel arc a", "intel arc b"]
                .iter().any(|prefix| lower.contains(prefix));
            (profile.is_some() || discrete).then(|| (Some(name.to_owned()), profile.map(|(_, bytes)| bytes), None))
        })
        .max_by_key(|gpu| gpu.1)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn gpu() -> (Option<String>, Option<u64>, Option<u64>) {
    (None, None, None)
}

pub(super) fn disk_free(path: &Path) -> Option<u64> {
    let path = path.ancestors().find(|path| path.is_dir())?;
    platform_disk_free(path)
}

#[cfg(unix)]
fn platform_disk_free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: path is NUL-terminated and the OS fills the statvfs struct on success.
    unsafe {
        let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        let info = info.assume_init();
        // libc's field widths vary by target.
        #[allow(clippy::unnecessary_cast)]
        let free = (info.f_bavail as u64).saturating_mul(info.f_frsize as u64);
        Some(free)
    }
}

#[cfg(windows)]
fn platform_disk_free(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // SAFETY: UTF-16 path is NUL-terminated, and optional outputs may be omitted.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR::from_raw(path.as_ptr()),
            Some(&mut available),
            None,
            None,
        )
    }
    .ok()
    .map(|()| available)
}

#[cfg(not(any(unix, windows)))]
fn platform_disk_free(_: &Path) -> Option<u64> {
    None
}


#[cfg(test)]
#[test]
fn m5_and_desktop_gpu_bandwidth_produce_hardware_specific_estimates() {
    for (name, ram, expected) in [("Apple M5", 16, 153.0), ("Apple M5 Pro", 24, 307.0),
        ("Apple M5 Max", 36, 460.0), ("Apple M5 Max", 48, 614.0), ("Apple M5 Ultra", 128, 1200.0)] {
        assert_eq!(apple_bandwidth(name, ram * GIB), Some(expected));
    }
    for (name, expected) in [
        ("NVIDIA GeForce RTX 5090", 1792.0), ("NVIDIA RTX 4070 Ti SUPER", 672.0),
        ("AMD Radeon RX 9070 XT", 640.0), ("AMD Radeon RX 7900 XTX", 960.0),
        ("Intel(R) Arc(TM) B580 Graphics", 456.0), ("Intel Arc A770", 512.0),
    ] {
        assert_eq!(discrete_gpu_bandwidth(name), Some(expected));
    }
    assert_eq!(discrete_gpu_bandwidth("NVIDIA GeForce RTX 4090 Laptop GPU"), Some(576.0));
    assert_eq!(discrete_gpu_profile("NVIDIA GeForce RTX 4060 Ti"), Some((288.0, 8 * GIB)));
    assert!(cpu_bandwidth("Intel Core Ultra 7 265K") > cpu_bandwidth("Intel Core i7-8700K"));
    let model = &super::catalog::matching(LocalRuntime::Ollama, "qwen3-coder:30b").unwrap().model;
    let mut hardware = SystemHardware {
        os: "windows".into(), gpu_name: Some("NVIDIA GeForce RTX 5090".into()),
        gpu_vram_bytes: Some(32 * GIB), available_ram_bytes: 48 * GIB,
        total_ram_bytes: 64 * GIB, ..Default::default()
    };
    let discrete = evaluate_with_undetected_vram(model, &hardware, EndpointScope::Loopback, true);
    hardware.os = "linux".into();
    hardware.gpu_vram_bytes = None;
    let cpu = evaluate_with_undetected_vram(model, &hardware, EndpointScope::Loopback, true);
    assert!(discrete.fits_in_gpu);
    assert!(discrete.estimated_tok_per_sec.unwrap() > cpu.estimated_tok_per_sec.unwrap());
}

#[test]
fn memory_reading_is_plausible_on_this_machine() {
    let (total, available, _) = super::LocalModelsState::memory_reading().expect("memory is readable here");
    assert!(total > GIB / 4 && available <= total);
}

#[test]
fn no_memory_left_is_a_reading_and_a_failed_call_is_not() {
    assert_eq!(reading(8 * GIB, Some(0), true), Some((8 * GIB, 0, true)));
    assert_eq!(reading(8 * GIB, Some(0), false), Some((8 * GIB, 0, false)));
    assert_eq!(reading(8 * GIB, None, true), None);
    assert_eq!(reading(0, Some(0), false), None);
    // Linux: a line that says 0 is an answer; a missing or unreadable one is not.
    assert_eq!(meminfo("MemTotal: 8 kB\nMemFree: 4 kB\nMemAvailable: 0 kB\n"), (8192, Some(0)));
    assert_eq!(meminfo("MemTotal: 8 kB\nMemFree: 4 kB\n"), (8192, Some(4096)));
    assert_eq!(meminfo("MemTotal: 8 kB\nMemAvailable: ?\n"), (8192, None));
    assert_eq!(meminfo(""), (0, None));
}

#[test]
fn windows_adapter_lookup_remembers_a_name_or_a_missing_adapter() {
    for adapter in [Some("Radeon RX 7900 XTX"), None] {
        let cache = std::sync::OnceLock::new();
        assert_eq!(cached_adapter(&cache, || adapter), adapter);
        assert_eq!(cached_adapter(&cache, || panic!("the static lookup ran again")), adapter);
    }
}

#[test]
fn mobile_and_unlisted_gpu_estimates_use_discrete_bandwidth() {
    let mut model = super::catalog::matching(LocalRuntime::Ollama, "qwen3-coder:30b").unwrap().model.clone();
    model.download_bytes = 4 * GIB;
    model.ram_required_bytes = 6 * GIB;
    model.active_params_billions = None;
    let mut hw = SystemHardware { total_ram_bytes: 64 * GIB, available_ram_bytes: 32 * GIB,
        gpu_name: Some("NVIDIA GeForce RTX 4090 Laptop GPU".into()), gpu_vram_bytes: Some(16 * GIB),
        ..Default::default() };
    let speed = |hw: &SystemHardware| evaluate_with_undetected_vram(&model, hw, EndpointScope::Loopback, true)
        .estimated_tok_per_sec.unwrap();
    let laptop = speed(&hw);
    assert!((50.0..=120.0).contains(&laptop));
    hw.gpu_name = Some("Unlisted discrete GPU".into());
    let unlisted = speed(&hw);
    hw.gpu_vram_bytes = None;
    let undetected = speed(&hw);
    hw.gpu_name = None;
    let cpu = speed(&hw);
    assert!(laptop > unlisted && unlisted > undetected && undetected > cpu);
    assert_eq!(default_gpu_bandwidth(Some(24 * GIB)), 672.0);
    assert_eq!(discrete_gpu_bandwidth("AMD Radeon RX 7900M"), Some(576.0));
}
