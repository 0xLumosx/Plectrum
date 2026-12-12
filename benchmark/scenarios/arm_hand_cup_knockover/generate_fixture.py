#!/usr/bin/env python3
"""Generate native Plectrum MCAP fixture pairs using only the Python standard library."""

import argparse
import json
from pathlib import Path
import struct


HERE = Path(__file__).resolve().parent
NS_PER_MS = 1_000_000
LAST_MS = 399
EPOCH = 1
MCAP_MAGIC = b"\x89MCAP0\r\n"
OBS_MAGIC = 0x504F4201
# stream name, direct parent ID (zero for the root), period in ms
TOPOLOGY = (
    ("target", 0, 20),
    ("hand_policy", 1, 5),
    ("hand_limiter", 2, 1),
    ("command", 3, 1),
    ("arm_planner", 1, 5),
    ("arm_command", 5, 1),
)
CLOCK = {
    "clock_domain_id": 0,
    "clock_domain": "fixture_monotonic",
    "ref_domain": "fixture_monotonic",
    "offset_ns": 0,
    "uncertainty_ns": 0,
    "t_sample_ns": 0,
}
CHANNEL_KEYS = (
    "stream_id", "name", "role", "payload_kind", "unit", "frame",
    "clock_domain_id", "clock_domain",
)


def make_run(variant):
    streams = [
        {
            "stream_id": stream_id,
            "name": name,
            "role": "stage",
            "payload_kind": "scalar_f64",
            "unit": "rad",
            "frame": "hand_base" if name.startswith("hand_") or name == "command" else "base_link",
            "clock_domain_id": CLOCK["clock_domain_id"],
            "clock_domain": CLOCK["clock_domain"],
            "upstream": [parent_id] if parent_id else [],
        }
        for stream_id, (name, parent_id, _) in enumerate(TOPOLOGY, 1)
    ]
    streams[2].update(
        joint_names=["finger_left_joint"],
        contract={
            "r_max": [2.0],
            "bounds": [[0.0, 0.6]],
            "tol": 0.0001,
            "max_lag_ns": None,
        },
    )
    return {
        "run_id": variant,
        "trial_id": "cup_knockover_01",
        "task": "tracking",
        "streams": streams,
        "clocks": [CLOCK],
        "sample_period_ms": 20,
        "criteria": {"tracking_max": 0.4},
        "provenance": {
            "source_id": "synthetic_cup_knockover",
            "initial_state_id": "open_and_lowered",
            "model_id": "hand_arm_v1",
            "fixed_config_id": "cup_knockover_v1",
            "variant": variant,
        },
        "urdf_xml": (HERE / "hand_arm.urdf").read_text(encoding="utf-8"),
        "use_urdf_limits": True,
        "contact_mode": "free",
        "cross_chain_rules": [
            {
                "name": "hand_closed_before_arm_lift",
                "first_stream": "command",
                "first_channel": 0,
                "first_threshold": 0.4,
                "first_dir": "at_least",
                "second_stream": "arm_command",
                "second_channel": 0,
                "second_threshold": 0.05,
                "second_dir": "at_least",
                "min_margin_ns": 10_000_000,
            },
        ],
    }


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, indent=2).encode()


def length_prefixed(data):
    return struct.pack("<I", len(data)) + data


def string(value):
    return length_prefixed(value.encode())


def record(opcode, data):
    return struct.pack("<BQ", opcode, len(data)) + data


def schema(schema_id, name, encoding, definition=b""):
    return record(0x03, struct.pack("<H", schema_id) + string(name)
                  + string(encoding) + length_prefixed(definition))


def channel(channel_id, schema_id, topic, encoding, metadata):
    fields = b"".join(string(key) + string(value) for key, value in metadata.items())
    return record(0x04, struct.pack("<HH", channel_id, schema_id) + string(topic)
                  + string(encoding) + length_prefixed(fields))


def message(channel_id, seq, t_ns, data):
    return record(0x05, struct.pack("<HIQQ", channel_id, seq, t_ns, t_ns) + data)


def observation(stream_id, seq, t_ns, value, parent_id, parent_seq):
    parents = struct.pack("<IIQ", parent_id, EPOCH, parent_seq) if parent_id else b""
    header = struct.pack(
        "<IIIHHQqqqHHI", OBS_MAGIC, stream_id, EPOCH, 0, bool(parent_id),
        seq, t_ns, -1, -1, 1, 0, 8,
    )
    return message(stream_id, seq, t_ns, header + parents + struct.pack("<d", value))


def capture(run, policy_ms):
    data = bytearray(MCAP_MAGIC)
    data += record(0x01, string("") + string("plectrum-cup-fixture"))
    data += schema(1, "plectrum.observation.v1", "plectrum.binary.v1")
    for stream in run["streams"]:
        metadata = {f"plectrum.{key}": str(stream[key]) for key in CHANNEL_KEYS}
        data += channel(stream["stream_id"], 1, f"/plectrum/stream/{stream['name']}",
                        "plectrum.obs.v1", metadata)

    for channel_id, name in enumerate(("run_config", "clock_sync", "capture_health"), 7):
        schema_id = channel_id - 5
        data += schema(schema_id, f"plectrum.{name}.v1", "jsonschema", b'{"type":"object"}')
        data += channel(channel_id, schema_id, f"/plectrum/{name}", "json", {})
    data += message(7, 0, 0, json_bytes(run))
    data += message(8, 0, 0, json_bytes(CLOCK))

    # The two 200 Hz tasks read the latest 50 Hz root. The hand limiter reads
    # the previous policy publication when both run on the same tick, except
    # at startup where the zero-valued initial policy sample is ready first.
    for ms in range(LAST_MS + 1):
        closed = min(max(ms - policy_ms, 0), 200) / 500
        lift = min(max(ms - 200, 0), 50) / 1000
        values = (0.4 if ms >= 20 else 0.0, 0.4 if ms >= policy_ms else 0.0,
                  closed, closed, lift, lift)
        for stream_id, (_, parent_id, period) in enumerate(TOPOLOGY, 1):
            if ms % period:
                continue
            parent_ms = max(ms - 1, 0) if stream_id == 3 else ms
            parent_seq = parent_ms // TOPOLOGY[parent_id - 1][2] if parent_id else 0
            data += observation(stream_id, ms // period, ms * NS_PER_MS,
                                values[stream_id - 1], parent_id, parent_seq)

    health = {
        "schema": "plectrum.capture_health.v1",
        "session_epoch": EPOCH,
        "finalized": True,
        "unattributed_drops": 0,
        "rejected_frames": 0,
        "streams": [],
    }
    for stream_id, (name, _, period) in enumerate(TOPOLOGY, 1):
        last_seq = LAST_MS // period
        health["streams"].append({
            "stream_id": stream_id,
            "name": name,
            "epoch": EPOCH,
            "produced_first_seq": 0,
            "produced_last_seq": last_seq,
            "produced_count": last_seq + 1,
            "probe_dropped_count": 0,
            "consumed_count": last_seq + 1,
            "persisted_count": last_seq + 1,
            "seq_gaps": [],
        })
    data += message(9, 0, LAST_MS * NS_PER_MS, json_bytes(health))
    # MCAP permits a zero CRC and an omitted summary for linear reads.
    data += record(0x0F, struct.pack("<I", 0))
    data += record(0x02, struct.pack("<QQI", 0, 0, 0))
    data += MCAP_MAGIC
    return data


def read_record(data, offset):
    opcode, size = struct.unpack_from("<BQ", data, offset)
    start = offset + 9
    end = start + size
    assert end <= len(data) - len(MCAP_MAGIC), "truncated MCAP record"
    return opcode, data[start:end], end


def read_samples(path, run):
    data = path.read_bytes()
    assert data.startswith(MCAP_MAGIC) and data.endswith(MCAP_MAGIC), path
    streams = {sid: [] for sid in range(1, len(TOPOLOGY) + 1)}
    controls = {}
    offset = len(MCAP_MAGIC)
    while offset < len(data) - len(MCAP_MAGIC):
        opcode, payload, offset = read_record(data, offset)
        if opcode != 0x05:
            continue
        channel_id, mcap_seq, log_ns, publish_ns = struct.unpack_from("<HIQQ", payload)
        frame = payload[22:]
        if channel_id not in streams:
            controls[channel_id] = json.loads(frame)
            continue
        magic, sid, epoch, flags, parent_count, seq, source_ns, emit_ns, ingest_ns, kind, phase, size = (
            struct.unpack_from("<IIIHHQqqqHHI", frame)
        )
        assert (magic, sid, epoch, flags) == (OBS_MAGIC, channel_id, EPOCH, 0), path
        assert (source_ns, emit_ns, ingest_ns, kind, phase, size) == (
            log_ns, -1, -1, 1, 0, 8
        ), path
        assert log_ns == publish_ns and seq == mcap_seq == len(streams[sid]), path
        _, parent_id, period = TOPOLOGY[sid - 1]
        assert source_ns == seq * period * NS_PER_MS, path
        assert parent_count == bool(parent_id) and len(frame) == 64 + parent_count * 16, path
        if parent_count:
            pid, parent_epoch, parent_seq = struct.unpack_from("<IIQ", frame, 56)
            assert (pid, parent_epoch) == (parent_id, epoch), path
            parent_period = TOPOLOGY[pid - 1][2] * NS_PER_MS
            cutoff = max(0, source_ns - NS_PER_MS) if sid == 3 else source_ns
            assert parent_seq == cutoff // parent_period, path
            assert parent_seq < len(streams[pid]), (path, "unpublished parent")
        else:
            parent_seq = None
        value, = struct.unpack_from("<d", frame, len(frame) - 8)
        streams[sid].append((source_ns, value, parent_seq, frame))

    assert controls[7] == run and controls[8] == run["clocks"][0], path
    health = controls[9]
    assert health["finalized"] and not (health["unattributed_drops"] or health["rejected_frames"]), path
    for sid, (_, _, period) in enumerate(TOPOLOGY, 1):
        count = LAST_MS // period + 1
        entry = health["streams"][sid - 1]
        assert len(streams[sid]) == count and entry["stream_id"] == sid, path
        assert entry["produced_count"] == entry["consumed_count"] == entry["persisted_count"] == count, path
        assert not (entry["probe_dropped_count"] or entry["seq_gaps"]), path
    return streams


def check_truth():
    expected = json.loads((HERE / "expected_assertions.json").read_bytes())
    limiter_expected = expected["both_runs"]["hand_limiter"]
    replays = {}
    for label in ("baseline", "candidate"):
        run = json.loads((HERE / f"{label}_run.json").read_bytes())
        streams = read_samples(HERE / f"{label}.mcap", run)
        truth = expected[label]
        assert run["run_id"] == truth["run_id"], label
        rule, = run["cross_chain_rules"]
        assert (rule["name"], rule["min_margin_ns"]) == (expected["rule"], expected["min_margin_ns"]), label
        threshold = rule["first_threshold"]
        policy_ns = next(t for t, q, _, _ in streams[2] if q >= threshold)
        closure_ns = next(t for t, q, _, _ in streams[4] if q >= threshold)
        lift_ns = next(t for t, q, _, _ in streams[6] if q >= rule["second_threshold"])
        lead_ns = lift_ns - closure_ns
        assert (policy_ns, closure_ns, lift_ns, lead_ns) == (
            truth["policy_first_request_ns"], truth["hand_first_closed_ns"],
            truth["arm_first_lift_ns"], truth["observed_lead_ns"],
        ), label
        assert ("pass" if lead_ns >= rule["min_margin_ns"] else "fail") == truth["status"], label

        contract = run["streams"][2]["contract"]
        rate, = contract["r_max"]
        (lo, hi), = contract["bounds"]
        assert rate == limiter_expected["rate_max_rad_per_s"], label
        limiter, command = streams[3], streams[4]
        assert limiter[0][1] == command[0][1] == 0.0, label
        by_design_samples = 0
        for (prev_ns, prev_q, _, _), (cur_ns, q, parent_seq, _) in zip(limiter, limiter[1:]):
            requested = streams[2][parent_seq][1]
            max_step = rate * (cur_ns - prev_ns) / 1_000_000_000
            envelope = min(hi, max(lo, prev_q + min(max_step, max(-max_step, requested - prev_q))))
            assert lo <= q <= hi and abs(q - prev_q) <= max_step + 1e-12, label
            assert abs(q - envelope) <= 1e-12, (label, cur_ns)
            by_design_samples += abs(q - requested) > contract["tol"]
        assert by_design_samples >= limiter_expected["min_by_design_samples"], label
        assert [q for _, q, _, _ in limiter] == [q for _, q, _, _ in command], label
        run.pop("run_id")
        run["provenance"].pop("variant")
        replays[label] = (run, {sid: [frame for _, _, _, frame in streams[sid]] for sid in (1, 5, 6)})
        print(f"{label}: policy {policy_ns // NS_PER_MS} ms, closure {closure_ns // NS_PER_MS} ms, "
              f"lift {lift_ns // NS_PER_MS} ms, lead {lead_ns // NS_PER_MS:+} ms, "
              f"{by_design_samples} legal rate-limited samples")
    assert replays["baseline"] == replays["candidate"], "root/arm observations or fixed config differ"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true",
                        help="check reproducibility and decode the captures to verify fixture truth")
    args = parser.parse_args()
    for label, variant, policy_ms in (
        ("baseline", "v1_baseline", 30),
        ("candidate", "v2_candidate", 100),
    ):
        run = make_run(variant)
        outputs = {f"{label}_run.json": json_bytes(run) + b"\n",
                   f"{label}.mcap": capture(run, policy_ms)}
        for name, contents in outputs.items():
            path = HERE / name
            if args.check:
                if not path.is_file() or path.read_bytes() != contents:
                    parser.exit(1, f"{name}: fixture differs from generator output\n")
            else:
                path.write_bytes(contents)
    if args.check:
        check_truth()


if __name__ == "__main__":
    main()
