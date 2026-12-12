#include <stdio.h> /* strict C11 must also work after a system header */
#include "fixture.h"

/* Inject invalid fields before publishing. Half-write mode exits before
 * write_pos changes, leaving a plausible frame in an uncommitted slot. */
static void inject(plectrum_lane_t *lane, int half) {
    for (uint64_t i = 0; i < 4; ++i) {
        plectrum_slot_header_t h = {0};
        h.stream_id = 1;
        h.epoch = 1;
        h.seq = i;
        h.payload_kind = PLECTRUM_SCALAR_F64;
        h.payload_len = 8;
        if (!half) {
            if (i == 0) h.payload_len = UINT32_MAX;
            if (i == 1) h.stream_id = UINT32_MAX;
            if (i == 2) h.parent_count = 99;
        }
        uint8_t *slot = (uint8_t *)lane->header + 384 + i * lane->slot_bytes;
        double x = 7.5;
        memcpy(slot, &h, 96);
        memcpy(slot + 96, &x, 8);
        if (half) _Exit(0);
        __atomic_store_n(&lane->header->write_pos, i + 1, __ATOMIC_RELEASE);
    }
}

int main(int argc, char **argv) {
    if (argc == 1) return noop();
    CHECK(argc == 3);
    if (!strcmp(argv[1], "unlink")) {
        CHECK(!strncmp(argv[2], "/plectrum_", 10));
        return shm_unlink(argv[2]) != 0;
    }
    plectrum_probe_t p;
    plectrum_lane_t lane;
    plectrum_stream_t s;
    setup(argv[2], &p, &lane, &s);
    if (!strcmp(argv[1], "multi")) multi(&p, &lane, &s);
    else if (!strcmp(argv[1], "half")) inject(&lane, 1);
    else if (!strcmp(argv[1], "bad")) inject(&lane, 0);
    else CHECK(0);
    plectrum_probe_release(&lane);
    plectrum_probe_detach(&p);
    return 0;
}
