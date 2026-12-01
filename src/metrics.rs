use std::collections::VecDeque;
use std::time::Duration;

use sysinfo::{Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

const HISTORY_LIMIT: usize = 120;

#[derive(Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub executable: Option<String>,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub status: String,
}

#[derive(Clone, Default)]
pub struct MetricSample {
    pub cpu_percent: f32,
    pub memory_used: u64,
    pub memory_total: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub network_received_bytes: u64,
    pub network_transmitted_bytes: u64,
    pub per_core: Vec<f32>,
}

pub struct Metrics {
    system: System,
    disks: Disks,
    networks: Networks,
    processes: Vec<ProcessInfo>,
    history: VecDeque<MetricSample>,
    latest: MetricSample,
    host_name: String,
    os_name: String,
    kernel_version: String,
    cpu_brand: String,
    cpu_count: usize,
    swap_used: u64,
    swap_total: u64,
}

impl Metrics {
    pub fn new() -> Self {
        let mut system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(sysinfo::CpuRefreshKind::everything())
                .with_memory(sysinfo::MemoryRefreshKind::everything())
                .with_processes(ProcessRefreshKind::everything()),
        );
        system.refresh_cpu_all();
        system.refresh_memory();
        system.refresh_processes(ProcessesToUpdate::All, true);

        let mut metrics = Self {
            system,
            disks: Disks::new_with_refreshed_list(),
            networks: Networks::new_with_refreshed_list(),
            processes: Vec::new(),
            history: VecDeque::with_capacity(HISTORY_LIMIT),
            latest: MetricSample::default(),
            host_name: System::host_name().unwrap_or_else(|| "Unknown host".into()),
            os_name: System::name().unwrap_or_else(|| std::env::consts::OS.into()),
            kernel_version: System::kernel_version().unwrap_or_else(|| "Unknown".into()),
            cpu_brand: String::new(),
            cpu_count: 0,
            swap_used: 0,
            swap_total: 0,
        };
        metrics.refresh(Duration::from_secs(1));
        metrics
    }

    pub fn refresh(&mut self, sample_interval: Duration) {
        self.system.refresh_cpu_all();
        self.system.refresh_memory();
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        self.disks.refresh(true);
        self.networks.refresh(true);

        let cpus = self.system.cpus();
        let per_core: Vec<f32> = cpus.iter().map(|cpu| cpu.cpu_usage()).collect();
        let cpu_percent = if per_core.is_empty() {
            0.0
        } else {
            per_core.iter().sum::<f32>() / per_core.len() as f32
        };

        let mut disk_read_bytes = 0u64;
        let mut disk_write_bytes = 0u64;
        for disk in self.disks.iter() {
            let usage = disk.usage();
            disk_read_bytes = disk_read_bytes.saturating_add(usage.read_bytes);
            disk_write_bytes = disk_write_bytes.saturating_add(usage.written_bytes);
        }

        let mut network_received_bytes = 0u64;
        let mut network_transmitted_bytes = 0u64;
        for (_, network) in self.networks.iter() {
            network_received_bytes = network_received_bytes.saturating_add(network.received());
            network_transmitted_bytes =
                network_transmitted_bytes.saturating_add(network.transmitted());
        }

        self.latest = MetricSample {
            cpu_percent,
            memory_used: self.system.used_memory(),
            memory_total: self.system.total_memory(),
            disk_read_bytes: bytes_per_second(disk_read_bytes, sample_interval),
            disk_write_bytes: bytes_per_second(disk_write_bytes, sample_interval),
            network_received_bytes: bytes_per_second(network_received_bytes, sample_interval),
            network_transmitted_bytes: bytes_per_second(network_transmitted_bytes, sample_interval),
            per_core,
        };
        self.history.push_back(self.latest.clone());
        if self.history.len() > HISTORY_LIMIT {
            self.history.pop_front();
        }

        self.cpu_count = cpus.len();
        self.cpu_brand = cpus
            .first()
            .map(|cpu| cpu.brand().trim().to_owned())
            .unwrap_or_default();
        self.swap_used = self.system.used_swap();
        self.swap_total = self.system.total_swap();

        self.processes = self
            .system
            .processes()
            .values()
            .map(|process| ProcessInfo {
                pid: process.pid().as_u32(),
                parent_pid: process.parent().map(|pid| pid.as_u32()),
                name: process.name().to_string_lossy().into_owned(),
                executable: process
                    .exe()
                    .map(|path| path.to_string_lossy().into_owned()),
                cpu_percent: process.cpu_usage(),
                memory_bytes: process.memory(),
                virtual_memory_bytes: process.virtual_memory(),
                status: format!("{:?}", process.status()),
            })
            .collect();
        self.processes.sort_by(|left, right| {
            right
                .cpu_percent
                .total_cmp(&left.cpu_percent)
                .then_with(|| left.name.cmp(&right.name))
        });
    }

    pub fn latest(&self) -> &MetricSample {
        &self.latest
    }

    pub fn history(&self) -> &VecDeque<MetricSample> {
        &self.history
    }

    pub fn processes(&self) -> &[ProcessInfo] {
        &self.processes
    }

    pub fn process_count(&self) -> usize {
        self.processes.len()
    }

    pub fn uptime_seconds(&self) -> u64 {
        System::uptime()
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn os_name(&self) -> &str {
        &self.os_name
    }

    pub fn kernel_version(&self) -> &str {
        &self.kernel_version
    }

    pub fn cpu_brand(&self) -> &str {
        &self.cpu_brand
    }

    pub fn cpu_count(&self) -> usize {
        self.cpu_count
    }

    pub fn swap_used(&self) -> u64 {
        self.swap_used
    }

    pub fn swap_total(&self) -> u64 {
        self.swap_total
    }

    pub fn terminate_process(&self, pid: u32) -> Result<(), String> {
        let process = self
            .system
            .process(sysinfo::Pid::from_u32(pid))
            .ok_or_else(|| format!("Process {pid} is no longer running."))?;
        if process.kill() {
            Ok(())
        } else {
            Err(format!(
                "The operating system refused to terminate process {pid}."
            ))
        }
    }
}

fn bytes_per_second(bytes: u64, interval: Duration) -> u64 {
    let seconds = interval.as_secs_f64().max(0.001);
    (bytes as f64 / seconds).round().min(u64::MAX as f64) as u64
}

#[cfg(test)]
mod tests {
    use super::bytes_per_second;
    use std::time::Duration;

    #[test]
    fn rates_are_normalized_to_a_second() {
        assert_eq!(bytes_per_second(100, Duration::from_millis(500)), 200);
        assert_eq!(bytes_per_second(100, Duration::from_secs(2)), 50);
    }

    #[test]
    fn zero_interval_is_bounded() {
        assert_eq!(bytes_per_second(100, Duration::ZERO), 100_000);
    }
}
