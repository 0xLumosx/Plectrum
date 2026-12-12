/* SPDX-License-Identifier: MIT OR Apache-2.0
 * Plectrum v1, 64-bit little-endian Linux and macOS.
 * Management: attach -> register/find -> claim one lane per thread. Use
 * one local stream cursor per (stream_id, epoch), owned by one producer.
 * Stop emitting before release, then detach after all lanes are released.
 */
#ifndef PLECTRUM_PROBE_H
#define PLECTRUM_PROBE_H

#include <fcntl.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

/* Strict C11 can hide POSIX declarations if another header was included
 * before this file. Use Linux's clockid_t ABI without changing feature
 * macros for the rest of the caller's translation unit. */
#if defined(__linux__) && !defined(CLOCK_MONOTONIC)
#ifdef __cplusplus
extern "C"
#endif
int clock_gettime(int, struct timespec *);
#define PL_MONOTONIC 1
#else
#define PL_MONOTONIC CLOCK_MONOTONIC
#endif

#if defined(__cplusplus)
#define PL_ASSERT(x) static_assert((x), #x)
#define PL_ALIGN(n) alignas(n)
#define PL_ALIGNOF(t) alignof(t)
#else
#define PL_ASSERT(x) __extension__ _Static_assert((x), #x)
#define PL_ALIGN(n) _Alignas(n)
#define PL_ALIGNOF(t) _Alignof(t)
#endif
PL_ASSERT(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__);
PL_ASSERT(sizeof(void *) == 8 && sizeof(double) == 8);
PL_ASSERT(__atomic_always_lock_free(8, 0));
PL_ASSERT(__atomic_always_lock_free(4, 0));

enum {
    PLECTRUM_OK = 0, PLECTRUM_DISABLED = 1,
    PLECTRUM_ERR_INVALID = -1, PLECTRUM_ERR_BUSY = -2,
    PLECTRUM_ERR_RING_FULL = -3, PLECTRUM_ERR_NOT_FOUND = -4,
    PLECTRUM_STAGE = 1, PLECTRUM_FEEDBACK = 2,
    PLECTRUM_SCALAR_F64 = 1, PLECTRUM_TIPS_XYZ_MM = 2,
    PLECTRUM_F64_VECTOR = 3, PLECTRUM_JOINT_STATE_F64 = 4,
    PLECTRUM_MAX_STREAMS = 31, PLECTRUM_FLAG_PARENT_OVERFLOW = 1,
    PLECTRUM_FREE = 0, PLECTRUM_CLAIMED = 1, PLECTRUM_DRAINING = 2
};

typedef struct {
    uint32_t stream_id, epoch;
    uint64_t seq;
} plectrum_ctx_t;

typedef struct {
    PL_ALIGN(8) uint32_t stream_id;
    uint16_t role, payload_kind;
    uint32_t max_payload_len, clock_domain_id;
    char name[32], unit[16], frame[32], clock_domain[32];
} plectrum_stream_reg_t;

typedef struct {
    uint8_t magic[8];
    uint16_t abi_major, abi_minor;
    uint32_t header_bytes, lane_count, slot_bytes, slot_count, max_streams;
    uint64_t session_epoch;
    PL_ALIGN(8) uint64_t sidecar_heartbeat_ns;
    PL_ALIGN(8) uint64_t registered_stream_count;
    uint8_t reserved_hdr[72];
    plectrum_stream_reg_t streams[PLECTRUM_MAX_STREAMS];
} plectrum_segment_header_t;

typedef struct {
    PL_ALIGN(128) uint32_t state;
    uint32_t owner_pid, owner_tid, generation;
    uint8_t pad_ctrl[112];
    PL_ALIGN(128) uint64_t write_pos;
    PL_ALIGN(8) uint64_t dropped_total;
    uint8_t pad_prod[112];
    PL_ALIGN(128) uint64_t read_pos;
    uint32_t consumer_state;
    uint8_t pad_cons[116];
} plectrum_lane_header_t;

typedef struct {
    uint32_t stream_id, epoch;
    uint64_t seq;
    int64_t t_source_ns;
    uint32_t payload_len;
    uint16_t payload_kind;
    uint8_t parent_count, flags;
    plectrum_ctx_t parents[4];
} plectrum_slot_header_t;

PL_ASSERT(sizeof(plectrum_ctx_t) == 16);
PL_ASSERT(sizeof(plectrum_stream_reg_t) == 128 && PL_ALIGNOF(plectrum_stream_reg_t) == 8);
PL_ASSERT(sizeof(plectrum_segment_header_t) == 4096);
PL_ASSERT(sizeof(plectrum_lane_header_t) == 384 && PL_ALIGNOF(plectrum_lane_header_t) == 128);
PL_ASSERT(sizeof(plectrum_slot_header_t) == 96 && PL_ALIGNOF(plectrum_slot_header_t) == 8);
#define PL_OFF(t, f, n) PL_ASSERT(offsetof(plectrum_##t##_t, f) == (n))
PL_OFF(ctx, stream_id, 0);
PL_OFF(ctx, epoch, 4);
PL_OFF(ctx, seq, 8);
PL_OFF(stream_reg, stream_id, 0);
PL_OFF(stream_reg, role, 4);
PL_OFF(stream_reg, payload_kind, 6);
PL_OFF(stream_reg, max_payload_len, 8);
PL_OFF(stream_reg, clock_domain_id, 12);
PL_OFF(stream_reg, name, 16);
PL_OFF(stream_reg, unit, 48);
PL_OFF(stream_reg, frame, 64);
PL_OFF(stream_reg, clock_domain, 96);
PL_OFF(segment_header, magic, 0);
PL_OFF(segment_header, abi_major, 8);
PL_OFF(segment_header, abi_minor, 10);
PL_OFF(segment_header, header_bytes, 12);
PL_OFF(segment_header, lane_count, 16);
PL_OFF(segment_header, slot_bytes, 20);
PL_OFF(segment_header, slot_count, 24);
PL_OFF(segment_header, max_streams, 28);
PL_OFF(segment_header, session_epoch, 32);
PL_OFF(segment_header, sidecar_heartbeat_ns, 40);
PL_OFF(segment_header, registered_stream_count, 48);
PL_OFF(segment_header, reserved_hdr, 56);
PL_OFF(segment_header, streams, 128);
PL_OFF(lane_header, state, 0);
PL_OFF(lane_header, owner_pid, 4);
PL_OFF(lane_header, owner_tid, 8);
PL_OFF(lane_header, generation, 12);
PL_OFF(lane_header, pad_ctrl, 16);
PL_OFF(lane_header, write_pos, 128);
PL_OFF(lane_header, dropped_total, 136);
PL_OFF(lane_header, pad_prod, 144);
PL_OFF(lane_header, read_pos, 256);
PL_OFF(lane_header, consumer_state, 264);
PL_OFF(lane_header, pad_cons, 268);
PL_OFF(slot_header, stream_id, 0);
PL_OFF(slot_header, epoch, 4);
PL_OFF(slot_header, seq, 8);
PL_OFF(slot_header, t_source_ns, 16);
PL_OFF(slot_header, payload_len, 24);
PL_OFF(slot_header, payload_kind, 28);
PL_OFF(slot_header, parent_count, 30);
PL_OFF(slot_header, flags, 31);
PL_OFF(slot_header, parents, 32);
#undef PL_OFF
#undef PL_ASSERT
#undef PL_ALIGN
#undef PL_ALIGNOF

/* All state below is process-local. */
typedef struct {
    plectrum_segment_header_t *header;
    size_t bytes, stride;
    uint32_t lane_count, slot_count, slot_bytes;
} plectrum_probe_t;

typedef struct {
    plectrum_lane_header_t *header;
    uint64_t write_pos, cached_read_pos;
    uint32_t slot_count, slot_bytes;
} plectrum_lane_t;

typedef struct {
    uint32_t stream_id, epoch;
    uint64_t next_seq;
    uint32_t max_payload_len;
    uint16_t payload_kind;
} plectrum_stream_t;

static inline void plectrum_probe_detach(plectrum_probe_t *p) {
    if (p->header) munmap(p->header, p->bytes);
    memset(p, 0, sizeof(*p));
}

/* A missing or incompatible recorder yields a disabled handle. No retries. */
static inline plectrum_probe_t plectrum_probe_attach(const char *shm_name) {
    plectrum_probe_t p;
    struct stat st;
    memset(&p, 0, sizeof(p));
    int fd = shm_open(shm_name, O_RDWR, 0);
    if (fd < 0) return p;
    if (fstat(fd, &st) || st.st_size < 4096) {
        close(fd);
        return p;
    }
    size_t bytes = (size_t)st.st_size;
    void *base = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (base == MAP_FAILED) return p;
    plectrum_segment_header_t *h = (plectrum_segment_header_t *)base;
    /* Heartbeat is published after initialization. */
    if (__atomic_load_n(&h->sidecar_heartbeat_ns, __ATOMIC_ACQUIRE) == 0 ||
        memcmp(h->magic, "PLCTRM01", 8) || h->abi_major != 1 || h->abi_minor != 0 ||
        h->header_bytes != 4096 || h->max_streams != PLECTRUM_MAX_STREAMS) {
        munmap(base, bytes);
        return p;
    }
    uint32_t n = h->slot_count, b = h->slot_bytes, lanes = h->lane_count;
    size_t stride = 384 + (size_t)n * b;
    if (!lanes || !n || (n & (n - 1)) || b < 128 || b % 8 || stride % 128 ||
        stride > (bytes - 4096) / lanes) {
        munmap(base, bytes);
        return p;
    }
    p.header = h;
    p.bytes = bytes;
    p.stride = stride;
    p.lane_count = lanes;
    p.slot_count = n;
    p.slot_bytes = b;
    return p;
}

static inline int plectrum_valid_reg(const plectrum_stream_reg_t *r, uint32_t bytes) {
    return r->stream_id && r->stream_id <= PLECTRUM_MAX_STREAMS &&
        r->role >= 1 && r->role <= 2 && r->payload_kind >= 1 && r->payload_kind <= 4 &&
        r->max_payload_len <= bytes - 96 && r->name[0] &&
        memchr(r->name, 0, sizeof(r->name)) && memchr(r->unit, 0, sizeof(r->unit)) &&
        memchr(r->frame, 0, sizeof(r->frame)) && memchr(r->clock_domain, 0, sizeof(r->clock_domain));
}

static inline int plectrum_probe_find(const plectrum_probe_t *p, const char *name,
                                      plectrum_stream_t *out) {
    memset(out, 0, sizeof(*out));
    if (!p->header) return PLECTRUM_DISABLED;
    uint64_t count = __atomic_load_n(&p->header->registered_stream_count, __ATOMIC_ACQUIRE);
    if (count > PLECTRUM_MAX_STREAMS) return PLECTRUM_ERR_INVALID;
    for (size_t i = 0; i < count; ++i) {
        plectrum_stream_reg_t r = p->header->streams[i];
        if (!plectrum_valid_reg(&r, p->slot_bytes)) return PLECTRUM_ERR_INVALID;
        if (strcmp(r.name, name) == 0) {
            out->stream_id = r.stream_id;
            out->epoch = 1;
            out->max_payload_len = r.max_payload_len;
            out->payload_kind = r.payload_kind;
            return PLECTRUM_OK;
        }
    }
    return PLECTRUM_ERR_NOT_FOUND;
}

/* Reserve the next entry via its initially zero ID. Only the count publishes
 * a complete descriptor. A racing registrar returns BUSY without spinning. */
static inline int plectrum_probe_register(const plectrum_probe_t *p, const plectrum_stream_reg_t *r) {
    if (!p->header) return PLECTRUM_DISABLED;
    if (!plectrum_valid_reg(r, p->slot_bytes)) return PLECTRUM_ERR_INVALID;
    uint64_t count = __atomic_load_n(&p->header->registered_stream_count, __ATOMIC_ACQUIRE);
    if (count >= PLECTRUM_MAX_STREAMS) return PLECTRUM_ERR_INVALID;
    for (size_t i = 0; i < count; ++i) {
        const plectrum_stream_reg_t *prev = &p->header->streams[i];
        if (prev->stream_id == r->stream_id || strncmp(prev->name, r->name, 32) == 0)
            return PLECTRUM_ERR_INVALID;
    }
    plectrum_stream_reg_t *entry = &p->header->streams[count];
    uint32_t expected = 0;
    if (!__atomic_compare_exchange_n(&entry->stream_id, &expected, r->stream_id, 0,
                                     __ATOMIC_ACQ_REL, __ATOMIC_RELAXED))
        return PLECTRUM_ERR_BUSY;
    memcpy((uint8_t *)entry + 4, (const uint8_t *)r + 4, sizeof(*r) - 4);
    __atomic_store_n(&p->header->registered_stream_count, count + 1, __ATOMIC_RELEASE);
    return PLECTRUM_OK;
}

static inline int plectrum_probe_claim(const plectrum_probe_t *p, plectrum_lane_t *out) {
    memset(out, 0, sizeof(*out));
    if (!p->header) return PLECTRUM_DISABLED;
    for (size_t i = 0; i < p->lane_count; ++i) {
        uint8_t *base = (uint8_t *)p->header + 4096 + i * p->stride;
        plectrum_lane_header_t *h = (plectrum_lane_header_t *)base;
        uint32_t expected = PLECTRUM_FREE;
        if (!__atomic_compare_exchange_n(&h->state, &expected, PLECTRUM_CLAIMED, 0,
                                         __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) continue;
        h->owner_pid = (uint32_t)getpid();
#if defined(__linux__) && defined(__USE_GNU)
        h->owner_tid = (uint32_t)gettid();
#else
        h->owner_tid = (uint32_t)(uintptr_t)pthread_self();
#endif
        __atomic_fetch_add(&h->generation, 1, __ATOMIC_RELAXED);
#if defined(__linux__)
        /* Touch each mapped page only during non-RT setup. */
        for (size_t off = 384; off < p->stride; off += 4096)
            *(volatile uint8_t *)(base + off) = 0;
        *(volatile uint8_t *)(base + p->stride - 1) = 0;
#endif
        out->header = h;
        out->slot_count = p->slot_count;
        out->slot_bytes = p->slot_bytes;
        out->write_pos = __atomic_load_n(&h->write_pos, __ATOMIC_RELAXED);
        out->cached_read_pos = __atomic_load_n(&h->read_pos, __ATOMIC_ACQUIRE);
        return PLECTRUM_OK;
    }
    return PLECTRUM_ERR_BUSY;
}

static inline void plectrum_probe_release(plectrum_lane_t *lane) {
    if (lane->header)
        __atomic_store_n(&lane->header->state, PLECTRUM_DRAINING, __ATOMIC_RELEASE);
    lane->header = NULL;
}

/* ctx (optional) receives the attempted identity even on RING_FULL. */
static inline int plectrum_probe_emit(plectrum_lane_t *lane, plectrum_stream_t *stream,
    int64_t t_source_ns, const void *payload, uint32_t len,
    const plectrum_ctx_t *parents, size_t parent_count, uint8_t phase_hint,
    plectrum_ctx_t *ctx) {
    if (!lane->header) return PLECTRUM_DISABLED;
    if (len > stream->max_payload_len || len > lane->slot_bytes - 96 || phase_hint > 4 ||
        (len && !payload) || (parent_count && !parents)) return PLECTRUM_ERR_INVALID;
    plectrum_ctx_t id = {stream->stream_id, stream->epoch, stream->next_seq++};
    uint64_t pos = lane->write_pos;
    if (pos - lane->cached_read_pos == lane->slot_count) {
        lane->cached_read_pos = __atomic_load_n(&lane->header->read_pos, __ATOMIC_ACQUIRE);
        if (pos - lane->cached_read_pos == lane->slot_count) {
            __atomic_fetch_add(&lane->header->dropped_total, 1, __ATOMIC_RELAXED);
            if (ctx) *ctx = id;
            return PLECTRUM_ERR_RING_FULL;
        }
    }
    if (t_source_ns < 0) {
        struct timespec ts;
        clock_gettime(PL_MONOTONIC, &ts);
        t_source_ns = (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
    }
    plectrum_slot_header_t h;
    memset(&h, 0, sizeof(h));
    h.stream_id = id.stream_id;
    h.epoch = id.epoch;
    h.seq = id.seq;
    h.t_source_ns = t_source_ns;
    h.payload_len = len;
    h.payload_kind = stream->payload_kind;
    h.parent_count = (uint8_t)(parent_count > 4 ? 4 : parent_count);
    h.flags = (uint8_t)((phase_hint << 4) | (parent_count > 4 ? PLECTRUM_FLAG_PARENT_OVERFLOW : 0));
    if (h.parent_count) memcpy(h.parents, parents, h.parent_count * sizeof(*parents));
    uint8_t *dst = (uint8_t *)lane->header + 384 + (pos & (lane->slot_count - 1)) * lane->slot_bytes;
    memcpy(dst, &h, sizeof(h));
    if (len) memcpy(dst + sizeof(h), payload, len);
    lane->write_pos = pos + 1;
    __atomic_store_n(&lane->header->write_pos, pos + 1, __ATOMIC_RELEASE);
    if (ctx) *ctx = id;
    return PLECTRUM_OK;
}
#undef PL_MONOTONIC
#endif
