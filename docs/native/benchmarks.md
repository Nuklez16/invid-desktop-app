# Development measurements

14 December 2026. Dell OptiPlex 7040, Intel i5-6500 (four cores), 8019908 KiB RAM, Debian 13.7 x64, kernel 6.12.107+deb13-amd64, Rust 1.100.1. This shared development machine does not qualify as modern gaming reference hardware.

## Existing engine

Desktop 0.7.0 at 8e298bdfcbd13c4a93a9a91e5f280e1e603fcc75, sibling server 0.5.4 source tree matching f9962aef69bcf24c93346f34144e59f3eaacbe71 and existing bin/invid-relay. Node 24.22.1. In src-tauri/engine run the following with only loopback up in a fresh network namespace.

    cargo test --locked --features testing --test e2e_rotation latency -- --ignored --nocapture

Synthetic input to playout with two clients and real encrypted local relay. The fixture emulates different timer behaviours. No Windows host, microphone, DAC, acoustic path or hardware mouth-to-ear timing was involved. The debug test build and fixture labels cannot be used as product performance comparisons.

| Clock simulation | Bursts heard | Median ms | p95 ms | Worst ms | Frames / elapsed ms | Final jitter target ms | Concealed |
|---|---|---|---|---|---|---|---|
| 15.625 ms, one block | 20/20 | 320.0 | 335.1 | 397.7 | 1000 / 10996 | 26 | 7 |
| 15.625 ms, catch-up | 20/20 | 38.8 | 39.5 | 39.7 | 1000 / 10998 | 27 | 7 |
| 5 ms tick | 20/20 | 46.8 | 47.3 | 47.3 | 1000 / 10996 | 26 | 7 |

The one-block simulation runs slower than the 10 ms audio cadence. Keep catch-up and scheduling behaviour in regression coverage. No audio profile acceptance decision follows from this single run.

## Linux IPC probe

From native with a private XDG_RUNTIME_DIR run cargo run --locked --release -p invid-core --example ipc. Two consecutive short-lived client processes attach to the same listener. Each performs 1,000 warm-up rounds then 10,000 serial round trips with one outstanding request. Timings use Instant around the complete JSON ping and reply including ID validation. Nearest rank in nanoseconds.

| Client | p50 | p95 | p99 | Maximum |
|---|---|---|---|---|
| First | 14318 | 17612 | 28820 | 322300 |
| Second | 14247 | 15100 | 28517 | 95242 |

Both p99 samples are below 1 ms for this small operation. The private socket directory and socket use modes 0700 and 0600. Both ends check the effective UID via kernel peer credentials. Frames are limited to 4096 bytes with a two-second read deadline. Use a dedicated blocking worker. Only ping and pong are defined. The temporary endpoint is cleaned up on normal listener drop. Crash cleanup, authenticated GUI reattachment, credentials and media are outside this probe.

No architecture decision yet. Compare equivalent single and split builds including total private memory, idle CPU, actual control traffic, voice continuity after GUI failure, sustained gaming load and Windows named pipes before adopting a persistent process.
