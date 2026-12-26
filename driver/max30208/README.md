# MAX30208 temperature sensor

The portable chip driver starts one software-triggered conversion, then reads
one signed 16-bit FIFO word in degrees Celsius when the acquisition owner
receives a GPIO0 data-ready notification or reaches a bounded deadline. An
empty FIFO returns `None`; unexpected queued samples or overflow invalidate
the conversion. Failed writes and reads invalidate the old acquisition so
another conversion cannot be admitted until the device has been initialized
and its previous FIFO flushed. Retirement disables the IRQ and waits for an
in-flight conversion to finish before flushing, through a caller-controlled
bounded timer when `Busy` is returned. The driver owns no worker, timer, heap
storage or device timestamp policy.

A sensor using GPIO0 for its active-low interrupt can respond at a different
I²C address after configuration. Reserve both the initial strap-selected
address (`0x50`–`0x53`) and the even address with bit zero cleared for this same
physical device. The driver verifies part ID before configuring or retiring
the sensor and probes only the reserved pair after an uncertain transaction.
GPIO1 keeps its pulldown input mode and board-selected level for the remaining
address bit. The reference profile admits only the even address `0x50`, which remains
stable across GPIO0 configuration. The [temperature HAL](../../hal/temperature/README.md)
uses a bounded conversion deadline for unwired GPIO readiness.

A steady-state conversion uses one three-byte I²C write (including its
address byte), one five-byte overflow/count read and one five-byte FIFO read.
At 400 kHz those 117 wire clocks take at least 293 µs, before bus turnaround,
controller and scheduling overhead. The device's typical conversion takes
15 ms; the acquisition owner waits on readiness or a bounded deadline rather
than spending that interval on the CPU. See the [manufacturer datasheet,
Rev. 1](https://www.analog.com/media/en/technical-documentation/data-sheets/MAX30208.pdf)
for GPIO/address, FIFO and timing details (pages 8, 10, 15–17, 23–26).

Run `cargo test -p nxrs-max30208`. Register-model tests cover signed
conversion, initial state, no data yet, one outstanding conversion, FIFO loss,
uncertain writes/reads, retirement and address transition recovery. Actual IRQ,
thermal response, device timing and skin mounting remain qualification work.
