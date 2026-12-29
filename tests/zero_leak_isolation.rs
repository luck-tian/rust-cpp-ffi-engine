//! Dedicated process-isolated integration test verifying zero C++ heap leaks
//! across 40,000 concurrent multithreaded FFI operations.

use rust_cpp_ffi_engine::{live_cpp_allocations, Engine};
use std::sync::Arc;
use std::thread;

#[test]
fn multithreaded_stress_proves_zero_cpp_memory_leaks() {
    assert_eq!(
        live_cpp_allocations(),
        0,
        "isolated test process must start with 0 native C++ allocations"
    );

    {
        let engine = Arc::new(Engine::with_defaults().unwrap());
        assert_eq!(live_cpp_allocations(), 1);

        let mut handles = Vec::with_capacity(8);
        for tid in 0..8_usize {
            let eng = Arc::clone(&engine);
            handles.push(thread::spawn(move || {
                for i in 0..2_500_usize {
                    let key = format!("worker:{tid}:key:{}", i % 128);
                    let payload = format!("payload-{tid}-{i}-verified-checksum");
                    eng.put(&key, payload.as_bytes()).unwrap();

                    if let Some(buf) = eng.get(&key).unwrap() {
                        assert!(!buf.is_empty());
                    }
                }
            }));
        }

        for h in handles {
            h.join().expect("worker thread must not panic");
        }

        let st = engine.stats().unwrap();
        assert_eq!(st.total_keys, 8 * 128);
        assert_eq!(st.write_ops, 20_000);
        assert_eq!(st.read_ops, 20_000);
    }

    assert_eq!(
        live_cpp_allocations(),
        0,
        "every C++ engine handle and FFI read buffer must be freed via RAII Drop"
    );
}
