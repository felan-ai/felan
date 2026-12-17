# Why one stream was slower with session threads

## Finding

On macOS the system call `kevent` with a zero timeout takes about 12 µs when no event is pending and under 0.2 µs when one is. The tokio scheduler makes that call once in 61 task polls while its tasks stay ready, which is 1,696 times in one reply of 20,000 deltas.

With one thread the call always finds an event. The client's socket is registered for reading and writing, it reports that it can be written each time the client takes a frame, and that report arrives on the queue of the thread that does the work. With session threads the socket stays registered with the main thread, so the report wakes the main thread, which has nothing to do, and the session thread's call finds nothing. 1,696 empty calls of 12 µs are the 21 to 27 ms that one burst stream lost at any number of threads above one.

The daemon's runtimes now look for events once in 509 polls (`EVENT_INTERVAL` in `crates/felan-daemon/src/supervisor/unix.rs`, ADR-052). One burst stream takes the same time with one thread and with four, and a daemon with one thread is faster than before.

## How it was found

The measurements below were made on 2026-12-17 on an Apple M5 Pro with macOS 26.6.2, with the release daemon of `490d67a6` unless a line says otherwise. Other work ran on the machine, at a load average of 4 to 6, so each comparison rotates its variants inside one run.

### The extra time is spread over the whole stream

A probe sent the burst prompt and recorded when each frame arrived. With one thread and with four, the first text frame arrived 23 to 31 ms after the prompt, and no two text frames were more than 1.9 ms apart. The stream from its first to its last frame took 152 ms with one thread and 180 ms with four, in every run. Both sent 1,696 text frames. So nothing waits once: each frame costs about 15 µs more.

The difference stayed when the fixture's provider ran in a process of its own (152, 156 and 152 ms against 181, 180 and 181), so it does not come from the measuring tool's event loop.

### The session thread does no more work

In Apple samples of the unchanged daemon the thread that runs the session was on the CPU in 145 of its samples with one thread and in 147 with four. Every other sample of it ended in `kevent`. A sample cannot tell a thread that waits in `kevent` from one that makes many short `kevent` calls.

### The scheduler's own counters

A scratch build with `--cfg tokio_unstable` wrote the counters of each runtime every 50 ms. Over the stream:

| Threads | Runtime | Task polls | Parks | Parks without work | I/O events |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | main | 103,474 | 21 | 9 | 1,720 |
| 4 | main | 7 | 1,706 | 1,699 | 1,696 |
| 4 | session thread | 103,473 | 16 | 4 | 26 |

The session thread polls the same tasks the same number of times and does not park more often. But 1,696 I/O events, one for each frame written, go to the main thread, which wakes for each of them and finds nothing to do. 103,473 polls are 1,696 times 61: the scheduler looks for events once in 61 polls, and a connection's queued frames are written at that look, because the writer gives way once (`Schedule::start` in `server/output.rs`) and tokio wakes a task that gave way only after it has looked.

### An empty look is slow on macOS

A C program made 200,000 calls of each kind on a queue with one registered socket:

| Call | Time |
| --- | ---: |
| `kevent`, zero timeout, nothing pending | 12,475 ns |
| `kevent`, zero timeout, one event pending, with the write and the read that make it | 587 ns |
| `kevent64`, zero timeout, nothing pending | 149 ns |
| `kevent64` with `KEVENT_FLAG_IMMEDIATE`, nothing pending | 132 ns |
| `poll` on the queue, zero timeout | 10,169 ns |

```c
int kq = kqueue(), sv[2];
socketpair(AF_UNIX, SOCK_STREAM, 0, sv);
struct kevent change, events[64];
EV_SET(&change, sv[0], EVFILT_READ, EV_ADD | EV_CLEAR, 0, 0, 0);
kevent(kq, &change, 1, NULL, 0, NULL);
struct timespec zero = {0, 0};
uint64_t start = mach_absolute_time();
for (int i = 0; i < 200000; i++) kevent(kq, NULL, 0, events, 64, &zero);
```

mio, which tokio uses, calls `kevent`. `kevent64` does not have the slow path. This is not reported to mio: the user decided on 2026-12-17 that the port sends no messages to other projects.

### The check from the other side

A scratch build registered the client's socket for reading only, so that it never reports that it can be written. The main thread no longer woke, and the daemon with one thread became as slow as the one with four (175 to 179 ms for the stream against 178 to 184). That confirms the cause. It is not the fix: it makes one thread slower, and with the longer interval it changed neither the time nor the CPU time of sixteen streams in three rounds.

## The interval

A scratch build took the interval from the environment. Five rounds on each host, each round with every interval and both thread counts, the order reversed in every second round. Median wall time in ms, then the daemon's CPU time in ms, then the count of text frames.

One burst stream:

| Host | Interval | One thread | Four threads |
| --- | ---: | --- | --- |
| first | 61 | 174.5 / 160 / 1,696 | 201.1 / 170 / 1,696 |
| first | 251 | 170.5 / 150 / 402 | 180.1 / 160 / 402 |
| first | 509 | 172.0 / 150 / 198 | 172.2 / 160 / 198 |
| first | 1,021 | 171.0 / 150 / 99 | 174.1 / 150 / 99 |
| packaged | 61 | 191.9 / 170 / 1,696 | 212.8 / 190 / 1,696 |
| packaged | 251 | 182.6 / 170 / 403 | 190.5 / 170 / 402 |
| packaged | 509 | 182.4 / 170 / 199 | 184.6 / 170 / 198 |
| packaged | 1,021 | 183.0 / 170 / 100 | 181.7 / 170 / 100 |

Sixteen streams at once:

| Host | Interval | One thread | Four threads |
| --- | ---: | --- | --- |
| first | 61 | 327.5 / 320 / 17,086 | 174.7 / 500 / 8,664 |
| first | 509 | 295.5 / 300 / 4,040 | 153.0 / 430 / 1,004 |
| first | 1,021 | 292.8 / 300 / 2,012 | 158.0 / 450 / 512 |
| packaged | 61 | 1,687 / 890 / 16,960 | 677 / 1,030 / 8,671 |
| packaged | 509 | 1,551 / 850 / 4,065 | 639 / 880 / 1,006 |
| packaged | 1,021 | 1,258 / 850 / 2,036 | 752 / 990 / 513 |

The sixteen streams on the packaged host vary by 30 percent between rounds at this load, so only their direction counts.

509 is the smallest of the tried values at which four threads are within 3 percent of one on both hosts. It is a prime, as tokio's 61 is, so that a task with a period of its own does not fall into step with it. An empty look then costs 12 µs in 509 polls, about 1.5 percent of the work at the 1.5 µs an average poll takes here.

## What the interval changes besides the time

- While a runtime's tasks stay ready, it notices new input on a socket and a timer that is due after at most 509 polls where it was 61. At 1.5 µs a poll that is under a millisecond. A runtime with nothing ready looks at once, as before.
- A connection's queued frames are written at each look, so a client gets the text of a saturated stream in fewer and larger frames: 198 for 20,000 deltas where it got 1,696. The original sent 3 frames for the same reply. No recorded case depends on where the text of a stream is cut.

## What is still open

- The CPU time of sixteen streams is 40 to 45 percent higher with four threads than with one on the first host (430 against 300 ms) and about equal on the packaged host. The wall time is half. Registering the socket for reading only did not lower it, so the wake-ups of the main thread are not the cause. Not examined further.
- The memory of a daemon with idle session threads: 57.3 to 57.7 MiB of resident memory after a client's hello with one thread and 57.5 to 57.8 MiB with four, in four daemons each. No measurement after sessions were opened and evicted.
- The sixteen streams on the packaged host with two and with eight threads, which were slower than the unchanged build in the measurement below (974 against 885 ms, 709 against 451 ms) while four threads were faster. That metric varied by 30 percent between rounds before, so it is read as noise until a second run says otherwise.

## The measurement with the tool, and the default

Taken on 2026-12-17 after the interval and the default of four threads were in (`1528103e`), with `run.mjs --rust <new> --rust-baseline <the build before the interval> --baseline-matrix`: the two builds and the original rotate at 1, 2, 4 and 8 threads on both hosts, ten measured samples each, at a load of 2.7 to 3.5. Medians in ms, CPU in seconds.

| Workload | Host | Before, 1 thread | Before, 4 threads | Now, 1 thread | Now, 4 threads |
| --- | --- | ---: | ---: | ---: | ---: |
| One burst stream | first | 174.6 | 203.6 | 163.6 | 169.7 |
| One burst stream | packaged | 189.0 | 216.9 | 176.5 | 184.1 |
| Sixteen streams, wall | first | 313 | 162 | 282 | 150 |
| Sixteen streams, wall | packaged | 1,647 | 911 | 1,399 | 620 |
| Sixteen streams, CPU | first | 0.30 | 0.43 | 0.27 | 0.39 |
| Sixteen streams, CPU | packaged | 1.01 | 1.09 | 0.96 | 0.97 |
| A paced stream of 500 ms | first | 472 | 452 | 460 | 460 |
| First text of a prompt | first | 11.0 | 11.4 | 10.5 | 11.6 |

- The cost of four threads for one saturated stream is 4 percent now (170 against 164 ms, 184 against 176) where it was 15 to 17 percent, and the default of today, four threads, is faster for that stream than the default of yesterday, one thread of the old build (170 against 175, 184 against 189).
- Sixteen streams at once take half the wall time with four threads (150 against 282 ms, 620 against 1,399), for 44 percent more CPU time on the first host and the same on the packaged host.
- A stream that is paced by its provider, a first prompt and the creation of a session do not change with the number of threads beyond the spread of the samples.
- The stress run, 20 rounds of 32 root sessions with their children, passes with one thread and with eight: no frame out of order, no panic.

That is what ADR-053 rests on.

## The tool

`migration/tools/perf-compare/run.mjs` has two new options. `--baseline-matrix` rotates the unchanged binary at every thread count beside the candidate, so the table compares each candidate with the unchanged build at the same count. `--profiles-only --profile-threads N` takes the burst and the sixteen-stream samples at a thread count without a timing comparison.
