# `rust-cpp-ffi-engine`

[![CI](https://github.com/htianlabs/rust-cpp-ffi-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/htianlabs/rust-cpp-ffi-engine/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/htianlabs/rust-cpp-ffi-engine?color=brightgreen)](https://github.com/htianlabs/rust-cpp-ffi-engine/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

Production-pattern reference architecture bridging **safe, idiomatic Rust (RAII + `Tokio`)** with a **sharded Modern C++17 key-value & sequence engine** over an exception-isolated pure C ABI, compiled automatically via `Cargo build.rs`.

Designed and maintained by **Hongliang Tian** ([H. Tian Labs](https://htianlabs.com)) as a concrete reference for cross-language systems integration.

---

## Architecture Overview

```text
+-------------------------------------------------------------------------+
|                        Safe Rust Application Layer                      |
|   Engine (Send + Sync, NonNull<KvEngineRaw>)  |  AsyncEngine (Tokio)    |
|   CppBytes (Zero-copy Deref<Target=[u8]> -> Drop calls kv_buffer_free)  |
+------------------------------------+------------------------------------+
                                     |
                     Pure C ABI (cpp/kv_engine.h)
           Opaque KvEngineRaw*  |  try/catch -> KvStatus codes
                                     |
+------------------------------------v------------------------------------+
|                      Native C++17 Core (kv_engine.cpp)                  |
|   16 Lock Shards (std::shared_mutex)  |  64-bit FNV-1a Integrity Check  |
|   Monotonic Atomic Sequence IDs       |  Atomic Live-Allocation Tracker |
+-------------------------------------------------------------------------+
```

---

## Core FFI Safety Invariants

1. **Zero STL Leakage Across ABI**: `std::unordered_map`, `std::vector`, and `std::shared_mutex` remain strictly inside `cpp/kv_engine.cpp` behind an opaque `#[repr(C)]` pointer (`KvEngineRaw`).
2. **No C++ Stack Unwinding Across `extern "C"`**: Unwinding a C++ exception into a Rust stack frame is instant Undefined Behavior. Every `extern "C"` entrypoint traps `std::bad_alloc` and `...` exceptions, translating them deterministically into typed Rust `Result<_, KvError>` variants.
3. **RAII Zero-Copy Read Guard (`CppBytes`)**: Instead of double-copying payloads across an extra scratch buffer, `Engine::get` transfers ownership of the C++-allocated buffer to `CppBytes`, which implements `Deref<Target = [u8]>` and invokes `kv_buffer_free` deterministically on `Drop`.
4. **Thread-Safety Proof (`Send + Sync`)**: Each C++ shard synchronizes concurrent readers and writers via `std::shared_mutex` (with automatic fallback for older enterprise MSVC toolchains), enabling lock-sharded multi-core scaling from both native OS threads and `Tokio` tasks.
5. **Deterministic Zero-Leak Verification**: `kv_live_allocations()` tracks active C++ heap allocations atomically so integration tests (`tests/zero_leak_isolation.rs`) assert **exact `0` remaining native allocations** after tens of thousands of concurrent FFI reads and writes.

---

## Benchmark Snapshot (8 Threads · 16 C++ Shards · 128-Byte Payloads + FNV-1a Checksum)

```text
$ cargo run --release --example bench_throughput
================================================================
 rust-cpp-ffi-engine :: Sharded C++17 FFI Throughput Benchmark
================================================================
Threads / Shards       : 8 threads / 16 C++ shared_mutex shards
Payload Size           : 128 bytes + 64-bit FNV-1a integrity check
Concurrent FFI Writes  :    5675256 ops/sec (35.24 ms for 200000 ops)
Concurrent FFI Reads   :    7156762 ops/sec (27.95 ms for 200000 ops)
Engine Snapshot        : 16384 keys, 2048 KB stored, seq #200000
Live C++ Allocations   : 0 (verified zero leaks after RAII Drop)
================================================================
```

---

## Build, Lint & Test (Linux / macOS / Windows)

```bash
# 1. Lint strictly (zero warnings allowed)
cargo clippy --all-targets --all-features -- -D warnings

# 2. Run full FFI boundary, zero-leak stress, and Tokio async tests
cargo test

# 3. Run zero-dependency core FFI suite (without Tokio)
cargo test --no-default-features

# 4. Run multi-threaded throughput benchmark
cargo run --release --example bench_throughput
```

---

## Quick Usage Example

```rust
use rust_cpp_ffi_engine::{live_cpp_allocations, Engine};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    {
        let engine = Engine::with_defaults()?;
        let seq = engine.put("node:alpha", b"{\"status\":\"healthy\"}")?;

        if let Some(bytes) = engine.get("node:alpha")? {
            assert_eq!(&*bytes, b"{\"status\":\"healthy\"}");
            println!("Committed at seq #{seq} (read seq #{})", bytes.sequence());
        }
    }
    assert_eq!(live_cpp_allocations(), 0);
    Ok(())
}
```

---

## License

MIT © [Hongliang Tian](https://htianlabs.com) (`hongliang@htianlabs.com`)
