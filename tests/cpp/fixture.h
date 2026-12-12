#include <plectrum/plectrum_probe.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #expr); exit(1); \
} } while (0)

static const plectrum_stream_reg_t target = {
    1, PLECTRUM_STAGE, PLECTRUM_SCALAR_F64, 8, 0, "target", "mm", "hand_base", "host_monotonic"
};
static const plectrum_stream_reg_t command = {
    2, PLECTRUM_FEEDBACK, PLECTRUM_SCALAR_F64, 8, 0, "command", "rad", "motor", "host_monotonic"
};

static int noop(void) {
    char name[32];
    snprintf(name, sizeof(name), "/plectrum_n_%ld", (long)getpid());
    plectrum_probe_t p = plectrum_probe_attach(name);
    plectrum_lane_t lane;
    plectrum_stream_t s;
    CHECK(!p.header);
    CHECK(plectrum_probe_claim(&p, &lane) == PLECTRUM_DISABLED);
    CHECK(plectrum_probe_find(&p, "target", &s) == PLECTRUM_DISABLED);
    double x = 3;
    for (int i = 0; i < 100000; ++i)
        CHECK(plectrum_probe_emit(&lane, &s, -1, &x, 8, NULL, 0, 0, NULL) == PLECTRUM_DISABLED);
    plectrum_probe_release(&lane);
    plectrum_probe_detach(&p);
    return 0;
}

static void setup(const char *name, plectrum_probe_t *p, plectrum_lane_t *lane, plectrum_stream_t *s) {
    *p = plectrum_probe_attach(name);
    CHECK(p->header && p->header->max_streams == 31);
    plectrum_stream_reg_t bad = target;
    bad.max_payload_len = p->slot_bytes - 95;
    CHECK(plectrum_probe_register(p, &bad) == PLECTRUM_ERR_INVALID);
    CHECK(plectrum_probe_register(p, &target) == PLECTRUM_OK);
    CHECK(plectrum_probe_find(p, "target", s) == PLECTRUM_OK);
    CHECK(plectrum_probe_claim(p, lane) == PLECTRUM_OK);
}

static void multi(plectrum_probe_t *p, plectrum_lane_t *lane, plectrum_stream_t *s) {
    plectrum_stream_t c;
    plectrum_ctx_t parent;
    CHECK(plectrum_probe_register(p, &command) == PLECTRUM_OK);
    CHECK(plectrum_probe_find(p, "command", &c) == PLECTRUM_OK);
    for (int i = 0; i < 32; ++i) {
        if (i % 2 == 0) {
            double x = i / 2 + 0.25;
            CHECK(plectrum_probe_emit(lane, s, 1000 + 100*i, &x, 8, NULL, 0, 0, &parent) == PLECTRUM_OK);
        }
        double x = i + 0.5;
        CHECK(plectrum_probe_emit(lane, &c, 1010 + 100*i, &x, 8, &parent, 1, 3, NULL) == PLECTRUM_OK);
    }
}
