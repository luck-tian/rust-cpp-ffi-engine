//! Low-level `extern "C"` declarations matching `cpp/kv_engine.h`.
//! Never exposed directly in the public Rust API.

use std::marker::{PhantomData, PhantomPinned};

#[repr(C)]
pub struct KvEngineRaw {
    _data: [u8; 0],
    _marker: PhantomData<(*mut u8, PhantomPinned)>,
}

pub const KV_OK: i32 = 0;
pub const KV_ERR_NOT_FOUND: i32 = 1;
pub const KV_ERR_INVALID_ARG: i32 = 2;
pub const KV_ERR_CORRUPTED: i32 = 3;
pub const KV_ERR_OOM: i32 = 4;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct KvSlice {
    pub ptr: *const u8,
    pub len: usize,
}

impl KvSlice {
    #[inline]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct KvBatchEntry {
    pub key: KvSlice,
    pub value: KvSlice,
}

#[repr(C)]
pub struct KvOwnedBuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub seq: u64,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct KvEngineStats {
    pub total_keys: usize,
    pub total_payload_bytes: usize,
    pub latest_seq: u64,
    pub read_ops: u64,
    pub write_ops: u64,
}

unsafe extern "C" {
    pub fn kv_engine_create(
        shard_count: usize,
        max_key_len: usize,
        out_engine: *mut *mut KvEngineRaw,
    ) -> i32;

    pub fn kv_engine_destroy(engine: *mut KvEngineRaw);

    pub fn kv_engine_put(
        engine: *mut KvEngineRaw,
        key: KvSlice,
        value: KvSlice,
        out_seq: *mut u64,
    ) -> i32;

    pub fn kv_engine_put_batch(
        engine: *mut KvEngineRaw,
        entries: *const KvBatchEntry,
        entry_count: usize,
        out_last_seq: *mut u64,
    ) -> i32;

    pub fn kv_engine_get(
        engine: *const KvEngineRaw,
        key: KvSlice,
        out_buf: *mut KvOwnedBuffer,
    ) -> i32;

    pub fn kv_engine_delete(engine: *mut KvEngineRaw, key: KvSlice, out_existed: *mut u8) -> i32;

    pub fn kv_engine_stats(engine: *const KvEngineRaw, out_stats: *mut KvEngineStats) -> i32;

    pub fn kv_buffer_free(buf: KvOwnedBuffer);

    pub fn kv_live_allocations() -> i64;
}
