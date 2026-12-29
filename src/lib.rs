//! Safe, idiomatic RAII Rust bindings and async Tokio service facade over a sharded
//! Modern C++17 key-value engine (`cpp/kv_engine.cpp`).
//!
//! ## FFI Safety Architecture
//! 1. **Opaque Handle Isolation**: C++ STL types (`std::unordered_map`, `std::shared_mutex`)
//!    stay strictly behind an opaque `#[repr(C)]` pointer (`NonNull<KvEngineRaw>`).
//! 2. **No Unwinding Across ABI**: Every `extern "C"` entrypoint traps C++ exceptions and
//!    translates them into deterministic integer status codes (`KvError`).
//! 3. **Zero-Copy Read Guard (`CppBytes`)**: Buffers allocated in C++ are exposed directly
//!    to Rust via `Deref<Target = [u8]>` and freed deterministically by `kv_buffer_free` on `Drop`.

mod ffi;

use std::fmt;
use std::ops::Deref;
use std::ptr::{self, NonNull};
use std::slice;

pub use ffi::KvEngineStats as EngineStats;

/// Typed errors translated deterministically from the C++17 FFI status boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvError {
    InvalidArgument,
    DataCorrupted,
    OutOfMemory,
    InternalError(i32),
}

impl fmt::Display for KvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument => write!(f, "invalid FFI engine argument or key constraints"),
            Self::DataCorrupted => write!(f, "payload FNV-1a checksum mismatch detected"),
            Self::OutOfMemory => write!(f, "native C++ allocator ran out of memory"),
            Self::InternalError(code) => {
                write!(f, "internal native C++ engine error (code {code})")
            }
        }
    }
}

impl std::error::Error for KvError {}

#[inline]
fn map_status(code: i32) -> Result<(), KvError> {
    match code {
        ffi::KV_OK => Ok(()),
        ffi::KV_ERR_INVALID_ARG => Err(KvError::InvalidArgument),
        ffi::KV_ERR_CORRUPTED => Err(KvError::DataCorrupted),
        ffi::KV_ERR_OOM => Err(KvError::OutOfMemory),
        other => Err(KvError::InternalError(other)),
    }
}

/// RAII zero-copy view over a C++-allocated payload buffer returned by [`Engine::get`].
///
/// Automatically invokes `kv_buffer_free` when dropped so callers never leak C++ heap memory.
pub struct CppBytes {
    raw: ffi::KvOwnedBuffer,
}

// SAFETY: `CppBytes` holds exclusive ownership of an immutable heap allocation created by `new uint8_t[]`.
unsafe impl Send for CppBytes {}
unsafe impl Sync for CppBytes {}

impl CppBytes {
    /// Monotonic write sequence number assigned when this value was committed.
    #[inline]
    pub fn sequence(&self) -> u64 {
        self.raw.seq
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        if self.raw.len == 0 || self.raw.ptr.is_null() {
            &[]
        } else {
            // SAFETY: `ptr` points to `len` initialized bytes exclusively owned by `self`.
            unsafe { slice::from_raw_parts(self.raw.ptr, self.raw.len) }
        }
    }
}

impl Deref for CppBytes {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_bytes()
    }
}

impl fmt::Debug for CppBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CppBytes")
            .field("len", &self.raw.len)
            .field("seq", &self.raw.seq)
            .finish()
    }
}

impl Drop for CppBytes {
    fn drop(&mut self) {
        let taken = ffi::KvOwnedBuffer {
            ptr: self.raw.ptr,
            len: self.raw.len,
            seq: self.raw.seq,
        };
        self.raw.ptr = ptr::null_mut();
        self.raw.len = 0;
        // SAFETY: `taken` was allocated by `kv_engine_get` and is freed at most once here.
        unsafe { ffi::kv_buffer_free(taken) };
    }
}

/// Thread-safe sharded key-value engine backed by Modern C++17 (`std::shared_mutex` per shard).
pub struct Engine {
    handle: NonNull<ffi::KvEngineRaw>,
}

// SAFETY: Every shard inside `KvEngineRaw` synchronizes access with `std::shared_mutex` and
// global counters use `std::atomic`, making concurrent calls across OS threads safe.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

impl Engine {
    /// Creates a new sharded C++17 engine with `shard_count` lock shards (`1..=1024`)
    /// and a maximum key size of `max_key_len` bytes.
    pub fn new(shard_count: usize, max_key_len: usize) -> Result<Self, KvError> {
        let mut raw_ptr: *mut ffi::KvEngineRaw = ptr::null_mut();
        // SAFETY: Passes a valid out-pointer; C++ traps all exceptions across `extern "C"`.
        let status = unsafe { ffi::kv_engine_create(shard_count, max_key_len, &mut raw_ptr) };
        map_status(status)?;
        let handle = NonNull::new(raw_ptr).ok_or(KvError::InternalError(-1))?;
        Ok(Self { handle })
    }

    /// Creates an engine tuned for multi-core server workloads (16 shards, 256-byte max key).
    pub fn with_defaults() -> Result<Self, KvError> {
        Self::new(16, 256)
    }

    /// Inserts or updates `key` with `value`, returning the assigned monotonic sequence ID.
    pub fn put(&self, key: impl AsRef<[u8]>, value: impl AsRef<[u8]>) -> Result<u64, KvError> {
        let mut seq = 0_u64;
        let k = ffi::KvSlice::from_bytes(key.as_ref());
        let v = ffi::KvSlice::from_bytes(value.as_ref());
        // SAFETY: `self.handle` is valid for `&self` lifetime, and `k`/`v` slices outlive the FFI call.
        let status = unsafe { ffi::kv_engine_put(self.handle.as_ptr(), k, v, &mut seq) };
        map_status(status)?;
        Ok(seq)
    }

    /// Writes a batch of `(key, value)` pairs sequentially, returning the final sequence ID.
    pub fn put_batch<K, V>(&self, items: &[(K, V)]) -> Result<u64, KvError>
    where
        K: AsRef<[u8]>,
        V: AsRef<[u8]>,
    {
        let raw_entries: Vec<ffi::KvBatchEntry> = items
            .iter()
            .map(|(k, v)| ffi::KvBatchEntry {
                key: ffi::KvSlice::from_bytes(k.as_ref()),
                value: ffi::KvSlice::from_bytes(v.as_ref()),
            })
            .collect();

        let mut last_seq = 0_u64;
        // SAFETY: `items` borrows remain alive for the entire duration of `kv_engine_put_batch`.
        let status = unsafe {
            ffi::kv_engine_put_batch(
                self.handle.as_ptr(),
                raw_entries.as_ptr(),
                raw_entries.len(),
                &mut last_seq,
            )
        };
        map_status(status)?;
        Ok(last_seq)
    }

    /// Fetches `key` into a zero-copy RAII [`CppBytes`] buffer, or `Ok(None)` if absent.
    /// Verifies the stored 64-bit FNV-1a checksum inside C++ before returning.
    pub fn get(&self, key: impl AsRef<[u8]>) -> Result<Option<CppBytes>, KvError> {
        let mut raw_buf = ffi::KvOwnedBuffer {
            ptr: ptr::null_mut(),
            len: 0,
            seq: 0,
        };
        let k = ffi::KvSlice::from_bytes(key.as_ref());
        // SAFETY: `self.handle` and `&mut raw_buf` are valid pointers.
        let status = unsafe { ffi::kv_engine_get(self.handle.as_ptr(), k, &mut raw_buf) };
        if status == ffi::KV_ERR_NOT_FOUND {
            return Ok(None);
        }
        map_status(status)?;
        Ok(Some(CppBytes { raw: raw_buf }))
    }

    /// Removes `key` if present, returning `Ok(true)` if an entry was removed.
    pub fn delete(&self, key: impl AsRef<[u8]>) -> Result<bool, KvError> {
        let mut existed = 0_u8;
        let k = ffi::KvSlice::from_bytes(key.as_ref());
        // SAFETY: `self.handle` and `&mut existed` are valid pointers.
        let status = unsafe { ffi::kv_engine_delete(self.handle.as_ptr(), k, &mut existed) };
        map_status(status)?;
        Ok(existed != 0)
    }

    /// Captures a point-in-time operational metrics snapshot across all shards.
    pub fn stats(&self) -> Result<EngineStats, KvError> {
        let mut st = EngineStats::default();
        // SAFETY: `self.handle` and `&mut st` are valid pointers.
        let status = unsafe { ffi::kv_engine_stats(self.handle.as_ptr(), &mut st) };
        map_status(status)?;
        Ok(st)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is uniquely owned by `Engine` and destroyed exactly once.
        unsafe { ffi::kv_engine_destroy(self.handle.as_ptr()) };
    }
}

/// Returns the live count of native C++ heap allocations (engine instances + active [`CppBytes`]).
/// Must equal `0` once all engines and buffers are dropped.
#[inline]
pub fn live_cpp_allocations() -> i64 {
    // SAFETY: Lock-free atomic load on the C++ side.
    unsafe { ffi::kv_live_allocations() }
}

/// Async Tokio facade sharing the thread-safe native engine across async tasks.
#[cfg(feature = "tokio-async")]
#[derive(Clone)]
pub struct AsyncEngine {
    inner: std::sync::Arc<Engine>,
}

#[cfg(feature = "tokio-async")]
impl AsyncEngine {
    pub fn new(shard_count: usize, max_key_len: usize) -> Result<Self, KvError> {
        Ok(Self {
            inner: std::sync::Arc::new(Engine::new(shard_count, max_key_len)?),
        })
    }

    #[inline]
    pub async fn put(&self, key: Vec<u8>, value: Vec<u8>) -> Result<u64, KvError> {
        let eng = self.inner.clone();
        tokio::task::spawn_blocking(move || eng.put(&key, &value))
            .await
            .map_err(|_| KvError::InternalError(-2))?
    }

    #[inline]
    pub async fn put_batch(&self, batch: Vec<(Vec<u8>, Vec<u8>)>) -> Result<u64, KvError> {
        let eng = self.inner.clone();
        tokio::task::spawn_blocking(move || eng.put_batch(&batch))
            .await
            .map_err(|_| KvError::InternalError(-2))?
    }

    #[inline]
    pub async fn get(&self, key: Vec<u8>) -> Result<Option<CppBytes>, KvError> {
        // Fast non-blocking shard shared_lock read directly, or via blocking pool for huge payloads
        self.inner.get(&key)
    }

    #[inline]
    pub fn stats(&self) -> Result<EngineStats, KvError> {
        self.inner.stats()
    }
}
