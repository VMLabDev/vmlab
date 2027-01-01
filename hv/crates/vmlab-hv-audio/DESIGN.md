# Host audio backends

## Stream ownership and scheduling

Each playback or capture endpoint owns a worker thread and a lock-free
`SpscRing`. The device writes playback periods or reads capture periods without
calling the sound server, allocating memory, or taking a lock. Missing PCM becomes
zero-filled silence. Ring overflow retires whole oldest periods. The ring uses
atomic payload bytes, period-end metadata, and a post-copy compare-and-swap so
an overwrite cannot publish torn PCM to the consumer.

`PlaybackSink::write_period_with` lets a device fill the space in the ring
itself, so PCM goes from guest memory into the ring with one copy (the USB
sound device). The PipeWire backend writes in place until its ring drops a
period for the first time. From then on, and in the other backends, the period
goes through a buffer.

Each direction creates its connection, mainloop, and stream on its worker.
Capture starts only through `open_capture`; creating a host never opens a
microphone. The device caller enforces the machine's microphone opt-in.

PipeWire playback initially retains PCM until 512 frames are buffered. This
preserves a 256-frame reserve when the default host callback consumes its
first quantum. Without prefill, startup phase can leave too little PCM to cover
timer jitter later in the stream. Prefill waits for at most two callbacks after
the first PCM arrives, so a short one-shot sound still drains. Priming supplies
silence without consuming or discarding PCM and appears as `priming=true` in
pull diagnostics. Playback never primes again after starting.

PipeWire process callbacks run on the owning mainloop thread, except those of a
stream that follows its source (`HostAudio::open_following`, the USB sound
device). That stream has `RT_PROCESS`: its callback runs on PipeWire's data
loop, inside the cycle that plays the buffer. Its state belongs to that callback
alone, what the mainloop thread shares with it is atomic, and the stream is
disconnected before that state is dropped. Every other stream has no
`RT_PROCESS`: the local listener's Rust state and all stream access stay on one
thread, and PipeWire plays each buffer one cycle later. The loop waits up to 5 ms for events, but wakes immediately when
an event arrives. This does not guarantee real-time scheduling or the 20 ms
guest-to-speaker target. Measuring that target requires the A4 guest loopback
harness and a tuned host.

## Playback underruns and queue depth

HDA keeps at most the sink's queue limit of PCM ahead of the host callback
(`PlaybackSink::queue_limit_bytes`, two 256-frame periods when a sink has no
opinion). The PipeWire sink starts at 512 frames, 10.7 ms at 48 kHz. It holds
at least two host callbacks, so a host whose quantum is larger than 256 frames
gets a deeper queue and a matching prefill. After each confirmed underrun the
limit grows by 256 frames, up to 2048 frames (42.7 ms). The limit belongs to
the machine's `PipeWireHost` and outlives a stream, so a loaded host is learned
once and not again for every sound.

An underrun is a pull, after priming, that got less PCM than the host asked
for while the guest was playing. The last pull of a sound is short too, so a
short pull is held as pending and counts only when PCM arrives again within
250 ms. A late callback is one that came more than two quanta after the one
before while PCM flowed: then the callback thread was late, PipeWire had no
buffer for at least one cycle, and the queue did not run empty. The two
counters separate a late producer (the HDA timer service, or a vCPU holding
the device) from a late consumer.

Every 10 seconds, and when the stream ends, the worker writes one warning for
an interval that had either:

```text
PipeWire playback underrun: underruns=2 silence_frames=356 late_callbacks=1 longest_gap_ms=30.0 interval_s=10 queue_frames=768
```

A clean interval writes nothing. The counters do not see a break made in the
guest: a period the guest refilled too late leaves the device on time, with
stale PCM in it. On a host with more runnable threads than CPUs that is the
common break (card #447: 119 breaks in 60 s with 48 busy processes on 32 CPUs
and no underrun, none with 16).

A measurement on that card moved the callback to PipeWire's data thread
(`RT_PROCESS`) on a host where that thread has no real-time priority. It had
more silent quanta, not fewer (22 against 1 in 60 s). The flag stays absent.

PulseAudio uses a nonblocking mainloop iteration followed by a 1 ms worker
sleep. Playback writes are limited to the server's writable space. Capture
handles both data and holes, then discards the server fragment. Work per
iteration is bounded. Neither backend waits on the server in the device path.

`HostAudio::open_deep` is playback for a program that can wait, the viewer of a
machine on a server. With PulseAudio such a stream keeps 21 ms in the server at
first and twice as much each time that the server ran out of sound, up to
250 ms. The next stream of the process begins with that depth. A server that
takes much at once needs it: the sink of WSLg asks for about 50 ms, and a device
stream can never have more than 21 ms there. Such a stream writes only what its ring
has, and no silence in place of what is not there yet. Only what the server has
already played as silence is written as such, because the server drops it, and
what a stream needs to fill a new depth.

## The tap: a way out for what the guest plays

`TapHost` (`tap.rs`) wraps the host backend of the machine, whichever it is,
the null host included. Its playback sinks copy each period that the device
writes into the `Tap` and then hand it to the backend. Capture streams pass
through untouched, so the microphone cannot reach a taker. Volume, mute and the
lack of a sound server change nothing in what a taker hears.

The tap is a ring of 2048 records of at most 4096 bytes, more than one second
of what any guest here writes, with one writer and any
number of takers. Each `Taker` has its own place in it. The device side takes
no lock, allocates nothing and waits for nobody. It writes over the oldest
record, and a sequence number in each record tells a taker that a record was
overwritten or torn while it read it. Such a taker goes on in the middle of the
ring and counts what it lost. Without a taker the device copies nothing, and
the ring is allocated for the first one.

A record carries its stream number, the format and the CLOCK_MONOTONIC time at
which its first frame is played: the time of the write plus what the sink has
queued (`PlaybackSink::queued_bytes`). The graph latency behind the ring is not
in it. The time of a single record jitters by the scheduling of the device, so
a taker that needs an even clock takes the PCM of a stream as one run and uses
the times only to correct it. `src/record/sound.rs` of vmlab does that.

To take the sound in another process, open a connection of your own to the
machine's `display.sock` with only the `audio` capability and read `Sound`
messages (`vmlab-hv-display/PROTOCOL.md`, kind 19). The console recorder does
this (`SoundStream` in vmlab's `src/hvdisplay.rs`). A second taker, such as one
that sends the sound to another machine, opens another connection: takers do
not see each other, and a slow one costs only itself. Inside vmlab-hv,
`TapHost::tap().taker()` is the same thing without the socket. Nothing in the
devices, the machine description or the control protocol has to change for one.

## PipeWire 0.10.1 requirements

The dependency is pinned to `=0.10.1`, behind the `pipewire` Cargo feature.
Enable its `v0_3_50` dependency feature. That includes `v0_3_49`, which exposes
`Buffer::requested()`, and enables `Time::buffered()` and
`pw_stream_get_time_n`. Building needs the PipeWire and SPA development headers,
pkg-config, and libclang for bindgen. Runtime needs libpipewire and a reachable
session server. PulseAudio needs libpulse development files to build and
libpulse at runtime, behind the `pulse` feature.

The 0.10 ownership API uses `MainLoopRc`, `ContextRc`, `connect_rc`, and
`StreamBox`. `AudioInfoRaw` serializes an exact interleaved format into a SPA
EnumFormat pod. S16LE and F32LE support mono and stereo, with explicit channel
positions. Playback respects the requested frame count and the mapped buffer's
capacity. Capture respects the chunk offset and size. The per-machine properties
are `node.name`, `node.description`, and `node.latency = 256/48000`.

One raw API is needed. The safe `Buffer` wrapper cannot set `pw_buffer.size`.
`ProcessBuffer` therefore uses the re-exported `pipewire::sys` types and raw
dequeue and queue methods. Its drop guard returns the buffer exactly once.
SPA `Data` remains a transparent wrapper over the mapped data header. No direct
`pipewire-sys` dependency or additional Cargo dependency is needed.

The installed public header `pipewire/stream.h` defines `pw_time.queued` as the
sum of queued `pw_buffer.size` values. It recommends frames for audio. This
backend sets that size in frames and converts queued frames, resampler-buffered
frames, and graph delay to PCM bytes. Graph delay first converts from the timing
report's fractional rate to the negotiated sample rate. The device-side ring
occupancy is added to playback latency. Capture latency reports unread ring
bytes. PulseAudio converts its positive stream latency from microseconds to
PCM bytes and adds playback ring occupancy.

`PlaybackSink::queued_bytes()` reports only ring occupancy. HDA uses it to
limit DMA submission. HDA link position excludes at most the advertised
controller FIFO depth from that queue, independently of downstream graph
latency. IOC reports when DMA has fetched the descriptor. Graph latency can
remain nonzero with an empty ring, so using it to throttle submission would
stall playback.

After the worker exits, `queued_bytes()` returns zero. Tests pin the distinction
between ring occupancy and graph latency for both backends.

## Startup, failure, and teardown

Opening a stream waits for readiness outside the device's period path, with a
3-second deadline. PipeWire treats paused as ready because an unlinked node can
legitimately wait for a session manager. Playback smoke tests require actual
process callbacks, so readiness alone cannot pass them. PulseAudio waits for
both context and stream readiness and disables server autospawn.

Drop sets an atomic stop flag and joins the worker. PipeWire checks core errors,
stream errors, and loop errors. PulseAudio checks context and stream failures.
After a worker exits, playback writes discard PCM and playback latency is zero.
Capture can drain buffered PCM, then supplies silence. No worker reconnects
implicitly. Dropping all listeners, streams, cores, and contexts happens on their
owning worker threads. Global PipeWire deinitialization is omitted because other
machines or endpoints may still use the library.

## Verification

Run backend checks with `cargo check -p vmlab-hv-audio --all-features --all-targets`.
Run audio tests with `cargo test -p vmlab-hv-audio --all-features -- --nocapture`.
Real playback tests exercise both encodings and channel counts against the host
server. They print a named skip reason if the server socket is unavailable.
The PulseAudio test also opens capture streams and verifies worker joins.

The PipeWire disconnect test starts an isolated daemon under a `mktemp -d`
runtime directory. A subprocess opens a playback stream. The test kills only
that daemon, then asserts that the worker exits and endpoint drop joins promptly.
Subprocess environment overrides keep the running host session unchanged.
The test skips with a reason if the PipeWire executable is unavailable.

These tests prove the host-audio implementation below S1. They do not prove
guest PCM correctness, snapshot continuity, microphone opt-in wiring, or
guest-to-speaker latency. Those belong to A1 through A4 in the audio spec.
