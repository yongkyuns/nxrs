# Voice wearable

The same portable owner supports push-to-talk, voice memos and extended
recording for pendant and ring profiles. It opens a microphone only after an
explicit user action, an initial released button level, permitted power and
enough preserved storage to reserve an audio record and a terminal record.
The device composition must display Acquiring feedback before opening the
source. A feedback/input failure cancels capture. Hold/release controls
push-to-talk; explicit memo/extended actions start and stop local recordings.

The portable `runtime::run_devices` entry accepts the selected button and
microphone, the opened LED, provisioned History, and an authenticated peer
operation. It runs the same owner loop as the host fixture. There is one
shared eight-event inbox, with up to 160 ms of PCM capacity (5 KiB of sample
storage) allocated during setup. Input overload disarms capture. Audio
overload ends the ordered session at its first rejected block. Control,
peer readiness and source blocks share this wait point. Startup and missing
source progress have 500 ms and 200 ms deadlines; peer progress combines its
transport and reply deadlines with this wait. The microphone and button
sessions are joined before releasing their callback endpoints, and previously
admitted microphone blocks are drained before sealing a completed clip. LED 0
shows that the microphone is acquiring or recording, through source retirement.
A failure to light it precludes opening the microphone. Ordinary rejected
start actions leave their typed error available to the owner.

The application owner receives ordered 20 ms PCM blocks from the bounded
task-context handoff. It uses the audio HAL's independent IMA codec and the
real recording service to stage up to 22 compressed blocks (3,608 bytes)
in caller-owned storage. A successful admission is only staged until the
history confirms the batch commit. Storage writes run outside the acquisition
callback. A separate terminal event records the stop reason, committed sample
count and first unavailable sample if known. Preserve retention stops capture
before consuming the terminal reservation. Cancel discards uncommitted staging;
previous durable records stay retained. Source and storage faults are distinct;
an uncertain storage mutation retains its attempted cursor instead of
claiming that the batch committed.

Audio records use format 1/version 1, little-endian IMA blocks, and source
sample offsets. The terminal control record uses format 2/version 1 and a
separate stream (audio stream ID + 1). Its 17-byte payload is committed sample
count (u64 LE), first unavailable sample (u64 LE, all ones if unknown/absent),
and stop reason (u8). It represents one control event, not PCM. Audio stream
ID equals twice the first record cursor's ID in the provisioned history.

Only push-to-talk may admit live command audio, and only to the currently
authenticated generation. The product adapter checks that lifetime on every
offer and uses the connectivity transport's distinct control/live admission.
The first rejected or stale frame ends live delivery; the local clip continues.
An accepted finish requires a durable terminal record and normal capture
completion. The peer must discard incomplete commands. A reply is accepted
only for the same connection generation and capture session before the
five-second timeout. Offline, replacement, pressure and timeout produce a
local pending result. There is no automatic upload or command retry.

```sh
cargo test --locked -p nxrs-voice-wearable
```

Host scenarios drive the real product owner with scripted local actions,
an independent assistant peer, a deterministic NOR partition, and actual
IMA and History implementations. They check exact compressed bytes and
record metadata, initial held-button rejection, duplicate input, release,
source failure, cancel, low battery, full storage, reply timeout and stale
peer rejection. The owner-loop scenario also checks that feedback is shown
before opening capture, an in-flight tail is committed after joining, the
matching peer reply is accepted and the button worker joins on startup failure.
The host-first entry receives real HAL interfaces and caller-owned transport
and History. A Nordic product profile, PDM provider, authenticated transport
adapter, input/LED behavior on physical hardware, queue priority and contention,
stack high-water, allocation footprint and deadline measurements remain to be
qualified. The eight-event inbox has no per-message allocation and shares the
existing messaging implementation; its target wait/lock cost is unmeasured.
