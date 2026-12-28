//! Zero-dependency `smi` / `npu-smi` monitoring command backed by hwmon and TS sysfs.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

const HWMON_CLASS: &str = "/sys/class/hwmon";
const TS_DIR: &str = "/sys/bus/platform/devices/500040000.ts";
const PROC_DIR: &str = "/proc";
const ZONE_ORDER: [&str; 5] = ["tz_aic", "tz_cpu", "tz_mata", "tz_io", "soc_max"];

const SMI_USAGE: &str = "\
Usage: npu-smi [info] [-w [SECS]] [-d] [-j] [--health] [--no-sample]

Options:
  -w, --watch [SECS]  Refresh continuously (default 1.0s)
  -d, --detail        Show all thermal zones, heartbeat, and compute counters
  -j, --json          Output machine-readable JSON
  --health            Print OK/FAULT/OFFLINE and exit 0 only if OK
  --no-sample         Skip the 100 ms utilization sample in one-shot mode
  -h, --help          Show this help message
";

#[derive(Debug, Default, Clone)]
pub struct Options {
    pub watch: Option<f64>,
    pub detail: bool,
    pub json: bool,
    pub health: bool,
    pub no_sample: bool,
    pub help: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Thermal {
    pub zones: Vec<(String, f64)>,
    pub fan_percent: Option<u32>,
}

impl Thermal {
    pub fn zone(&self, label: &str) -> Option<f64> {
        self.zones.iter().find(|(l, _)| l == label).map(|(_, v)| *v)
    }

    pub fn aic_temp(&self) -> Option<f64> {
        self.zone("tz_aic").or_else(|| self.zone("soc_max"))
    }
}

#[derive(Debug, Default, Clone)]
pub struct Status {
    pub ready: i64,
    pub ready_us: u64,
    pub hb_sent: u64,
    pub hb_received: u64,
    pub hb_fault: i64,
}

#[derive(Debug, Default, Clone)]
pub struct Compute {
    pub max_queues: u64,
    pub active_queues: u64,
    pub pinned_bytes: u64,
    pub max_mem_bytes: u64,
    pub sent: u64,
    pub received: u64,
    pub irqs: i64,
    pub warnings: u64,
    pub fault: i64,
    pub async_inflight: u64,
    pub busy_ns: u64,
}

#[derive(Debug, Clone)]
pub struct QueueRow {
    pub sq: u64,
    pub pasid: u64,
    pub pid: u32,
    pub pinned_bytes: u64,
    pub inflight: u64,
    pub fault: i64,
    pub process: String,
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let opts = parse_args(args)?;
    if opts.help {
        print!("{SMI_USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let thermal_root = PathBuf::from(HWMON_CLASS);
    let ts_root = PathBuf::from(TS_DIR);
    let proc_root = PathBuf::from(PROC_DIR);

    if opts.health {
        let status = read_status(&ts_root).map_err(|e| format!("read TS status: {e}"))?;
        let compute = read_compute(&ts_root).map_err(|e| format!("read TS compute: {e}"))?;
        let health = derive_health(status.ready, compute.fault, status.hb_fault);
        println!("{health}");
        return Ok(if health == "OK" { ExitCode::SUCCESS } else { ExitCode::from(1) });
    }

    if let Some(secs) = opts.watch {
        loop {
            let start = read_compute(&ts_root).ok();
            let t0 = Instant::now();
            thread::sleep(Duration::from_secs_f64(secs));
            let wall_s = t0.elapsed().as_secs_f64();
            let end = read_compute(&ts_root).map_err(|e| format!("read TS compute: {e}"))?;
            let (util, jobs_s) = match &start {
                Some(prev) => {
                    let dt_ns = wall_s * 1e9;
                    let busy = end.busy_ns.saturating_sub(prev.busy_ns) as f64;
                    let recv = end.received.saturating_sub(prev.received) as f64;
                    ((busy / dt_ns * 100.0).clamp(0.0, 100.0), recv / wall_s)
                }
                None => (0.0, 0.0),
            };
            let thermal = read_thermal(&thermal_root);
            let status = read_status(&ts_root).unwrap_or_default();
            let queues = read_queues(&ts_root, &proc_root).unwrap_or_default();
            print!("\x1b[2J\x1b[H");
            render(&opts, &thermal, &status, &end, Some(util), jobs_s, &queues);
            io::stdout().flush().map_err(|e| e.to_string())?;
        }
    }

    let thermal = read_thermal(&thermal_root);
    let status = read_status(&ts_root).map_err(|e| format!("read TS status: {e}"))?;
    let first = read_compute(&ts_root).map_err(|e| format!("read TS compute: {e}"))?;
    let (compute, util, jobs_s) = if opts.no_sample {
        (first, 0.0, 0.0)
    } else {
        let t0 = Instant::now();
        thread::sleep(Duration::from_millis(100));
        let second = read_compute(&ts_root).map_err(|e| format!("read TS compute: {e}"))?;
        let wall_ns = t0.elapsed().as_nanos() as f64;
        let busy = second.busy_ns.saturating_sub(first.busy_ns) as f64;
        let recv = second.received.saturating_sub(first.received) as f64;
        let u = (busy / wall_ns * 100.0).clamp(0.0, 100.0);
        let j = recv / (wall_ns / 1e9);
        (second, u, j)
    };
    let queues = read_queues(&ts_root, &proc_root).unwrap_or_default();
    render(&opts, &thermal, &status, &compute, Some(util), jobs_s, &queues);
    Ok(ExitCode::SUCCESS)
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "info" if i == 0 => {}
            "-w" | "--watch" => {
                let mut secs = 1.0;
                if let Some(next) = args.get(i + 1) {
                    if !next.starts_with('-') {
                        if let Ok(v) = next.parse::<f64>() {
                            if !(v > 0.0 && v.is_finite()) {
                                return Err(format!("invalid --watch interval {v}"));
                            }
                            secs = v;
                            i += 1;
                        }
                    }
                }
                opts.watch = Some(secs);
            }
            "-d" | "--detail" => opts.detail = true,
            "-j" | "--json" => opts.json = true,
            "--health" => opts.health = true,
            "--no-sample" => opts.no_sample = true,
            "-h" | "--help" => opts.help = true,
            other => return Err(format!("unknown smi argument {other:?}")),
        }
        i += 1;
    }
    Ok(opts)
}

fn derive_health(ready: i64, fault: i64, hb_fault: i64) -> &'static str {
    if ready != 1 {
        "OFFLINE"
    } else if fault != 0 || hb_fault != 0 {
        "FAULT"
    } else {
        "OK"
    }
}

fn parse_kv(text: &str) -> HashMap<&str, &str> {
    text.split_whitespace()
        .filter_map(|tok| tok.split_once('='))
        .collect()
}

fn kv_u64(kv: &HashMap<&str, &str>, key: &str) -> u64 {
    kv.get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn kv_i64(kv: &HashMap<&str, &str>, key: &str) -> i64 {
    kv.get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn read_thermal(root: &Path) -> Thermal {
    let mut out = Thermal::default();
    let Ok(entries) = fs::read_dir(root) else { return out };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(name) = fs::read_to_string(dir.join("name")) else { continue };
        if name.trim() != "hi1910b_hwmon" {
            continue;
        }
        for idx in 1..=5 {
            let label = fs::read_to_string(dir.join(format!("temp{idx}_label")))
                .unwrap_or_default()
                .trim()
                .to_string();
            let raw = fs::read_to_string(dir.join(format!("temp{idx}_input")))
                .unwrap_or_default();
            if let Ok(mc) = raw.trim().parse::<f64>() {
                let label = if label.is_empty() { format!("temp{idx}") } else { label };
                out.zones.push((label, mc / 1000.0));
            }
        }
        if let Ok(pwm) = fs::read_to_string(dir.join("pwm1")) {
            if let Ok(v) = pwm.trim().parse::<u32>() {
                out.fan_percent = Some((v.min(255) * 100 / 255).min(100));
            }
        }
        break;
    }
    out
}

fn read_status(ts_root: &Path) -> io::Result<Status> {
    let text = fs::read_to_string(ts_root.join("status"))?;
    let kv = parse_kv(&text);
    Ok(Status {
        ready: kv_i64(&kv, "ready"),
        ready_us: kv_u64(&kv, "ready_us"),
        hb_sent: kv_u64(&kv, "hb_sent"),
        hb_received: kv_u64(&kv, "hb_received"),
        hb_fault: kv_i64(&kv, "hb_fault"),
    })
}

fn read_compute(ts_root: &Path) -> io::Result<Compute> {
    let text = fs::read_to_string(ts_root.join("compute"))?;
    let kv = parse_kv(&text);
    Ok(Compute {
        max_queues: kv_u64(&kv, "max_queues"),
        active_queues: kv_u64(&kv, "active_queues"),
        pinned_bytes: kv_u64(&kv, "pinned_bytes"),
        max_mem_bytes: kv_u64(&kv, "max_mem_bytes"),
        sent: kv_u64(&kv, "sent"),
        received: kv_u64(&kv, "received"),
        irqs: kv_i64(&kv, "irqs"),
        warnings: kv_u64(&kv, "warnings"),
        fault: kv_i64(&kv, "fault"),
        async_inflight: kv_u64(&kv, "async_inflight"),
        busy_ns: kv_u64(&kv, "busy_ns"),
    })
}

fn read_queues(ts_root: &Path, proc_root: &Path) -> io::Result<Vec<QueueRow>> {
    let text = fs::read_to_string(ts_root.join("queues"))?;
    let mut rows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || !line.contains("sq=") {
            continue;
        }
        let kv = parse_kv(line);
        if !kv.contains_key("sq") {
            continue;
        }
        let pid = kv_u64(&kv, "pid") as u32;
        let process = fs::read_to_string(proc_root.join(pid.to_string()).join("comm"))
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "<unknown>".to_string());
        rows.push(QueueRow {
            sq: kv_u64(&kv, "sq"),
            pasid: kv_u64(&kv, "pasid"),
            pid,
            pinned_bytes: kv_u64(&kv, "pinned_bytes"),
            inflight: kv_u64(&kv, "inflight"),
            fault: kv_i64(&kv, "fault"),
            process,
        });
    }
    Ok(rows)
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 20) as f64
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn opt_f64(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "null".to_string())
}

fn opt_u32(v: Option<u32>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "null".to_string())
}

fn render(
    opts: &Options,
    thermal: &Thermal,
    status: &Status,
    compute: &Compute,
    util: Option<f64>,
    jobs_s: f64,
    queues: &[QueueRow],
) {
    let health = derive_health(status.ready, compute.fault, status.hb_fault);
    if opts.json {
        print_json(health, thermal, status, compute, util, jobs_s, queues);
        return;
    }
    println!("hi1910b-npu-smi | Ascend 310B1 (Hi1910B) | API v1");
    let temp_s = thermal.aic_temp().map(|t| format!("{t:.1} C")).unwrap_or_else(|| "N/A".into());
    let fan_s = thermal.fan_percent.map(|p| format!("{p}%")).unwrap_or_else(|| "N/A".into());
    let util_s = util.map(|u| format!("{u:.1}%")).unwrap_or_else(|| "N/A".into());
    let queues_s = format!("{}/{}", compute.active_queues, compute.max_queues);
    let mem_s = format!("{:.1}/{:.0} MiB", mib(compute.pinned_bytes), mib(compute.max_mem_bytes));
    let headers = ["NPU", "Name", "Health", "AIC Temp", "Fan", "AICore", "Queues", "Memory-Usage"];
    let row = [
        "0".to_string(),
        "Ascend 310B1".to_string(),
        health.to_string(),
        temp_s,
        fan_s,
        util_s,
        queues_s,
        mem_s,
    ];
    print_table(&headers, &[row]);

    println!("\nActive Processes:");
    if queues.is_empty() {
        println!("No running processes found");
    } else {
        let pheaders = ["PID", "Process", "SQ", "PASID", "Memory(MiB)", "Inflight", "Fault"];
        let prows: Vec<[String; 7]> = queues
            .iter()
            .map(|q| {
                [
                    q.pid.to_string(),
                    q.process.clone(),
                    q.sq.to_string(),
                    q.pasid.to_string(),
                    format!("{:.1}", mib(q.pinned_bytes)),
                    q.inflight.to_string(),
                    q.fault.to_string(),
                ]
            })
            .collect();
        print_table(&pheaders, &prows);
    }

    if opts.detail {
        println!("\nDetails:");
        for label in ZONE_ORDER {
            if let Some(t) = thermal.zone(label) {
                println!("  {label:<10}: {t:.2} C");
            }
        }
        for (label, t) in &thermal.zones {
            if !ZONE_ORDER.contains(&label.as_str()) {
                println!("  {label:<10}: {t:.2} C");
            }
        }
        println!("  TSCH ready_us: {}", status.ready_us);
        println!("  heartbeat:     sent={} received={} hb_fault={}", status.hb_sent, status.hb_received, status.hb_fault);
        println!("  compute:       sent={} received={} irqs={} warnings={} async_inflight={} jobs/s={:.2}",
            compute.sent, compute.received, compute.irqs, compute.warnings, compute.async_inflight, jobs_s);
    }
}

#[allow(clippy::too_many_arguments)]
fn print_json(
    health: &str,
    thermal: &Thermal,
    status: &Status,
    compute: &Compute,
    util: Option<f64>,
    jobs_s: f64,
    queues: &[QueueRow],
) {
    let zones: Vec<String> = thermal
        .zones
        .iter()
        .map(|(k, v)| format!("{}:{v:.2}", json_str(k)))
        .collect();
    let procs: Vec<String> = queues
        .iter()
        .map(|q| {
            format!(
                "{{\"pid\":{},\"process\":{},\"sq\":{},\"pasid\":{},\"pinned_bytes\":{},\"inflight\":{},\"fault\":{}}}",
                q.pid,
                json_str(&q.process),
                q.sq,
                q.pasid,
                q.pinned_bytes,
                q.inflight,
                q.fault
            )
        })
        .collect();
    println!(
        concat!(
            "{{\"device\":\"Ascend 310B1\",\"api_version\":1,\"health\":{},",
            "\"aic_temp_c\":{},\"fan_percent\":{},\"aicore_percent\":{},\"jobs_per_sec\":{:.2},",
            "\"thermal\":{{{}}},\"ts\":{{\"ready\":{},\"ready_us\":{},\"hb_sent\":{},\"hb_received\":{},\"hb_fault\":{}}},",
            "\"compute\":{{\"max_queues\":{},\"active_queues\":{},\"pinned_bytes\":{},\"max_mem_bytes\":{},\"sent\":{},\"received\":{},\"irqs\":{},\"warnings\":{},\"fault\":{},\"async_inflight\":{}}},",
            "\"processes\":[{}]}}"
        ),
        json_str(health),
        opt_f64(thermal.aic_temp()),
        opt_u32(thermal.fan_percent),
        opt_f64(util),
        jobs_s,
        zones.join(","),
        status.ready,
        status.ready_us,
        status.hb_sent,
        status.hb_received,
        status.hb_fault,
        compute.max_queues,
        compute.active_queues,
        compute.pinned_bytes,
        compute.max_mem_bytes,
        compute.sent,
        compute.received,
        compute.irqs,
        compute.warnings,
        compute.fault,
        compute.async_inflight,
        procs.join(",")
    );
}

fn print_table<const N: usize>(headers: &[&str; N], rows: &[[String; N]]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.len());
        }
    }
    let border: String = {
        let mut s = String::from("+");
        for w in &widths {
            s.push_str(&"-".repeat(w + 2));
            s.push('+');
        }
        s
    };
    println!("{border}");
    let mut line = String::from("|");
    for (i, h) in headers.iter().enumerate() {
        line.push_str(&format!(" {:<width$} |", h, width = widths[i]));
    }
    println!("{line}");
    println!("{border}");
    for row in rows {
        let mut line = String::from("|");
        for (i, cell) in row.iter().enumerate() {
            line.push_str(&format!(" {:<width$} |", cell, width = widths[i]));
        }
        println!("{line}");
    }
    println!("{border}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("hi1910b-smi-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn parse_and_health_and_thermal() {
        let root = temp_root("sysfs");
        let hwm = root.join("hwmon2");
        fs::create_dir_all(&hwm).unwrap();
        fs::write(hwm.join("name"), "hi1910b_hwmon\n").unwrap();
        for (i, (label, mc)) in [("tz_aic", 45600), ("tz_cpu", 42000), ("tz_mata", 41000), ("tz_io", 39000), ("soc_max", 46000)]
            .iter()
            .enumerate()
        {
            fs::write(hwm.join(format!("temp{}_label", i + 1)), label).unwrap();
            fs::write(hwm.join(format!("temp{}_input", i + 1)), mc.to_string()).unwrap();
        }
        fs::write(hwm.join("pwm1"), "128\n").unwrap();

        let ts = root.join("ts");
        fs::create_dir_all(&ts).unwrap();
        fs::write(ts.join("status"), "started=1 ready=1 ready_us=12345 hb_sent=7 hb_received=6 hb_fault=0\n").unwrap();
        fs::write(
            ts.join("compute"),
            "sent=100 received=90 irqs=88 warnings=12 fault=0 async_inflight=1 pinned_bytes=2097152 max_mem_bytes=1073741824 max_queues=8 active_queues=2 busy_ns=5000000\n",
        )
        .unwrap();
        fs::write(
            ts.join("queues"),
            "sq=0 pasid=1 pid=1234 pinned_bytes=1048576 inflight=1 sent=5 received=4 fault=0\nsq=1 pasid=2 pid=999999 pinned_bytes=0 inflight=0 sent=0 received=0 fault=0\n",
        )
        .unwrap();
        let proc = root.join("proc");
        fs::create_dir_all(proc.join("1234")).unwrap();
        fs::write(proc.join("1234/comm"), "python3\n").unwrap();

        let th = read_thermal(&root);
        assert!((th.aic_temp().unwrap() - 45.6).abs() < 1e-6);
        assert_eq!(th.fan_percent, Some(50));

        let st = read_status(&ts).unwrap();
        let cp = read_compute(&ts).unwrap();
        assert_eq!(st.ready_us, 12345);
        assert_eq!(cp.busy_ns, 5_000_000);
        assert_eq!(derive_health(st.ready, cp.fault, st.hb_fault), "OK");
        assert_eq!(derive_health(st.ready, cp.fault, 1), "FAULT");
        assert_eq!(derive_health(0, 0, 0), "OFFLINE");

        let qs = read_queues(&ts, &proc).unwrap();
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].process, "python3");
        assert_eq!(qs[1].process, "<unknown>");

        let parsed = parse_args(&["--detail".into(), "-j".into(), "--no-sample".into()]).unwrap();
        assert!(parsed.detail && parsed.json && parsed.no_sample);
        let watch = parse_args(&["-w".into(), "0.5".into()]).unwrap();
        assert_eq!(watch.watch, Some(0.5));
        let watch_default = parse_args(&["--watch".into(), "-d".into()]).unwrap();
        assert_eq!(watch_default.watch, Some(1.0));
        let _ = fs::remove_dir_all(&root);
    }
}
