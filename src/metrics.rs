use std::time::{Duration, Instant};

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

pub struct Metrics {
    sys: System,
    last_refresh: Instant,
    pub cpu_percent: u8,
    pub mem_percent: u8,
}

impl Metrics {
    pub fn new() -> Self {
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        );
        sys.refresh_memory();
        let mem_percent = compute_mem_percent(&sys);

        Self {
            sys,
            last_refresh: Instant::now() - REFRESH_INTERVAL,
            cpu_percent: 0,
            mem_percent,
        }
    }

    pub fn refresh_if_due(&mut self) -> bool {
        if self.last_refresh.elapsed() < REFRESH_INTERVAL {
            return false;
        }
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.cpu_percent = self.sys.global_cpu_usage().round().clamp(0.0, 100.0) as u8;
        self.mem_percent = compute_mem_percent(&self.sys);
        self.last_refresh = Instant::now();
        true
    }
}

fn compute_mem_percent(sys: &System) -> u8 {
    let total = sys.total_memory();
    if total == 0 {
        return 0;
    }
    ((sys.used_memory() as f64 / total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}
