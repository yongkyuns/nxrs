# Sources copied into the private NuttX SIM tree. The same device models are
# compiled by the instruction-emulation firmware fixtures.
cp "$fixture/entry.c" "$port/sim_wasm_probe.c"
cp "$root/tests/nuttx-std/tracker-sim/devices.c" "$port/sim_tracker_devices.c"
cp "$root/tests/nuttx-std/tracker-sim/h4_uart.h" "$port/h4_uart.h"
cp "$fixture/tracker_host.c" "$port/sim_tracker_host.c"
fixture_sources="sim_wasm_probe.c sim_tracker_devices.c"
fixture_host_sources="sim_tracker_host.c"
fixture_flags="-DTRACKER_DEMO_RECORDED"
