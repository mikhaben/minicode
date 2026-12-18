#[cfg(any(target_os = "linux", test))]
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuReading {
    pub name: String,
    pub usage_percent: Option<u8>,
    pub memory_used_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum GpuReadError {
    #[error("GPU tool exceeded its 1 s deadline")]
    Timeout,
    #[error("GPU tool exited with code {0}")]
    Exit(i32),
    #[error("GPU tool output limit exceeded: gpu_tool_output={limit}, asked for {actual}")]
    Limit { limit: u64, actual: u64 },
    #[error("GPU read failed: {0}")]
    Io(String),
}

impl minicode_kernel::LogCause for GpuReadError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            GpuReadError::Timeout => "gpu.timeout".into(),
            GpuReadError::Exit(code) => format!("gpu.exit.{code}").into(),
            GpuReadError::Limit { .. } => "limit.gpu_tool_output".into(),
            GpuReadError::Io(_) => "gpu.io".into(),
        }
    }
}

pub async fn read_gpus() -> Result<Vec<GpuReading>, GpuReadError> {
    if minicode_kernel::testing::test_mode() {
        return Ok(vec![]);
    }
    crate::os::read_gpus().await
}

#[cfg(any(target_os = "linux", test))]
fn percent(text: &str) -> Option<u8> {
    let value = text.trim().parse::<f64>().ok()?;
    value
        .is_finite()
        .then(|| value.round().clamp(0.0, 100.0) as u8)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_nvidia_smi(csv: &str) -> Vec<GpuReading> {
    csv.lines()
        .filter_map(|line| {
            let fields = line.split(',').map(str::trim).collect::<Vec<_>>();
            let [name, usage, used, total] = fields.as_slice() else {
                return None;
            };
            let mib = |field: &str| field.parse::<u64>().ok()?.checked_mul(1024 * 1024);
            Some(GpuReading {
                name: (*name).to_owned(),
                usage_percent: percent(usage),
                memory_used_bytes: mib(used),
                memory_total_bytes: mib(total),
            })
        })
        .collect()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_amd_sysfs(drm_root: &Path) -> Vec<GpuReading> {
    let Ok(entries) = std::fs::read_dir(drm_root) else {
        return vec![];
    };
    let mut cards = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let number = name.to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
            Some((number, entry.path().join("device")))
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(number, _)| *number);
    cards
        .into_iter()
        .filter_map(|(number, device)| {
            let busy = std::fs::read_to_string(device.join("gpu_busy_percent")).ok()?;
            let bytes = |name| {
                std::fs::read_to_string(device.join(name))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            };
            Some(GpuReading {
                name: std::fs::read_to_string(device.join("product_name"))
                    .ok()
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| format!("AMD GPU {number}")),
                usage_percent: percent(&busy),
                memory_used_bytes: bytes("mem_info_vram_used"),
                memory_total_bytes: bytes("mem_info_vram_total"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_gpus_spawns_nothing_in_test_mode() {
        assert!(
            minicode_kernel::testing::test_mode(),
            "run with MINICODE_TEST=1"
        );
        assert_eq!(read_gpus().await.unwrap(), vec![]);
    }

    #[test]
    fn parses_nvidia_smi_csv() {
        let readings = parse_nvidia_smi(
            "NVIDIA RTX 4090, 52, 1024, 24576\nNVIDIA T4, [N/A], invalid, 15360\n",
        );
        assert_eq!(
            readings,
            vec![
                GpuReading {
                    name: "NVIDIA RTX 4090".into(),
                    usage_percent: Some(52),
                    memory_used_bytes: Some(1_073_741_824),
                    memory_total_bytes: Some(25_769_803_776)
                },
                GpuReading {
                    name: "NVIDIA T4".into(),
                    usage_percent: None,
                    memory_used_bytes: None,
                    memory_total_bytes: Some(16_106_127_360)
                },
            ]
        );
    }

    #[test]
    fn reads_amd_sysfs() {
        let dir = tempfile::tempdir().unwrap();
        for card in ["card0", "card1", "card2", "card0-DP-1"] {
            std::fs::create_dir_all(dir.path().join(card).join("device")).unwrap();
        }
        let device = dir.path().join("card0/device");
        for (name, data) in [
            ("gpu_busy_percent", "42\n"),
            ("mem_info_vram_used", "1024\n"),
            ("mem_info_vram_total", "4096\n"),
            ("product_name", "AMD Radeon\n"),
        ] {
            std::fs::write(device.join(name), data).unwrap();
        }
        std::fs::write(dir.path().join("card2/device/gpu_busy_percent"), "invalid").unwrap();
        std::fs::write(dir.path().join("card0-DP-1/device/gpu_busy_percent"), "1").unwrap();
        assert_eq!(
            read_amd_sysfs(dir.path()),
            vec![
                GpuReading {
                    name: "AMD Radeon".into(),
                    usage_percent: Some(42),
                    memory_used_bytes: Some(1024),
                    memory_total_bytes: Some(4096)
                },
                GpuReading {
                    name: "AMD GPU 2".into(),
                    usage_percent: None,
                    memory_used_bytes: None,
                    memory_total_bytes: None
                },
            ]
        );
    }
}
