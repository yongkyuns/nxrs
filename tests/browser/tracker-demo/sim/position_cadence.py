"""Check the latest-position stream against its nominal 100 ms cadence."""
from statistics import median


def check_position_cadence(epochs, start_ms, end_ms):
    duration_s = (end_ms - start_ms) / 1000
    assert duration_s >= 14, f"position observation only {duration_s:.2f} s"
    assert len(epochs) >= 2, epochs
    assert all(start_ms <= wall <= end_ms for wall, _ in epochs), epochs
    assert all(b[0] >= a[0] and b[1] >= a[1] for a, b in zip(epochs, epochs[1:])), epochs
    rate = len(epochs) / duration_s
    assert 8 <= rate <= 11, f"position publication rate {rate:.2f} Hz"
    elapsed_ms = epochs[-1][0] - epochs[0][0]
    assert elapsed_ms > 0, epochs
    source_rate = (epochs[-1][1] - epochs[0][1]) / (elapsed_ms * 1000)
    assert 0.8 <= source_rate <= 1.2, f"position source clock rate {source_rate:.2f}x"

    # Transport slots sample the latest estimate. Independent source and
    # transport clocks can repeat an epoch or coalesce an intervening one.
    # Require sustained advancement and the nominal source cadence separately.
    distinct = [point for i, point in enumerate(epochs)
                if i == 0 or point[1] != epochs[i - 1][1]]
    distinct_rate = len(distinct) / duration_s
    assert distinct_rate >= 7, f"distinct position rate {distinct_rate:.2f} Hz"
    source_gaps_us = [b[1] - a[1] for a, b in zip(distinct, distinct[1:])]
    assert median(source_gaps_us) <= 150_000, f"median source interval {median(source_gaps_us)} us"
    assert max(source_gaps_us) <= 400_000, f"largest source interval {max(source_gaps_us)} us"
    wall_times = [start_ms, *(point[0] for point in distinct), end_ms]
    max_wall_gap = max(b - a for a, b in zip(wall_times, wall_times[1:]))
    assert max_wall_gap <= 400, f"largest distinct wall interval {max_wall_gap:.1f} ms"
    return rate, distinct_rate
