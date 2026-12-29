"""Shared voice capture input and independent verification of committed recordings."""

import struct
import zlib

ERASE = 4096
PROGRAM = 256
SLOTS = 16
SAMPLES = 320
BLOCK = 164

def sample_pcm():
    """Distinct 20 ms PCM blocks with exact, independently checkable IMA output."""
    return b"".join(struct.pack("<h", 100 + index) * SAMPLES for index in range(250))


def verify_records(path, clip_count=3, warmup_blocks=0):
    raw = path.read_bytes()
    assert len(raw) == SLOTS * ERASE, len(raw)
    expected_id = 1
    clips = []
    current_samples = 0
    batch_times = []
    for offset in range(0, len(raw), ERASE):
        sector = raw[offset:offset + ERASE]
        if sector == bytes([255]) * ERASE:
            continue
        header = sector[:68]
        footer = sector[-PROGRAM:][:36]
        assert header[:8] == b"NXRSREC1" and footer[:8] == b"NXRCMIT1"
        history_id, record_id, stream, first, timestamp, count, gap, length, fmt, version = (
            struct.unpack("<QQQQQIIIHH", header[8:64])
        )
        assert (history_id, record_id, gap, version) == (99, expected_id, 0, 1)
        assert timestamp > 0
        assert footer[8:24] == header[8:24]
        assert struct.unpack("<I", header[64:68])[0] == zlib.crc32(header[:64])
        payload = sector[68:68 + length]
        assert footer[24:28] == header[64:68]
        assert struct.unpack("<I", footer[28:32])[0] == zlib.crc32(payload)
        assert struct.unpack("<I", footer[32:36])[0] == zlib.crc32(footer[:32])
        if fmt == 1:
            assert count and count % SAMPLES == 0 and first == current_samples
            assert length == count // SAMPLES * BLOCK
            if current_samples == 0:
                assert stream == record_id * 2
                clip = stream
            else:
                assert stream == clip and timestamp > batch_times[-1][1]
            for index in range(count // SAMPLES):
                source_block = warmup_blocks + current_samples // SAMPLES + index
                block = payload[index * BLOCK:(index + 1) * BLOCK]
                assert block == struct.pack("<hBB", 100 + source_block, 0, 0) + bytes(160), (
                    record_id, source_block, block[:4]
                )
            batch_times.append((first, timestamp))
            current_samples += count
        else:
            assert fmt == 2 and count == 1 and length == 17 and stream == clip + 1 and first == 0
            committed, missing, reason = struct.unpack("<QQB", payload)
            assert reason == 1 and committed == current_samples and committed >= SAMPLES
            assert missing == 2**64 - 1
            clips.append((clip, committed))
            if clip_count == 3 and len(clips) == 3:
                assert len(batch_times) >= 6 and committed >= 140 * SAMPLES, (batch_times, committed)
                intervals = []
                for (first, start), (last, end) in zip(batch_times, batch_times[1:]):
                    assert last > first and end > start, batch_times
                    intervals.append((end - start) * SAMPLES / (last - first))
                first_sample, first_time = batch_times[0]
                last_sample, last_time = batch_times[-1]
                observed_hz = (last_sample - first_sample) / SAMPLES * 1_000_000 / (last_time - first_time)
                print(f"voice-lab extended cadence: {observed_hz:.3f} blocks/s across "
                      f"{len(batch_times)} durable batch starts, mean block intervals "
                      f"{min(intervals):.1f}–{max(intervals):.1f} us")
                assert 47 <= observed_hz <= 53, observed_hz
            current_samples = 0
            batch_times.clear()
        expected_id += 1
    assert len(clips) == clip_count and current_samples == 0, clips
    print(f"voice-lab: verified {len(clips)} committed clips, exact PCM block bytes: {clips}")
    return clips
