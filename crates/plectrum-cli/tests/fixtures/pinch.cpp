#include <plectrum/plectrum_probe.h>
#include <cstdio>
#include <cstdlib>

#define CHECK(expr) do { if (!(expr)) { \
    std::fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #expr); std::exit(1); \
} } while (0)

int main(int argc, char **argv) {
    CHECK(argc == 2);
    auto probe = plectrum_probe_attach(argv[1]);
    CHECK(probe.header);
    const char *names[] = {"target", "proposal", "limited", "command"};
    plectrum_stream_t streams[4];
    for (unsigned i = 0; i < 4; ++i) {
        plectrum_stream_reg_t descriptor = {
            i + 1, PLECTRUM_STAGE, PLECTRUM_SCALAR_F64, 8, 0,
            "", "mm", "hand_base", "host_monotonic"
        };
        std::snprintf(descriptor.name, sizeof(descriptor.name), "%s", names[i]);
        CHECK(plectrum_probe_register(&probe, &descriptor) == PLECTRUM_OK);
        CHECK(plectrum_probe_find(&probe, names[i], &streams[i]) == PLECTRUM_OK);
    }
    plectrum_lane_t lane;
    CHECK(plectrum_probe_claim(&probe, &lane) == PLECTRUM_OK);
    const double stages[][3] = {
        {30, 30, 30}, {12, 12, 12}, {0.5, 0.7, 8.6}, {0.5, 0.7, 0.8},
        {0.5, 0.7, 0.8}, {15, 15, 15}, {25, 25, 25}
    };
    const uint8_t phases[] = {1, 2, 2, 3, 3, 4, 4};
    plectrum_ctx_t parents[3]{};
    plectrum_ctx_t command_parent{};
    auto emit = [&](unsigned stream, int64_t ms, double value, const plectrum_ctx_t *parent,
                    uint8_t phase, plectrum_ctx_t *ctx) {
        CHECK(plectrum_probe_emit(&lane, &streams[stream], ms * 1000000, &value,
                                 sizeof(value), parent, parent != nullptr, phase, ctx) == PLECTRUM_OK);
    };
    for (int ms = 0; ms <= 123; ++ms) {
        const int sample = ms / 20;
        const auto &values = stages[sample];
        switch (ms % 20) {
        case 0: emit(0, ms, values[0], nullptr, phases[sample], &parents[0]); break;
        case 1: emit(1, ms, values[1], &parents[0], 0, &parents[1]); break;
        case 2: emit(2, ms, values[2], &parents[1], 0, &parents[2]); break;
        }
        if (ms >= 3) {
            const double command = ms == 73 ? 6.0 : stages[(ms - 3) / 20][2];
            // Switch parents only when the downstream command adopts the next output.
            if (ms % 20 == 3) command_parent = parents[2];
            emit(3, ms, command, &command_parent, 0, nullptr);
        }
    }
    plectrum_probe_release(&lane);
    plectrum_probe_detach(&probe);
}
