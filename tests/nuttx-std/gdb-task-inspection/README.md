# Real GDB/QEMU task inspection

This qualification builds a separate Rust executable using ordinary std mutexes
and threads. Its C fixture only checks native task state and exposes a debugger
checkpoint. There is no new product worker or target-side backtrace mechanism.

Run the NuttX GDB task inspection workflow on the desired source revision.
Both architectures must pass both the real two-lock deadlock and healthy
contention scenarios. The source-line markers are the independent application
oracle; the actual TCB wait objects and mutex owner encoding are the native
oracle. Each debugger inspection compares the full received register packet,
readable register values, saved task context bytes and selected thread/frame.
No register repair is permitted in the harness. Deliberate command failures
must leave the observed state unchanged. Healthy contention must resume to the
expected join result and shell status; the deadlock collector must continue
while the same owner cycle remains.

The ARM profile already enables native backtraces; the ESP fixture does not
request them. GDB is the stack walker under test, not a target backtrace
collector. The firmware, effective configuration, patch ledger, helpers,
source, version records, debugger and console logs are retained by CI.
Physical debug probes, SMP and corrupted stacks are not qualified here.
