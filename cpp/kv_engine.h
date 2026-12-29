#ifndef HTIANLABS_KV_ENGINE_H_
#define HTIANLABS_KV_ENGINE_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Opaque C handle hiding C++17 STL types across the ABI boundary.
typedef struct KvEngineRaw KvEngineRaw;

typedef enum KvStatus {
    KV_OK = 0,
    KV_ERR_NOT_FOUND = 1,
    KV_ERR_INVALID_ARG = 2,
    KV_ERR_CORRUPTED = 3,
    KV_ERR_OOM = 4,
    KV_ERR_INTERNAL = 5
} KvStatus;

typedef struct KvSlice {
    const uint8_t* ptr;
    size_t len;
} KvSlice;

typedef struct KvBatchEntry {
    KvSlice key;
    KvSlice value;
} KvBatchEntry;

// C++-allocated read buffer returned to Rust without copying into a temporary buffer first.
// Ownership transfers to Rust, which deterministically releases it via kv_buffer_free() in Drop.
typedef struct KvOwnedBuffer {
    uint8_t* ptr;
    size_t len;
    uint64_t seq;
} KvOwnedBuffer;

typedef struct KvEngineStats {
    size_t total_keys;
    size_t total_payload_bytes;
    uint64_t latest_seq;
    uint64_t read_ops;
    uint64_t write_ops;
} KvEngineStats;

// Lifecycle
KvStatus kv_engine_create(size_t shard_count, size_t max_key_len, KvEngineRaw** out_engine);
void kv_engine_destroy(KvEngineRaw* engine);

// Core thread-safe operations (never unwind C++ exceptions across extern "C")
KvStatus kv_engine_put(
    KvEngineRaw* engine,
    KvSlice key,
    KvSlice value,
    uint64_t* out_seq
);

KvStatus kv_engine_put_batch(
    KvEngineRaw* engine,
    const KvBatchEntry* entries,
    size_t entry_count,
    uint64_t* out_last_seq
);

KvStatus kv_engine_get(
    const KvEngineRaw* engine,
    KvSlice key,
    KvOwnedBuffer* out_buf
);

KvStatus kv_engine_delete(
    KvEngineRaw* engine,
    KvSlice key,
    uint8_t* out_existed
);

KvStatus kv_engine_stats(
    const KvEngineRaw* engine,
    KvEngineStats* out_stats
);

// Releases memory allocated inside kv_engine_get().
void kv_buffer_free(KvOwnedBuffer buf);

// Global atomic counter tracking live C++ heap objects (engines + active FFI read buffers).
// Used in automated tests to prove zero memory leaks across multithreaded FFI boundaries.
int64_t kv_live_allocations(void);

#ifdef __cplusplus
}
#endif

#endif // HTIANLABS_KV_ENGINE_H_
