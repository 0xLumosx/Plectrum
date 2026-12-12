#!/usr/bin/env python3
"""Generate three native MCAP teleop episodes using only the standard library."""

import argparse
import json
from pathlib import Path
import struct


HERE = Path(__file__).resolve().parent
MAGIC = b"\x89MCAP0\r\n"
EPOCH = 1
LAST_MS = 179
NS_PER_MS = 1_000_000
STEP_MS = 40
TARGET_PERIOD_MS = 20
VARIANTS = ("clean_episode", "clipped_dirty_label_episode", "fault_overspeed_episode")
TOPOLOGY = (
    ("target", 0, TARGET_PERIOD_MS),
    ("safety_limiter", 1, 1),
    ("command", 2, 1),
)
CLOCK = {
    "clock_domain_id": 0,
    "clock_domain": "fixture_monotonic",
    "ref_domain": "fixture_monotonic",
    "offset_ns": 0,
    "uncertainty_ns": 0,
    "t_sample_ns": 0,
}


def run_config(variant):
    streams = [
        {
            "stream_id": sid,
            "name": name,
            "role": "stage",
            "payload_kind": "scalar_f64",
            "unit": "rad",
            "frame": "gripper_base",
            "clock_domain_id": CLOCK["clock_domain_id"],
            "clock_domain": CLOCK["clock_domain"],
            "upstream": [parent] if parent else [],
        }
        for sid, (name, parent, _) in enumerate(TOPOLOGY, 1)
    ]
    streams[1].update(joint_names=["gripper_joint"], contract={"tol": 0.0001})
    return {
        "run_id": variant,
        "trial_id": "vla_gripper_01",
        "task": "tracking",
        "streams": streams,
        "clocks": [CLOCK],
        "sample_period_ms": TARGET_PERIOD_MS,
        "criteria": {"tracking_max": 0.01},
        "provenance": {"source_id": "synthetic_vla_teleop", "variant": variant},
        "urdf_xml": (HERE / "vla_arm_gripper.urdf").read_text(encoding="utf-8"),
        "use_urdf_limits": True,
    }


def prefixed(data):
    return struct.pack("<I", len(data)) + data


def string(value):
    return prefixed(value.encode())


def record(opcode, data):
    return struct.pack("<BQ", opcode, len(data)) + data


def schema(sid, name, encoding, definition=b""):
    return record(0x03, struct.pack("<H", sid) + string(name)
                  + string(encoding) + prefixed(definition))


def channel(cid, sid, topic, encoding, metadata):
    fields = b"".join(string(key) + string(value) for key, value in metadata.items())
    return record(0x04, struct.pack("<HH", cid, sid) + string(topic)
                  + string(encoding) + prefixed(fields))


def message(cid, seq, ms, data):
    ns = ms * NS_PER_MS
    return record(0x05, struct.pack("<HIQQ", cid, seq, ns, ns) + data)


def observation(sid, seq, ms, value, parent, parent_seq):
    parents = struct.pack("<IIQ", parent, EPOCH, parent_seq) if parent else b""
    header = struct.pack(
        "<IIIHHQqqqHHI", 0x504F4201, sid, EPOCH, 0, bool(parent),
        seq, ms * NS_PER_MS, -1, -1, 1, 0, 8,
    )
    return message(sid, seq, ms, header + parents + struct.pack("<d", value))


def capture_health():
    streams = []
    for sid, (name, _, period) in enumerate(TOPOLOGY, 1):
        count = LAST_MS // period + 1
        streams.append({
            "stream_id": sid,
            "name": name,
            "epoch": EPOCH,
            "produced_first_seq": 0,
            "produced_last_seq": count - 1,
            "produced_count": count,
            "probe_dropped_count": 0,
            "consumed_count": count,
            "persisted_count": count,
            "seq_gaps": [],
        })
    return {
        "schema": "plectrum.capture_health.v1",
        "session_epoch": EPOCH,
        "finalized": True,
        "unattributed_drops": 0,
        "rejected_frames": 0,
        "streams": streams,
    }


def positions(variant, ms):
    if variant == "clean_episode":
        # Each 50 Hz update fits within one limiter tick's 0.002 rad budget.
        target = (ms // TARGET_PERIOD_MS) / 1000
        return target, target
    if ms < STEP_MS:
        return 0.0, 0.0
    target = 0.16
    if variant == "fault_overspeed_episode":
        return target, target
    return target, min(80, ms - STEP_MS + 1) / 500


def capture(variant):
    run = run_config(variant)
    data = bytearray(MAGIC)
    data += record(0x01, string("") + string("plectrum-vla-fixture"))
    data += schema(1, "plectrum.observation.v1", "plectrum.binary.v1")
    for stream in run["streams"]:
        metadata = {f"plectrum.{key}": str(value) for key, value in stream.items()
                    if key not in ("upstream", "joint_names", "contract")}
        data += channel(stream["stream_id"], 1, f"/plectrum/stream/{stream['name']}",
                        "plectrum.obs.v1", metadata)

    def control(cid, name, ms, value):
        sid = cid - len(TOPOLOGY) + 1
        return (schema(sid, f"plectrum.{name}.v1", "jsonschema", b'{"type":"object"}')
                + channel(cid, sid, f"/plectrum/{name}", "json", {})
                + message(cid, 0, ms, json.dumps(value, allow_nan=False).encode()))

    first_control = len(TOPOLOGY) + 1
    data += control(first_control, "run_config", 0, run)
    data += control(first_control + 1, "clock_sync", 0, CLOCK)
    for ms in range(LAST_MS + 1):
        target, limited = positions(variant, ms)
        if ms % TARGET_PERIOD_MS == 0:
            data += observation(1, ms // TARGET_PERIOD_MS, ms, target, 0, 0)
        data += observation(2, ms, ms, limited, 1, ms // TARGET_PERIOD_MS)
        data += observation(3, ms, ms, limited, 2, ms)
    data += control(first_control + 2, "capture_health", LAST_MS, capture_health())
    # The native reader supports linear MCAP files with no summary and a zero CRC.
    data += record(0x0F, struct.pack("<I", 0))
    data += record(0x02, struct.pack("<QQI", 0, 0, 0))
    data += MAGIC
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true",
                        help="check the existing files without rewriting them")
    args = parser.parse_args()
    for variant in VARIANTS:
        path = HERE / f"{variant}.mcap"
        contents = capture(variant)
        if args.check:
            if not path.is_file() or path.read_bytes() != contents:
                parser.exit(1, f"{path.name}: fixture differs from generator output\n")
            print(f"{path.name}: reproducible")
        else:
            path.write_bytes(contents)


if __name__ == "__main__":
    main()
