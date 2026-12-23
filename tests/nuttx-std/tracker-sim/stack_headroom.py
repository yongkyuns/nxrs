"""Check the existing NuttX stack-monitor transcript without peer dependencies."""
from collections import Counter
import re


STACK_TASKS = {
    'motion_tracker': 1, 'tracker-comms': 1, 'fusion-service': 1,
    'imu-acquire': 2, 'gnss-acquire': 1, 'cellular': 1, 'touch': 1,
}
STACK_WARNING_PERCENT = 20
STACK_MINIMUM_PERCENT = 15
STACK_ROW = re.compile(rb'(?m)^[ \t]*(\d+)[ \t]+(\d+)[ \t]+(\d+)[ \t]+([\w-]+)[ \t]*$')


def check_stack_headroom(console, required=STACK_TASKS, *, after_exit=False):
    peaks = {}
    incomplete = set()
    complete = False
    for snapshot in re.split(rb'(?m)^PID +SIZE +USED +THREAD NAME\n', console)[1:]:
        tasks = Counter()
        for pid, size, used, name in STACK_ROW.findall(snapshot):
            name = name.decode()
            assert name not in ('tracker-collector', 'tracker-relay-dial'), (
                f'unexpected extra TCP dial worker {name}')
            if name not in required:
                continue
            size, used = int(size), int(used)
            key = (pid, name)
            capacity, peak = peaks.get(key, (size, 0))
            assert size == capacity, f'{name}: stack size changed for TID {int(pid)}'
            assert key not in incomplete, f'{name}: sample after incomplete retirement row'
            # The native monitor initializes StackUsed to zero. A task can
            # retire between reading StackSize and StackUsed from procfs.
            # Accept that terminal partial row only after a confirmed exit
            # and a valid earlier observation of the same task and size.
            if after_exit and used == 0 and key in peaks:
                incomplete.add(key)
                continue
            assert 0 < used <= size, f'{name}: invalid stack sample {used}/{size} B'
            peaks[key] = size, max(peak, used)
            tasks[name] += 1
        complete |= tasks == required
    assert complete, 'stack monitor never observed all tracker tasks in one sample'

    rows = []
    for (pid, name), (size, used) in peaks.items():
        free = size - used
        result = f'{name} (TID {int(pid)}) has {free}/{size} B free ({free / size:.1%})'
        assert 100 * free >= STACK_MINIMUM_PERCENT * size, (
            f'{result}, below the {STACK_MINIMUM_PERCENT}% stack headroom floor')
        if 100 * free < STACK_WARNING_PERCENT * size:
            print(f'WARN: {result}, below the {STACK_WARNING_PERCENT}% stack headroom target', flush=True)
        else:
            print(f'PASS: {result}', flush=True)
        rows.append({'pid': int(pid), 'name': name, 'size': size, 'used': used, 'free': free})
    return rows
