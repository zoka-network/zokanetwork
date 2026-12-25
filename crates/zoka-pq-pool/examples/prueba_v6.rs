//! One proof of one payment shape, as version 5 or as the prueba v6, and the
//! peak memory of the whole process (proving and verifying). One process per
//! measurement, so each peak is its own:
//!
//! ```text
//! cargo run --release --features prueba-v6 --example prueba_v6 -- v6 8
//! ```
use zoka_pq_pool::prueba_v6;

fn main() {
    let mut args = std::env::args().skip(1);
    let version = args.next().unwrap_or_else(|| "v6".into());
    let inputs: usize = args.next().map_or(2, |a| a.parse().expect("2, 4 or 8"));
    let (statement, witness) = prueba_v6::sample(inputs.min(3), inputs);
    let started = std::time::Instant::now();
    let proof = match version.as_str() {
        "v5" => prueba_v6::prove_v5(&statement, &witness),
        "v6" => prueba_v6::prove(&statement, &witness),
        other => panic!("v5 or v6, not {other}"),
    }
    .expect("a valid payment proves");
    let proving = started.elapsed();
    let started = std::time::Instant::now();
    match version.as_str() {
        "v5" => prueba_v6::verify_v5(&statement, &proof),
        _ => prueba_v6::verify(&statement, &proof),
    }
    .expect("its proof verifies");
    let verifying = started.elapsed();
    println!(
        "{version} {inputs}x2: {} bytes, prove {:.2} s, verify {:.0} ms, peak {:.0} MB",
        proof.proof.len(),
        proving.as_secs_f64(),
        verifying.as_secs_f64() * 1000.0,
        peak_bytes() as f64 / 1_048_576.0
    );
}

#[cfg(windows)]
fn peak_bytes() -> usize {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut counters = Counters {
        cb: std::mem::size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: a pseudo-handle of this process and a struct of the size given.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    assert_ne!(ok, 0, "K32GetProcessMemoryInfo failed");
    counters.peak_working_set_size
}

#[cfg(not(windows))]
fn peak_bytes() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("VmHWM:"))
                .and_then(|line| line.split_whitespace().nth(1)?.parse::<usize>().ok())
        })
        .map_or(0, |kb| kb * 1024)
}
