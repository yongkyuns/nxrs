"""Executed by GDB, not host Python. Inspect only; never repair target state."""
import json
import os
from pathlib import Path
import re
import shlex
import sys
import gdb

S = json.loads(Path(os.environ["NXRS_GDB_SETTINGS"]).read_text())
OUT = Path(S["output"])
RESULT = {"phases": [], "frames": [], "mode": S["mode"], "gdb": gdb.VERSION}


def save():
    (OUT / "probe.json").write_text(json.dumps(RESULT, indent=2) + "\n")


def command(cmd):
    print("GDB> " + cmd, flush=True)
    value = gdb.execute(cmd, to_string=True)
    print(value, flush=True)
    return value


def inventory():
    table = gdb.parse_and_eval("g_pidhash")
    state = int(gdb.parse_and_eval("TSTATE_WAIT_SEM"))
    rows = []
    for slot in range(int(gdb.parse_and_eval("g_npidhash"))):
        tcb = table[slot]
        if not int(tcb):
            continue
        row = dict(slot=slot, tid=int(tcb["pid"]), name=tcb["name"].string(),
                   state=int(tcb["task_state"]), context=int(tcb["xcp"]["regs"]))
        if row["state"] == state:
            sem = tcb["waitobj"].cast(gdb.lookup_type("sem_t").pointer()).dereference()
            if int(sem["flags"]) & 4:
                row["owner"] = int(sem["val"]["mholder"]) & 0x7fffffff
        rows.append(row)
    return rows


def snapshot():
    frame = gdb.newest_frame()
    values = {}
    for reg in frame.architecture().registers():
        try:
            value = frame.read_register(reg.name)
            item = {"text": str(value)}
            try:
                item["bytes"] = bytes(value.bytes).hex()
            except (AttributeError, gdb.error):
                pass
            values[reg.name] = item
        except gdb.error as error:
            values[reg.name] = {"error": str(error)}
    packet = gdb.execute("maintenance packet g", to_string=True)
    match = re.search(r'^received: "([0-9a-fA-Fx]+)"$', packet, re.MULTILINE)
    assert match and len(match[1]) % 2 == 0, packet
    offsets = gdb.parse_and_eval("g_reg_offs")
    lo, hi = offsets.type.range()
    size = max(int(offsets[i]) for i in range(lo, hi + 1) if int(offsets[i]) != 65535) + 4
    contexts = {str(row["tid"]): dict(address=row["context"],
                data=bytes(gdb.selected_inferior().read_memory(row["context"], size)).hex())
                for row in inventory() if row["context"]}
    return dict(registers=values, packet=match[1].lower(), contexts=contexts,
                thread=gdb.selected_thread().global_num, frame=gdb.selected_frame().level())


def phase(cmd, deliberate=False, macro_optional=False):
    before = snapshot()
    output, error = "", None
    try:
        output = command(cmd)
    except gdb.error as exc:
        error = str(exc)
    after = snapshot()
    RESULT["phases"].append(dict(command=cmd, output=output, error=error,
                                 before=before, after=after))
    save()
    assert before == after, "inspection changed live registers, saved context, or selection: " + cmd
    if deliberate:
        assert error and "NXRS deliberate inspection failure" in error, error
    elif macro_optional and error:
        assert "-g3" in error and "info nxthreads" in error, error
    else:
        assert error is None, error
    return output


class Inspect(gdb.Command):
    def __init__(self):
        super().__init__("nxrs-inspect", gdb.COMMAND_USER)

    def invoke(self, arg, from_tty):
        frames = []
        frame = gdb.newest_frame()
        while frame and len(frames) < 80:
            sal = frame.find_sal()
            frames.append(dict(function=frame.name(), pc=hex(frame.pc()),
                               file=sal.symtab.fullname() if sal.symtab else None,
                               line=sal.line))
            frame = frame.older()
        RESULT["frames"].append(dict(label=arg, frames=frames))
        save()


class Fail(gdb.Command):
    def __init__(self):
        super().__init__("nxrs-injected-error", gdb.COMMAND_USER)

    def invoke(self, arg, from_tty):
        raise gdb.GdbError("NXRS deliberate inspection failure")


def main():
    for cmd in ("set pagination off", "set confirm off", "set non-stop off", "set language c"):
        command(cmd)
    command("target remote | exec " + shlex.join(S["qemu"]))
    min(gdb.selected_inferior().threads(), key=lambda t: t.global_num).switch()
    bp = gdb.Breakpoint("dl_checkpoint", type=gdb.BP_HARDWARE_BREAKPOINT)
    (OUT / "ready").touch()
    command("continue")
    tasks = inventory()
    RESULT["tasks"] = tasks
    save()
    names = ("dl_a", "dl_b") if S["mode"] == "deadlock" else ("dl_control",)
    workers = [next(row for row in tasks if row["name"] == name) for name in names]
    main_task = next(row for row in tasks if row["name"] == "dl_probe")
    if len(workers) == 2:
        expected = [workers[1]["tid"], workers[0]["tid"]]
    else:
        expected = [main_task["tid"]]
    assert [row.get("owner") for row in workers] == expected, workers

    sys.path.insert(0, S["helper"])
    command("source " + str(Path(S["helper"]) / "gdbinit.py"))
    from nxgdb import thread
    assert Path(thread.__file__).resolve() == (Path(S["helper"]) / "nxgdb/thread.py").resolve()
    Inspect()
    Fail()
    tc = "nxthread" if thread.is_thread_command_supported() else "thread"
    listing = phase("info nxthreads")
    for row, owner in zip(workers, expected):
        assert any(row["name"] in line and "Waiting,Mutex:" + str(owner) in line
                   for line in listing.splitlines()), listing
    phase("ps", macro_optional=True)
    cycle = phase("deadlock")
    if len(workers) == 2:
        a, b = (r["tid"] for r in workers)
        assert f"{a}->{b}->{a}" in cycle or f"{b}->{a}->{b}" in cycle, cycle
    else:
        assert "No deadlock detected" in cycle, cycle

    source = Path(S["source"])
    markers = {"dl_a": ("dl_a_waits_b", "SITE_A"),
               "dl_b": ("dl_b_waits_a", "SITE_B"),
               "dl_control": ("dl_control_waits_a", "SITE_CONTROL")}
    for row in workers:
        phase(f'{tc} apply {row["slot"]} nxrs-inspect {row["name"]}')
        function, marker = markers[row["name"]]
        line = next(i for i, s in enumerate(source.read_text().splitlines(), 1)
                    if s.endswith("// " + marker))
        frames = RESULT["frames"][-1]["frames"]
        assert any(f["function"] and function in f["function"] and f["file"]
                   and f["file"].endswith("/src/main.rs") and f["line"] == line
                   for f in frames), frames
        assert any(f["function"] and "pthread_mutex_lock" in f["function"] for f in frames)
    phase(f"{tc} apply all bt")
    slot = workers[0]["slot"]
    phase(f"{tc} apply {slot} nxrs-injected-error", deliberate=True)
    phase(f"{tc} apply all nxrs-injected-error", deliberate=True)
    caller = gdb.newest_frame().older()
    assert caller is not None, "missing collector caller frame"
    caller.select()
    phase(f"{tc} apply {slot} nxrs-injected-error", deliberate=True)
    gdb.newest_frame().select()
    if len(workers) == 2:
        command("continue")
        again = inventory()
        assert all(any(r["tid"] == w["tid"] and r.get("owner") == owner for r in again)
                   for w, owner in zip(workers, expected))
        bp.delete()
    else:
        bp.delete()
        gdb.Breakpoint("nsh_parse", type=gdb.BP_HARDWARE_BREAKPOINT, temporary=True)
        command("continue")
        gdb.Breakpoint("nsh_prompt", type=gdb.BP_HARDWARE_BREAKPOINT, temporary=True)
        command("continue")
    RESULT["passed"] = True
    save()
    try:
        command("kill")
    except gdb.error as exc:
        # The emulator can close its pipe when acknowledging final kill.
        RESULT["teardown"] = str(exc)
        save()


main()
