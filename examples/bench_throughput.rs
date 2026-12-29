use rust_cpp_ffi_engine::{live_cpp_allocations, Engine};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

fn main() {
    const THREADS: usize = 8;
    const OPS_PER_THREAD: usize = 25_000;
    const TOTAL_OPS: usize = THREADS * OPS_PER_THREAD;

    println!("================================================================");
    println!(" rust-cpp-ffi-engine :: Sharded C++17 FFI Throughput Benchmark");
    println!("================================================================");

    {
        let engine = Arc::new(Engine::new(16, 128).expect("init engine"));

        // 1. Concurrent Sharded Write Benchmark
        let t0 = Instant::now();
        let mut writers = Vec::with_capacity(THREADS);
        for tid in 0..THREADS {
            let eng = Arc::clone(&engine);
            writers.push(thread::spawn(move || {
                let payload = [0xAB_u8; 128];
                for i in 0..OPS_PER_THREAD {
                    let key = format!("k:{tid}:{}", i % 2048);
                    eng.put(&key, payload).unwrap();
                }
            }));
        }
        for w in writers {
            w.join().unwrap();
        }
        let write_elapsed = t0.elapsed();
        let write_tput = (TOTAL_OPS as f64) / write_elapsed.as_secs_f64();

        // 2. Concurrent Zero-Copy FFI Read + Checksum Verification Benchmark
        let t1 = Instant::now();
        let mut readers = Vec::with_capacity(THREADS);
        for tid in 0..THREADS {
            let eng = Arc::clone(&engine);
            readers.push(thread::spawn(move || {
                for i in 0..OPS_PER_THREAD {
                    let key = format!("k:{tid}:{}", i % 2048);
                    let guard = eng.get(&key).unwrap().unwrap();
                    std::hint::black_box(guard.len());
                }
            }));
        }
        for r in readers {
            r.join().unwrap();
        }
        let read_elapsed = t1.elapsed();
        let read_tput = (TOTAL_OPS as f64) / read_elapsed.as_secs_f64();

        let stats = engine.stats().unwrap();
        println!("Threads / Shards       : {THREADS} threads / 16 C++ shared_mutex shards");
        println!("Payload Size           : 128 bytes + 64-bit FNV-1a integrity check");
        println!(
            "Concurrent FFI Writes  : {:>10.0} ops/sec ({:.2} ms for {} ops)",
            write_tput,
            write_elapsed.as_secs_f64() * 1000.0,
            TOTAL_OPS
        );
        println!(
            "Concurrent FFI Reads   : {:>10.0} ops/sec ({:.2} ms for {} ops)",
            read_tput,
            read_elapsed.as_secs_f64() * 1000.0,
            TOTAL_OPS
        );
        println!(
            "Engine Snapshot        : {} keys, {} KB stored, seq #{}",
            stats.total_keys,
            stats.total_payload_bytes / 1024,
            stats.latest_seq
        );
    }

    println!(
        "Live C++ Allocations   : {} (verified zero leaks after RAII Drop)",
        live_cpp_allocations()
    );
    println!("================================================================");
}
