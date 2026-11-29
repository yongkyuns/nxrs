"""Small shared checks for NuttX shell qualification."""
from pathlib import Path
import re


def verify_identity(command):
    """Query the running shell; an optional startup greeting is not identity.

    The caller sends one fresh command and returns only its response through
    the next prompt. The command echo itself cannot satisfy the exact line.
    """
    response = command("uname")
    if response.replace("\r", "").splitlines().count("NuttX") != 1:
        raise ValueError("missing or duplicate NuttX uname response")
    return response


def verify_images(receipt, kernel_hash, merged_hash, config_hash):
    records = {}
    for line in receipt.splitlines():
        entry = re.fullmatch(r'([0-9a-f]{64})  (.+)', line)
        assert entry is not None, 'malformed binaries.sha256 entry'
        digest, path = entry.groups()
        assert records.get(path, digest) == digest, 'conflicting binary hashes'
        records[path] = digest
    kernels = [path for path in records if Path(path).parts[-2:] == ('nuttx', 'nuttx')]
    assert len(kernels) == 1, 'missing or ambiguous build kernel'
    recorded_kernel = kernels[0]
    assert records[recorded_kernel] == kernel_hash, 'kernel differs from build receipt'
    # Preserve the recorded sibling relationship when a frozen build is moved.
    recorded_merged = str(Path(recorded_kernel).with_name('nuttx.merged.bin'))
    assert records.get(recorded_merged) == merged_hash, 'merged image differs from build receipt'
    recorded_config = str(Path(recorded_kernel).parent.parent / 'resolved.config')
    assert records.get(recorded_config) == config_hash, 'configuration differs from build receipt'
