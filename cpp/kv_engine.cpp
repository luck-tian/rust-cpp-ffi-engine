#include "kv_engine.h"

#include <atomic>
#include <cstring>
#include <memory>
#include <mutex>
#include <new>
#include <shared_mutex>
#include <string>
#include <unordered_map>
#include <vector>

namespace {

#if __cplusplus >= 201703L || (defined(_MSVC_LANG) && _MSVC_LANG >= 201703L)
using RwMutex = std::shared_mutex;
#else
using RwMutex = std::shared_timed_mutex;
#endif

std::atomic<int64_t> g_live_allocations{0};

// Fast 64-bit FNV-1a checksum used both for shard routing and payload integrity verification.
uint64_t fnv1a_64(const uint8_t* data, size_t len) noexcept {
    constexpr uint64_t kOffsetBasis = 14695981039346656037ULL;
    constexpr uint64_t kPrime = 1099511628211ULL;
    uint64_t hash = kOffsetBasis;
    for (size_t i = 0; i < len; ++i) {
        hash ^= static_cast<uint64_t>(data[i]);
        hash *= kPrime;
    }
    return hash;
}

struct Record {
    std::vector<uint8_t> payload;
    uint64_t checksum{0};
    uint64_t seq{0};
};

struct Shard {
    mutable RwMutex mu;
    std::unordered_map<std::string, Record> map;
    size_t payload_bytes{0};
};

} // namespace

struct KvEngineRaw {
    size_t max_key_len;
    std::vector<std::unique_ptr<Shard>> shards;
    std::atomic<uint64_t> seq_gen{0};
    mutable std::atomic<uint64_t> read_ops{0};
    std::atomic<uint64_t> write_ops{0};

    explicit KvEngineRaw(size_t shard_count, size_t max_klen)
        : max_key_len(max_klen) {
        shards.reserve(shard_count);
        for (size_t i = 0; i < shard_count; ++i) {
            shards.push_back(std::make_unique<Shard>());
        }
    }

    Shard& shard_for(const uint8_t* key_ptr, size_t key_len) const noexcept {
        const uint64_t h = fnv1a_64(key_ptr, key_len);
        return *shards[static_cast<size_t>(h % shards.size())];
    }
};

extern "C" {

KvStatus kv_engine_create(size_t shard_count, size_t max_key_len, KvEngineRaw** out_engine) {
    if (out_engine == nullptr || shard_count == 0 || shard_count > 1024 || max_key_len == 0) {
        return KV_ERR_INVALID_ARG;
    }
    *out_engine = nullptr;
    try {
        auto* raw = new KvEngineRaw(shard_count, max_key_len);
        g_live_allocations.fetch_add(1, std::memory_order_relaxed);
        *out_engine = raw;
        return KV_OK;
    } catch (const std::bad_alloc&) {
        return KV_ERR_OOM;
    } catch (...) {
        return KV_ERR_INTERNAL;
    }
}

void kv_engine_destroy(KvEngineRaw* engine) {
    if (engine != nullptr) {
        delete engine;
        g_live_allocations.fetch_sub(1, std::memory_order_relaxed);
    }
}

KvStatus kv_engine_put(
    KvEngineRaw* engine,
    KvSlice key,
    KvSlice value,
    uint64_t* out_seq
) {
    if (engine == nullptr || key.ptr == nullptr || key.len == 0 || key.len > engine->max_key_len) {
        return KV_ERR_INVALID_ARG;
    }
    if (value.len > 0 && value.ptr == nullptr) {
        return KV_ERR_INVALID_ARG;
    }

    try {
        Record rec;
        rec.payload.resize(value.len);
        if (value.len > 0) {
            std::memcpy(rec.payload.data(), value.ptr, value.len);
        }
        rec.checksum = fnv1a_64(rec.payload.data(), rec.payload.size());
        rec.seq = engine->seq_gen.fetch_add(1, std::memory_order_acq_rel) + 1;

        std::string key_str(reinterpret_cast<const char*>(key.ptr), key.len);
        Shard& shard = engine->shard_for(key.ptr, key.len);
        {
            std::unique_lock<RwMutex> lock(shard.mu);
            auto it = shard.map.find(key_str);
            if (it != shard.map.end()) {
                shard.payload_bytes -= it->second.payload.size();
                shard.payload_bytes += rec.payload.size();
                it->second = std::move(rec);
            } else {
                shard.payload_bytes += rec.payload.size();
                shard.map.emplace(std::move(key_str), std::move(rec));
            }
        }

        engine->write_ops.fetch_add(1, std::memory_order_relaxed);
        if (out_seq != nullptr) {
            *out_seq = engine->seq_gen.load(std::memory_order_acquire);
        }
        return KV_OK;
    } catch (const std::bad_alloc&) {
        return KV_ERR_OOM;
    } catch (...) {
        return KV_ERR_INTERNAL;
    }
}

KvStatus kv_engine_put_batch(
    KvEngineRaw* engine,
    const KvBatchEntry* entries,
    size_t entry_count,
    uint64_t* out_last_seq
) {
    if (engine == nullptr || (entry_count > 0 && entries == nullptr)) {
        return KV_ERR_INVALID_ARG;
    }
    for (size_t i = 0; i < entry_count; ++i) {
        const auto& e = entries[i];
        if (e.key.ptr == nullptr || e.key.len == 0 || e.key.len > engine->max_key_len) {
            return KV_ERR_INVALID_ARG;
        }
        if (e.value.len > 0 && e.value.ptr == nullptr) {
            return KV_ERR_INVALID_ARG;
        }
    }

    uint64_t last_seq = engine->seq_gen.load(std::memory_order_acquire);
    for (size_t i = 0; i < entry_count; ++i) {
        const KvStatus st = kv_engine_put(engine, entries[i].key, entries[i].value, &last_seq);
        if (st != KV_OK) {
            return st;
        }
    }
    if (out_last_seq != nullptr) {
        *out_last_seq = last_seq;
    }
    return KV_OK;
}

KvStatus kv_engine_get(
    const KvEngineRaw* engine,
    KvSlice key,
    KvOwnedBuffer* out_buf
) {
    if (engine == nullptr || out_buf == nullptr || key.ptr == nullptr || key.len == 0 ||
        key.len > engine->max_key_len) {
        return KV_ERR_INVALID_ARG;
    }
    out_buf->ptr = nullptr;
    out_buf->len = 0;
    out_buf->seq = 0;

    try {
        const std::string key_str(reinterpret_cast<const char*>(key.ptr), key.len);
        const Shard& shard = engine->shard_for(key.ptr, key.len);

        std::shared_lock<RwMutex> lock(shard.mu);
        const auto it = shard.map.find(key_str);
        if (it == shard.map.end()) {
            engine->read_ops.fetch_add(1, std::memory_order_relaxed);
            return KV_ERR_NOT_FOUND;
        }

        const Record& rec = it->second;
        const uint64_t actual_crc = fnv1a_64(rec.payload.data(), rec.payload.size());
        if (actual_crc != rec.checksum) {
            return KV_ERR_CORRUPTED;
        }

        uint8_t* raw_copy = nullptr;
        if (!rec.payload.empty()) {
            raw_copy = new uint8_t[rec.payload.size()];
            std::memcpy(raw_copy, rec.payload.data(), rec.payload.size());
            g_live_allocations.fetch_add(1, std::memory_order_relaxed);
        }

        out_buf->ptr = raw_copy;
        out_buf->len = rec.payload.size();
        out_buf->seq = rec.seq;
        engine->read_ops.fetch_add(1, std::memory_order_relaxed);
        return KV_OK;
    } catch (const std::bad_alloc&) {
        return KV_ERR_OOM;
    } catch (...) {
        return KV_ERR_INTERNAL;
    }
}

KvStatus kv_engine_delete(
    KvEngineRaw* engine,
    KvSlice key,
    uint8_t* out_existed
) {
    if (engine == nullptr || key.ptr == nullptr || key.len == 0 || key.len > engine->max_key_len) {
        return KV_ERR_INVALID_ARG;
    }
    try {
        const std::string key_str(reinterpret_cast<const char*>(key.ptr), key.len);
        Shard& shard = engine->shard_for(key.ptr, key.len);
        uint8_t existed = 0;
        {
            std::unique_lock<RwMutex> lock(shard.mu);
            auto it = shard.map.find(key_str);
            if (it != shard.map.end()) {
                shard.payload_bytes -= it->second.payload.size();
                shard.map.erase(it);
                existed = 1;
            }
        }
        engine->write_ops.fetch_add(1, std::memory_order_relaxed);
        if (out_existed != nullptr) {
            *out_existed = existed;
        }
        return KV_OK;
    } catch (...) {
        return KV_ERR_INTERNAL;
    }
}

KvStatus kv_engine_stats(
    const KvEngineRaw* engine,
    KvEngineStats* out_stats
) {
    if (engine == nullptr || out_stats == nullptr) {
        return KV_ERR_INVALID_ARG;
    }
    size_t keys = 0;
    size_t bytes = 0;
    for (const auto& shard : engine->shards) {
        std::shared_lock<RwMutex> lock(shard->mu);
        keys += shard->map.size();
        bytes += shard->payload_bytes;
    }
    out_stats->total_keys = keys;
    out_stats->total_payload_bytes = bytes;
    out_stats->latest_seq = engine->seq_gen.load(std::memory_order_acquire);
    out_stats->read_ops = engine->read_ops.load(std::memory_order_relaxed);
    out_stats->write_ops = engine->write_ops.load(std::memory_order_relaxed);
    return KV_OK;
}

void kv_buffer_free(KvOwnedBuffer buf) {
    if (buf.ptr != nullptr) {
        delete[] buf.ptr;
        g_live_allocations.fetch_sub(1, std::memory_order_relaxed);
    }
}

int64_t kv_live_allocations(void) {
    return g_live_allocations.load(std::memory_order_acquire);
}

} // extern "C"
