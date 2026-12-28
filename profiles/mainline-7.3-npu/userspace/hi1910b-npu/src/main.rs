//! `hi1910b-npu` CLI: zero-dependency NPU runtime & `.om` executor.

mod abi;
mod device;
mod om_executor;
mod om_parser;
mod smi;

use device::{NpuContext, DEFAULT_DEVICE_PATH};
use om_executor::OmExecutor;
use om_parser::{parse_om, TensorInfo};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
hi1910b-npu — Hi1910B NPU runtime and .om executor (zero external crates)

Usage:
  hi1910b-npu info [--device <path>]
  hi1910b-npu om-inspect <model.om>
  hi1910b-npu om-run <model.om> [--gear N] [--iters N] [--input-bin <file>...]
                  [--output-bin <file>] [--batch-size N] [--device <path>]
  hi1910b-npu reset [--device <path>]
  hi1910b-npu smi [-w [SECS]] [-d] [-j] [--health] [--no-sample]
  hi1910b-npu help
  (also invocable as `npu-smi [info]` via argv[0] ending in `npu-smi`)

Subcommands:
  smi         Show thermal, fan, health, AI Core utilization and active NPU queues (sysfs-only)
  info        Print GET_INFO and GET_CTX_INFO for /dev/hi1910b-npu
  om-inspect  Print .om metadata: I/O tensors, gears, kernels, tasks, weights/workspace sizes
  om-run      Execute .om on the NPU: warmup + median latency, NaN/Inf check, output stats
  reset       Issue HI1910B_NPU_RESET recovery ioctl on the device
";

fn main() -> ExitCode {
    let mut raw = env::args();
    let argv0 = raw.next().unwrap_or_default();
    let args: Vec<String> = raw.collect();

    let result = if PathBuf::from(&argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|name| name.ends_with("npu-smi"))
        .unwrap_or(false)
    {
        let rest = if args.first().map(|s| s.as_str()) == Some("info") { &args[1..] } else { &args[..] };
        smi::run(rest)
    } else if args.first().map(|s| s.as_str()) == Some("smi") {
        smi::run(&args[1..])
    } else {
        run_cli(&args).map(|()| ExitCode::SUCCESS)
    };

    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn need_val(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_usize(s: &str, flag: &str) -> Result<usize, String> {
    s.parse::<usize>().map_err(|_| format!("invalid integer for {flag}: {s:?}"))
}

fn run_cli(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        print!("{USAGE}");
        return Ok(());
    };
    match cmd {
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            Ok(())
        }
        "info" => cmd_info(&args[1..]),
        "om-inspect" => cmd_om_inspect(&args[1..]),
        "om-run" => cmd_om_run(&args[1..]),
        "reset" => cmd_reset(&args[1..]),
        other => Err(format!("unknown subcommand {other:?}\n\n{USAGE}")),
    }
}

fn cmd_info(args: &[String]) -> Result<(), String> {
    let mut device = PathBuf::from(DEFAULT_DEVICE_PATH);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--device" => device = PathBuf::from(need_val(args, &mut i, "--device")?),
            other => return Err(format!("unexpected argument {other:?} for info")),
        }
        i += 1;
    }

    let ctx = NpuContext::open(&device).map_err(|e| e.to_string())?;
    let info = ctx.info().map_err(|e| e.to_string())?;
    let ctx_info = ctx.ctx_info().map_err(|e| e.to_string())?;

    let mib = |b: u64| b as f64 / (1u64 << 20) as f64;
    println!("Device: {}", device.display());
    println!("GET_INFO (hi1910b_npu_info):");
    println!("  api_version:     {}", info.api_version);
    println!("  total_ram_bytes: {} ({:.1} MiB)", info.total_ram_bytes, mib(info.total_ram_bytes));
    println!("  max_mem_bytes:   {} ({:.1} MiB)", info.max_mem_bytes, mib(info.max_mem_bytes));
    println!("  pinned_bytes:    {} ({:.1} MiB)", info.pinned_bytes, mib(info.pinned_bytes));
    println!(
        "  iova_base/end:   {:#x} .. {:#x} (span {:.1} MiB)",
        info.iova_base,
        info.iova_end,
        mib(info.iova_end.saturating_sub(info.iova_base))
    );
    println!("  max_buffers:     {}", info.max_buffers);
    println!("  max_inflight:    {}", info.max_inflight);
    println!("  max_relocs:      {}", info.max_relocs);
    println!("  max_blocks:      {}", info.max_blocks);
    println!("GET_CTX_INFO (hi1910b_npu_ctx_info):");
    println!("  sq_id:           {}", ctx_info.sq_id);
    println!("  cq_id:           {}", ctx_info.cq_id);
    println!("  pasid:           {}", ctx_info.pasid);
    println!("  max_queues:      {}", ctx_info.max_queues);
    println!("  active_queues:   {}", ctx_info.active_queues);
    Ok(())
}

fn cmd_om_inspect(args: &[String]) -> Result<(), String> {
    let mut model_path: Option<PathBuf> = None;
    for a in args {
        if a.starts_with("--") {
            return Err(format!("unknown flag {a:?} for om-inspect"));
        }
        if model_path.is_some() {
            return Err(format!("unexpected extra argument {a:?} for om-inspect"));
        }
        model_path = Some(PathBuf::from(a));
    }
    let path = model_path.ok_or_else(|| format!("om-inspect requires <model.om>\n\n{USAGE}"))?;
    let m = parse_om(&path).map_err(|e| e.to_string())?;

    let mib = |b: u64| b as f64 / (1u64 << 20) as f64;
    let kib = |b: usize| b as f64 / (1u64 << 10) as f64;
    println!("Model: {}  SoC={}", m.model_name, m.soc_version);
    println!("Path: {}", m.path.display());
    println!(
        "Memory: base={:#x} workspace/feature_map={} ({:.2} MiB) weight_addr={:#x} weights={} ({:.2} MiB) zero_copy={} total_mem_size={} ({:.2} MiB)",
        m.base_addr,
        m.memory_size,
        mib(m.memory_size),
        m.weight_addr,
        m.weight_size,
        mib(m.weight_size),
        m.zero_copy_memory_size,
        m.total_mem_size(),
        mib(m.total_mem_size()),
    );
    println!(
        "Weights in file: offset={:#x} size={} ({:.2} MiB)",
        m.weights_file_offset,
        m.weights_file_size,
        mib(m.weights_file_size)
    );
    let rodata_elfs = m.kernels.values().filter(|k| k.has_rodata).count();
    println!(
        "Kernels: {} TBE ELFs packed into {} bytes ({:.1} KiB), code page-aligned size={} bytes (rodata_elfs={})",
        m.kernels.len(),
        m.code_image.len(),
        kib(m.code_image.len()),
        m.code_image.len(),
        rodata_elfs
    );
    let mut klist: Vec<&om_parser::KernelImage> = m.kernels.values().collect();
    klist.sort_by(|a, b| a.name.cmp(&b.name));
    for k in klist.iter().take(5) {
        println!(
            "  kernel {:40} entry={:#8x} image_size={} text_size={}",
            k.name, k.entry_offset, k.image_size, k.text_size
        );
    }
    if klist.len() > 5 {
        println!("  ... ({} more kernels)", klist.len() - 5);
    }
    println!("Tasks: total={} types={}", m.total_tasks, m.task_type_summary());
    println!(
        "Streams/events/labels: stream_num={} event_num={} label_num={}",
        m.stream_num, m.event_num, m.label_num
    );
    if m.gears.is_empty() {
        println!("Dynamic gears: 0 (static graph: {} kernel tasks)", m.static_tasks.len());
    } else {
        let lens: Vec<usize> = m.gears.iter().map(|g| g.len()).collect();
        println!(
            "Dynamic gears: {} (preamble={}, per_gear_kernels={:?})",
            m.gears.len(),
            m.preamble_tasks.len(),
            lens
        );
    }

    println!("Inputs ({}):", m.inputs.len());
    for inp in &m.inputs {
        println!(
            "  {:28} off={:#10x} dtype={:10} shape={:?} bytes={}",
            inp.name,
            inp.offset,
            inp.dtype,
            inp.shape,
            inp.nbytes()
        );
    }
    println!("Outputs ({}):", m.outputs.len());
    for out in &m.outputs {
        println!(
            "  {:28} off={:#10x} dtype={:10} shape={:?} bytes={}",
            out.name,
            out.offset,
            out.dtype,
            out.shape,
            out.nbytes()
        );
    }
    Ok(())
}

struct OmRunOpts {
    model: PathBuf,
    gear: usize,
    iters: usize,
    batch_size: usize,
    device: PathBuf,
    input_bins: Vec<PathBuf>,
    output_bin: Option<PathBuf>,
}

fn cmd_om_run(args: &[String]) -> Result<(), String> {
    let mut model: Option<PathBuf> = None;
    let mut gear = 0usize;
    let mut iters = 3usize;
    let mut batch_size = 64usize;
    let mut device = PathBuf::from(DEFAULT_DEVICE_PATH);
    let mut input_bins = Vec::new();
    let mut output_bin: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--gear" => gear = parse_usize(&need_val(args, &mut i, "--gear")?, "--gear")?,
            "--iters" => iters = parse_usize(&need_val(args, &mut i, "--iters")?, "--iters")?,
            "--batch-size" => batch_size = parse_usize(&need_val(args, &mut i, "--batch-size")?, "--batch-size")?,
            "--device" => device = PathBuf::from(need_val(args, &mut i, "--device")?),
            "--input-bin" => input_bins.push(PathBuf::from(need_val(args, &mut i, "--input-bin")?)),
            "--output-bin" => output_bin = Some(PathBuf::from(need_val(args, &mut i, "--output-bin")?)),
            flag if flag.starts_with("--") => return Err(format!("unknown flag {flag:?} for om-run")),
            pos => {
                if model.is_some() {
                    return Err(format!("unexpected extra positional argument {pos:?} for om-run"));
                }
                model = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }
    let model_path = model.ok_or_else(|| format!("om-run requires <model.om>\n\n{USAGE}"))?;
    if iters == 0 {
        return Err("--iters must be >= 1".into());
    }
    if batch_size == 0 {
        return Err("--batch-size must be >= 1".into());
    }

    let opts = OmRunOpts { model: model_path, gear, iters, batch_size, device, input_bins, output_bin };
    run_model(opts)
}

fn run_model(opts: OmRunOpts) -> Result<(), String> {
    let t0 = Instant::now();
    let mut ex = OmExecutor::open(&opts.model, &opts.device).map_err(|e| e.to_string())?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Loaded {} in {:.1} ms (mem={:.1} MiB, code={:.1} KiB, gears={}, kernels={}, driver max_mem={:.1} MiB)",
        opts.model.display(),
        load_ms,
        ex.model.total_mem_size() as f64 / (1u64 << 20) as f64,
        ex.model.code_image.len() as f64 / (1u64 << 10) as f64,
        ex.model.gears.len(),
        ex.model.kernels.len(),
        ex.max_mem_bytes as f64 / (1u64 << 20) as f64,
    );

    for (idx, bin_path) in opts.input_bins.iter().enumerate() {
        let inp = ex.model.inputs.get(idx).ok_or_else(|| {
            format!(
                "--input-bin #{} ({}) has no matching input (model has {} inputs)",
                idx + 1,
                bin_path.display(),
                ex.model.inputs.len()
            )
        })?;
        let name = inp.name.clone();
        let expected = inp.nbytes();
        let data = fs::read(bin_path)
            .map_err(|e| format!("read --input-bin {}: {e}", bin_path.display()))?;
        if data.len() != expected {
            println!(
                "  note: input {name} expected {} bytes, got {} bytes from {}",
                expected,
                data.len(),
                bin_path.display()
            );
        }
        ex.write_input(&name, &data).map_err(|e| e.to_string())?;
        println!("  loaded input {name} <- {} ({} bytes)", bin_path.display(), data.len());
    }

    let warm = ex
        .run(opts.gear, opts.batch_size, 0)
        .map_err(|e| e.to_string())?;
    println!(
        "Warmup: gear={} kernels={} time={:.2} ms warnings={} resets={}",
        opts.gear, warm.tasks, warm.elapsed_ms, warm.warnings, warm.resets
    );

    let mut times = Vec::with_capacity(opts.iters);
    let mut total_warnings = 0usize;
    let mut total_resets = 0usize;
    for _ in 0..opts.iters {
        let st = ex
            .run(opts.gear, opts.batch_size, 0)
            .map_err(|e| e.to_string())?;
        times.push(st.elapsed_ms);
        total_warnings += st.warnings;
        total_resets += st.resets;
    }
    times.sort_by(f64::total_cmp);
    let med = if times.len() % 2 == 1 {
        times[times.len() / 2]
    } else {
        0.5 * (times[times.len() / 2 - 1] + times[times.len() / 2])
    };
    let nk = warm.tasks.max(1);
    println!(
        "Benchmark ({} iters): gear={} kernels={} median={:.2} ms ({:.1} us/kernel) warnings={} resets={}",
        opts.iters,
        opts.gear,
        warm.tasks,
        med,
        med * 1000.0 / nk as f64,
        total_warnings,
        total_resets
    );

    let mut float_outputs = 0usize;
    let mut float_nonfinite = 0usize;
    for idx in 0..ex.model.outputs.len() {
        let out = ex.model.outputs[idx].clone();
        let raw = ex.read_output(idx).map_err(|e| e.to_string())?;
        if out.dtype == "DT_FLOAT" {
            float_outputs += 1;
            float_nonfinite += count_nonfinite_f32(raw);
        }
        println!("  OUT: {}", summarize_output(&out, raw));
    }
    if float_outputs > 0 {
        if float_nonfinite == 0 {
            println!("Float32 NaN/Inf check: PASS (all finite)");
        } else {
            println!("Float32 NaN/Inf check: FAIL ({float_nonfinite} NaN/Inf values)");
        }
    }

    if let Some(out_path) = &opts.output_bin {
        let raw = ex.read_output(0).map_err(|e| e.to_string())?;
        fs::write(out_path, raw)
            .map_err(|e| format!("write --output-bin {}: {e}", out_path.display()))?;
        println!(
            "Wrote {} bytes of output_0 ({}) to {}",
            raw.len(),
            ex.model.outputs.first().map(|o| o.name.as_str()).unwrap_or("output_0"),
            out_path.display()
        );
        if ex.model.outputs.len() > 1 {
            println!(
                "  note: model has {} outputs; --output-bin writes output 0 only",
                ex.model.outputs.len()
            );
        }
    }
    Ok(())
}

fn count_nonfinite_f32(raw: &[u8]) -> usize {
    raw.chunks_exact(4)
        .filter(|b| {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            !v.is_finite()
        })
        .count()
}

fn summarize_output(out: &TensorInfo, raw: &[u8]) -> String {
    if out.dtype == "DT_INT32" {
        let vals: Vec<i32> = raw
            .chunks_exact(4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let head: Vec<i32> = vals.iter().take(8).copied().collect();
        let min_max = vals.iter().fold(None::<(i32, i32)>, |acc, &v| {
            Some(match acc {
                None => (v, v),
                Some((lo, hi)) => (lo.min(v), hi.max(v)),
            })
        });
        match min_max {
            Some((lo, hi)) => format!(
                "{} shape={:?} {} min={} max={} vals={:?}",
                out.name, out.shape, out.dtype, lo, hi, head
            ),
            None => format!("{} shape={:?} {} bytes={}", out.name, out.shape, out.dtype, raw.len()),
        }
    } else if out.dtype == "DT_FLOAT" {
        let mut vmin = f32::INFINITY;
        let mut vmax = f32::NEG_INFINITY;
        let mut nans = 0usize;
        let mut n = 0usize;
        for b in raw.chunks_exact(4) {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            n += 1;
            if !v.is_finite() {
                nans += 1;
            } else {
                if v < vmin {
                    vmin = v;
                }
                if v > vmax {
                    vmax = v;
                }
            }
        }
        let head: Vec<String> = raw
            .chunks_exact(4)
            .take(6)
            .map(|b| format!("{:.4}", f32::from_le_bytes([b[0], b[1], b[2], b[3]])))
            .collect();
        if nans == n || n == 0 {
            return format!(
                "{} shape={:?} {} nan_inf={} head=[{}] (no finite values)",
                out.name,
                out.shape,
                out.dtype,
                nans,
                head.join(", ")
            );
        }
        format!(
            "{} shape={:?} {} min={:.4} max={:.4} nan_inf={} head=[{}]",
            out.name,
            out.shape,
            out.dtype,
            vmin,
            vmax,
            nans,
            head.join(", ")
        )
    } else {
        format!("{} shape={:?} {} bytes={}", out.name, out.shape, out.dtype, raw.len())
    }
}

fn cmd_reset(args: &[String]) -> Result<(), String> {
    let mut device = PathBuf::from(DEFAULT_DEVICE_PATH);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--device" => device = PathBuf::from(need_val(args, &mut i, "--device")?),
            other => return Err(format!("unexpected argument {other:?} for reset")),
        }
        i += 1;
    }
    let ctx = NpuContext::open(&device).map_err(|e| e.to_string())?;
    // Allocate this context's queue first so RESET targets `ctx->q` (context
    // recovery does not require CAP_SYS_RAWIO, unlike global queue-0 recovery).
    let _ = ctx.ctx_info();
    ctx.reset().map_err(|e| e.to_string())?;
    println!("HI1910B_NPU_RESET succeeded on {}", device.display());
    if let Ok(ci) = ctx.ctx_info() {
        println!(
            "GET_CTX_INFO after reset: sq_id={} cq_id={} pasid={} max_queues={} active_queues={}",
            ci.sq_id, ci.cq_id, ci.pasid, ci.max_queues, ci.active_queues
        );
    }
    Ok(())
}
