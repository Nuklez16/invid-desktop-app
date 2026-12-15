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

## Packaged desktop 0.7.0

The [upstream DEB](https://github.com/Nuklez16/invid-desktop-app/releases/tag/v0.7.0) matched GitHub's asset SHA-256 3824f06cfb402aeeeab76ac08c6ca84a6403c7fb486e9d0455b0aa77b20d069e. Extracted with dpkg-deb -x without running installation scripts. Test the real binary from an isolated network namespace. The launcher uses a temporary home under the unprivileged nobody account. Dependencies include Python Pillow, xdotool, Xvfb and D-Bus.

    unshare -n bash -c 'ip link set lo up && runuser -u nobody -- env -i PATH=/usr/bin:/bin bash benchmarks/desktop.sh native/target/legacy/usr/bin/invid-desktop-app'

WebKitGTK 2.54.3, GTK 3.24.49, Xvfb 21.1.16 at 1280 by 1024, no GPU device access. [Raw results](../../benchmarks/desktop-0.7.0.json) include one fresh profile and three restarts without flushing OS caches. Time from spawn until the red retry button first appears at (550,495), sampled at 20 ms plus capture cost. [Offline prompt](reference/production-deb-offline.png) appeared at 2086.73 ms initially, median 635.50 ms on restart. The probe clicks Continue without updating and waits three seconds before measuring ten seconds at [login](reference/production-deb-login.png).

All four samples include the desktop, WebKit network process and two WebKit web processes. Warm medians were 340280 KiB private clean plus dirty and 799980 KiB summed RSS (counts shared pages repeatedly), with 2.785% of one core from process ticks. Excludes the display server and bus services. These are offline signed-out observations using a virtual display. They do not establish online startup, connected resource use or GPU performance. Repeat using the native client under matched conditions before estimating savings.

## Bridge comparison on 15 December 2026

Same development host and offline procedure as above, using the extracted 1.0.0 DEB (develop a32089d, Rust 1.100.1, SHA-256 d1e4f5e05075acc904685d3eaff1d3008ab2ff9321dc9f89af8b9a116270d750). [Raw samples](../../benchmarks/desktop-1.0.0.json) include concurrent test activity.

| Desktop | First prompt ms | Warm median ms | Warm private KiB | Warm summed RSS KiB | Idle % of one core |
|---|---:|---:|---:|---:|---:|
| 0.7.0 | 2086.73 | 635.50 | 340280 | 799980 | 2.785 |
| 1.0.0 | 2128.37 | 641.11 | 350160 | 815660 | 2.885 |

The bridge still runs WebKit. Warm private memory rose 2.9%, prompt time rose 0.9% and idle CPU rose 0.100 percentage points in these runs. Only three warm samples were collected. Repeat under controlled load before attributing differences to the bridge. This does not measure a signed update download, connected voice or the future native application.

## Relay extraction regression check

15 December 2026 AEDT, same Debian host and pinned toolchain as above, Node 24.22.1. Run the existing engine command above from `src-tauri/engine` at desktop 99eac76 in a private network namespace with loopback enabled. Set INVID_VOICE_SERVER_DIR to the server checkout with the matching bin/invid-relay. Compare the released Linux v1.0.0 relay (a16ae0e) against the build from `npm run build:relay` at 6c58a49. The TypeScript control sources were unchanged. The engine used the test profile and synthetic capture. Each cell gives median / p95 milliseconds for 20 synthetic tone bursts. Run order was published, rebuilt, rebuilt, published.

| Relay | Simulated 15.625 ms one block | Simulated 15.625 ms catch-up | 5 ms tick |
|---|---|---|---|
| Published A | 332.1 / 332.8 | 37.9 / 38.4 | 45.3 / 46.3 |
| Rebuilt A | 330.2 / 330.8 | 57.1 / 57.6 | 46.8 / 47.4 |
| Rebuilt B | 321.3 / 322.2 | 36.2 / 36.9 | 46.1 / 46.6 |
| Published B | 331.1 / 331.9 | 58.5 / 58.9 | 36.0 / 37.1 |

All twelve cases detected 20 of 20 bursts. The initial 19.2 ms catch-up median increase reversed on repetition. The 5 ms result also varied between runs. The one-block control deliberately drains audio slower than capture. These small samples cannot establish a performance benefit or rule out regression. Repeat with more independent runs, scheduling traces and physical devices on the intended reference hardware. This measures synthetic capture to software playout through the compatibility adapter. It does not measure the new in-process service, Windows scheduling, the GPUI client or acoustic mouth-to-ear latency.
