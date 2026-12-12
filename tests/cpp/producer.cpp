#include "fixture.h"
#include <algorithm>
#include <chrono>
#include <thread>
#include <vector>

static void wrap(plectrum_lane_t *lane, plectrum_stream_t *s) {
    plectrum_ctx_t parent{};
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(30);
    for (int i = 0; i < 50000; ++i) {
        // Flow control belongs to the integrity fixture, never to emit().
        while (lane->write_pos - __atomic_load_n(&lane->header->read_pos, __ATOMIC_ACQUIRE)
               == lane->slot_count) {
            CHECK(std::chrono::steady_clock::now() < deadline);
            std::this_thread::yield();
        }
        double x = i + 0.125;
        CHECK(plectrum_probe_emit(lane, s, 100000 + i, &x, 8, &parent, i != 0, 0, &parent) == PLECTRUM_OK);
    }
}

static void bench(plectrum_lane_t *lane, plectrum_stream_t *s) {
    using namespace std::chrono;
    std::vector<long long> ns(50000);
    for (size_t i = 0; i < ns.size(); ++i) {
        double x = i + 0.25;
        auto start = steady_clock::now();
        int result = plectrum_probe_emit(lane, s, (int64_t)i, &x, 8, nullptr, 0, 0, nullptr);
        ns[i] = duration_cast<nanoseconds>(steady_clock::now() - start).count();
        CHECK(result == PLECTRUM_OK);
    }
    std::sort(ns.begin(), ns.end());
    printf("C++17 n=50000 P50=%lld ns P99=%lld ns\n", ns[24999], ns[49499]);
}

static void survive(plectrum_lane_t *lane, plectrum_stream_t *s) {
    puts("attached");
    fflush(stdout);
    CHECK(getchar() == 'x');
    double x = 0;
    for (unsigned i = 0; i < 100000; ++i) {
        int r = plectrum_probe_emit(lane, s, i, &x, 8, nullptr, 0, 0, nullptr);
        CHECK(r == (i < lane->slot_count ? PLECTRUM_OK : PLECTRUM_ERR_RING_FULL));
    }
    CHECK(__atomic_load_n(&lane->header->dropped_total, __ATOMIC_RELAXED) == 100000 - lane->slot_count);
}

int main(int argc, char **argv) {
    if (argc == 1) return noop();
    CHECK(argc == 3);
    plectrum_probe_t p;
    plectrum_lane_t lane;
    plectrum_stream_t s;
    setup(argv[2], &p, &lane, &s);
    if (!strcmp(argv[1], "multi")) multi(&p, &lane, &s);
    else if (!strcmp(argv[1], "wrap")) wrap(&lane, &s);
    else if (!strcmp(argv[1], "bench")) bench(&lane, &s);
    else if (!strcmp(argv[1], "survive")) survive(&lane, &s);
    else CHECK(false);
    plectrum_probe_release(&lane);
    plectrum_probe_detach(&p);
}
