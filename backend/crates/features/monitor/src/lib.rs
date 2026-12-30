mod sampler;

use minicode_kernel::LogCause;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_platform::gpu::{GpuReadError, GpuReading};
use minicode_protocol::monitor::{
    CpuStats, DiskStats, GpuStats, MachineStats, MemoryStats, MonitorStatsTopic,
};
use minicode_runtime::{Module, ModuleId, Registrar};
use sysinfo::{MemoryRefreshKind, System};
use tokio::time::Instant;

const PURGEABLE_REFRESH: Duration = Duration::from_secs(60);

pub trait StatsSource: Send + Sync {
    fn sample(&self) -> BoxFuture<'_, MachineStats>;
    fn warm_up(&self) -> BoxFuture<'_, ()>;
}

pub trait GpuReader: Send + Sync {
    fn read(&self) -> BoxFuture<'_, Result<Vec<GpuReading>, GpuReadError>>;
}

pub struct PlatformGpuReader;

impl GpuReader for PlatformGpuReader {
    fn read(&self) -> BoxFuture<'_, Result<Vec<GpuReading>, GpuReadError>> {
        minicode_platform::gpu::read_gpus().boxed()
    }
}

struct Metrics {
    system: System,
    last_gpus: Vec<GpuReading>,
    warned: bool,
    purgeable: Purgeable,
}

#[derive(Default)]
struct Purgeable {
    read_at: Option<Instant>,
    bytes: u64,
}

impl Purgeable {
    fn bytes(&mut self, now: Instant, read: impl FnOnce() -> std::io::Result<u64>) -> u64 {
        if self
            .read_at
            .is_some_and(|at| now.saturating_duration_since(at) < PURGEABLE_REFRESH)
        {
            return self.bytes;
        }
        self.read_at = Some(now);
        self.bytes = read().unwrap_or_else(|error| {
            tracing::warn!(event = "monitor.disk", error_kind = %error.cause(), "home volume purgeable space unavailable");
            0
        });
        self.bytes
    }
}

fn disk_stats(total_bytes: u64, available_bytes: u64, purgeable_bytes: u64) -> DiskStats {
    let free = available_bytes
        .saturating_add(purgeable_bytes)
        .min(total_bytes);
    DiskStats {
        used_bytes: total_bytes - free,
        total_bytes,
    }
}

pub struct SystemStatsSource {
    home: PathBuf,
    gpus: Arc<dyn GpuReader>,
    metrics: Mutex<Metrics>,
}

impl SystemStatsSource {
    pub fn new(home: PathBuf, gpus: Arc<dyn GpuReader>) -> Self {
        Self {
            home,
            gpus,
            metrics: Mutex::new(Metrics {
                system: System::new(),
                last_gpus: vec![],
                warned: false,
                purgeable: Purgeable::default(),
            }),
        }
    }
}

impl StatsSource for SystemStatsSource {
    fn warm_up(&self) -> BoxFuture<'_, ()> {
        async {
            let mut metrics = self.metrics.lock().expect("metrics lock poisoned");
            metrics.system.refresh_cpu_usage();
            metrics.last_gpus.clear();
            metrics.warned = false;
            metrics.purgeable = Purgeable::default();
        }
        .boxed()
    }

    fn sample(&self) -> BoxFuture<'_, MachineStats> {
        async {
            let gpus = self.gpus.read().await;
            let mut metrics = self.metrics.lock().expect("metrics lock poisoned");
            let gpus = match gpus {
                Ok(gpus) => {
                    metrics.last_gpus = gpus.clone();
                    gpus
                }
                Err(error) => {
                    if !metrics.warned {
                        tracing::warn!(event = "monitor.gpu", error_kind = %error.cause(), "GPU load unavailable");
                        metrics.warned = true;
                    }
                    metrics.last_gpus.iter().cloned().map(|mut gpu| {
                        gpu.usage_percent = None;
                        gpu
                    }).collect()
                }
            };
            let disk = match minicode_platform::disk_usage(&self.home) {
                Ok((total_bytes, available_bytes)) if total_bytes > 0 => {
                    let purgeable = metrics.purgeable.bytes(Instant::now(), || {
                        minicode_platform::disk_purgeable(&self.home)
                    });
                    Some(disk_stats(total_bytes, available_bytes, purgeable))
                }
                Ok(_) => None,
                Err(error) => {
                    tracing::warn!(event = "monitor.disk", error_kind = %error.cause(), "home filesystem space unavailable");
                    None
                }
            };
            let system = &mut metrics.system;
            system.refresh_cpu_usage();
            system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
            MachineStats {
                cpu: CpuStats {
                    model: system.cpus().first().map(|cpu| cpu.brand().to_owned()).unwrap_or_default(),
                    cores: system.cpus().len().try_into().expect("logical CPU count fits u32"),
                    usage_percent: system.global_cpu_usage().round().clamp(0.0, 100.0) as u8,
                },
                memory: MemoryStats { used_bytes: system.used_memory(), total_bytes: system.total_memory() },
                disk,
                gpus: gpus.into_iter().map(|gpu| GpuStats {
                    name: gpu.name, usage_percent: gpu.usage_percent,
                    memory_used_bytes: gpu.memory_used_bytes, memory_total_bytes: gpu.memory_total_bytes,
                }).collect(),
            }
        }.boxed()
    }
}

pub struct MonitorModule {
    sampler: Arc<sampler::SamplerState>,
}

impl MonitorModule {
    pub fn new(source: Arc<dyn StatsSource>) -> Arc<Self> {
        Arc::new(Self {
            sampler: sampler::SamplerState::new(source),
        })
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<minicode_runtime::TopicItem> {
        self.sampler.subscribe()
    }
}

impl Module for MonitorModule {
    const ID: ModuleId = "monitor";

    fn api(api: &mut Registrar<Self>) {
        api.watch_topic::<MonitorStatsTopic, _, _>(|m, _ctx, _params| async move {
            Ok(m.sampler.subscribe())
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        self.sampler.stop().boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct ScriptedGpu(Mutex<VecDeque<Result<Vec<GpuReading>, GpuReadError>>>);
    impl GpuReader for ScriptedGpu {
        fn read(&self) -> BoxFuture<'_, Result<Vec<GpuReading>, GpuReadError>> {
            async { self.0.lock().unwrap().pop_front().unwrap() }.boxed()
        }
    }

    #[tokio::test]
    async fn gpu_failure_reuses_last_list_with_unknown_usage() {
        let home = tempfile::tempdir().unwrap();
        let gpu = GpuReading {
            name: "GPU".into(),
            usage_percent: Some(73),
            memory_used_bytes: Some(1024),
            memory_total_bytes: Some(4096),
        };
        let reader = Arc::new(ScriptedGpu(Mutex::new(VecDeque::from([
            Err(GpuReadError::Timeout),
            Ok(vec![gpu]),
            Err(GpuReadError::Timeout),
        ]))));
        let source = SystemStatsSource::new(home.path().to_owned(), reader);
        source.warm_up().await;
        assert!(source.sample().await.gpus.is_empty());
        let first = source.sample().await.gpus;
        assert_eq!(first[0].usage_percent, Some(73));
        let second = source.sample().await.gpus;
        assert_eq!(
            second,
            vec![GpuStats {
                usage_percent: None,
                ..first[0].clone()
            }]
        );
        let json = serde_json::to_value(&second).unwrap();
        assert!(json[0]["usagePercent"].is_null());
        assert!(json[0].get("usagePercent").is_some());
    }

    #[test]
    fn purgeable_space_is_read_again_once_a_minute() {
        let start = Instant::now();
        let mut purgeable = Purgeable::default();
        let mut reads = 0;
        let mut read = |result: std::io::Result<u64>| {
            reads += 1;
            result
        };
        assert_eq!(purgeable.bytes(start, || read(Ok(40))), 40);
        let later = start + PURGEABLE_REFRESH - Duration::from_millis(1);
        assert_eq!(purgeable.bytes(later, || read(Ok(99))), 40);
        let due = start + PURGEABLE_REFRESH;
        assert_eq!(
            purgeable.bytes(due, || read(Err(std::io::Error::other("gone")))),
            0
        );
        assert_eq!(purgeable.bytes(due + PURGEABLE_REFRESH, || read(Ok(7))), 7);
        assert_eq!(reads, 3);
    }

    #[test]
    fn purgeable_space_counts_as_free() {
        assert_eq!(
            disk_stats(1000, 600, 100),
            DiskStats {
                used_bytes: 300,
                total_bytes: 1000
            }
        );
        assert_eq!(disk_stats(1000, 600, u64::MAX).used_bytes, 0);
    }

    #[tokio::test]
    async fn unreadable_home_reports_no_disk() {
        let home = tempfile::tempdir().unwrap();
        let missing = home.path().join("missing");
        let reader = Arc::new(ScriptedGpu(Mutex::new(VecDeque::from([
            Ok(vec![]),
            Ok(vec![]),
        ]))));
        let source = SystemStatsSource::new(missing, reader);
        source.warm_up().await;
        let sample = source.sample().await;
        assert_eq!(sample.disk, None);
        let json = serde_json::to_value(&sample).unwrap();
        assert!(json.get("disk").is_some_and(serde_json::Value::is_null));
        let readable = SystemStatsSource::new(
            home.path().to_owned(),
            Arc::new(ScriptedGpu(Mutex::new(VecDeque::from([
                Ok(vec![]),
                Ok(vec![]),
            ])))),
        );
        readable.warm_up().await;
        assert!(
            readable
                .sample()
                .await
                .disk
                .is_some_and(|disk| disk.total_bytes > 0)
        );
    }
}
