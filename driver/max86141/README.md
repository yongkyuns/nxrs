# MAX86141 optical input

This mode-0 SPI chip driver (maximum 4 MHz, chip select held across each
transaction) selects one LED exposure on photodiode channel 1 at
nominal 25 or 50 Hz. It enables the on-chip sample counter, low-power
between-sample mode and a four-word FIFO watermark. The caller explicitly
selects LED current within the 31 mA range, ADC range, photodiode capacitance
and LED. Real optical geometry and permitted LED current belong to the board
qualification. This is raw optical acquisition with no heart-rate or SpO₂
claim.

The owner verifies and resets the exact chip, waits for a bounded reset deadline,
configures while in shutdown and starts acquisition after reading back the
rate. It drains FIFO words in one CS-framed SPI burst into its own reusable
scratch buffer. Optical words and sample-counter words are typed; an unknown
or invalid tag, ambiguous full FIFO, reported overflow, signal/supply fault, or partial
SPI transaction invalidates further capture until retirement/reinitialization.
A wake is a hint; an empty FIFO returns an empty batch. Only known remaining
words justify immediate additional draining. The overflow count clears on a completed FIFO-word read. Preemption between
checking it and draining can hide additional loss, so the HAL must qualify
drain headroom and verify sample-counter continuity before publishing ordered
measurements. The HAL also owns the IRQ, counter-to-device-clock conversion,
timestamp confidence, and joined shutdown.
The chip driver owns no worker, timer or heap storage.

At 1 MHz SPI, the four scalar status/count reads and a four- or five-word
FIFO burst require 208–232 wire clocks (about 0.21–0.23 ms), before controller,
chip-select and scheduling overhead. At 50 samples/s this takes roughly 0.3%
of available wire time for the reference batching. Actual wake, CPU cycles,
FIFO headroom and photodiode timing remain to be measured. The caller can use
smaller bounded buffers to match its SPI controller's maximum transfer size.

Run `cargo test -p nxrs-max86141`. Register-model tests verify the SPI command
bytes, reset/readback, partial burst progress, sample words and counters, stop,
wrong chip, overrun and optical/bus faults. The setting and wire references are
in the [MAX86140/MAX86141 datasheet](https://www.analog.com/media/en/technical-documentation/data-sheets/MAX86140-MAX86141.pdf)
(Table 2–6, SPI timing, System/PPG/FIFO registers, Part ID). No hardware/profile
binding is admitted until the actual optical and GPIO resources are defined.
