"""Run an already-built NuttX image on a declared Renode platform."""
from pathlib import Path
import shutil
import subprocess


def monitor_path(path):
    return "@" + path.resolve().as_posix().replace(" ", "\\ ")


def sample_to_file(path, expression):
    """Renode Python code that records one value outside the mixed monitor log."""
    path.unlink(missing_ok=True)
    encoded = str(path.resolve()).encode().hex()
    return (f"import binascii; f=open(binascii.unhexlify('{encoded}').decode('utf-8'), 'a'); "
            f"f.write(str({expression}) + chr(10)); f.close()")


def wfi_trace(path):
    sample = sample_to_file(path, "'%s %s' % (isInWfi, machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds)")
    return f'sysbus.cpu AddHookAtWfiStateChange "{sample}"'


def read_wfi(path):
    transitions = []
    for line in path.read_text().splitlines():
        state, ms = line.split()
        assert state in ("True", "False"), line
        transitions.append((state == "True", float(ms)))
    return transitions


def shell(command):
    """Drive the actual serial console, allowing the UART IRQ to run per byte."""
    for byte in (command + "\n").encode("ascii"):
        yield f"sysbus.uart0 WriteChar {byte}"
        yield 'emulation RunFor "0.02"'


def invocation(renode, image, platform, out, commands, models=(), advance=True):
    out.mkdir(parents=True)
    uart = out / "uart.log"
    script = out / "run.resc"
    lines = [
        *[f"include {monitor_path(model)}" for model in models],
        'mach create "nxrs"',
        f"machine LoadPlatformDescription {monitor_path(platform)}",
        f"sysbus LoadELF {monitor_path(image)}",
        f"sysbus.uart0 CreateFileBackend {monitor_path(uart)}",
        f"emulation SetAdvanceImmediately {str(advance).lower()}",
        *commands,
    ]
    script.write_text("\n".join(lines) + "\n")
    executable = shutil.which(str(renode))
    if executable is None:
        raise FileNotFoundError(f"Renode executable not found: {renode}")
    return [
        str(Path(executable).resolve()), "--console", "--disable-gui",
        "--plain", "--hide-analyzers", "--config", str(out / "config"),
        "--execute", f"include {monitor_path(script)}",
    ]


def run(renode, image, platform, out, commands, timeout=60, models=()):
    args = invocation(renode, image, platform, out, [*commands, "quit"], models)
    uart = out / "uart.log"
    log = out / "renode.log"
    with log.open("wb") as output:
        subprocess.run(args, stdin=subprocess.DEVNULL, stdout=output,
                       stderr=subprocess.STDOUT, check=True, timeout=timeout)
    monitor = log.read_text(errors="replace")
    if ("There was an error executing command" in monitor
            or "Could not tokenize here" in monitor or not uart.is_file()):
        raise RuntimeError(monitor[-6000:])
    return uart.read_text(errors="replace"), monitor
