# Measuring mouth-to-ear delay

This is an analysis aid for [issue #39](https://github.com/Nuklez16/invid-desktop-app/issues/39). Hardware measurements and the TeamSpeak comparison are still outstanding.

Generate a repeatable mono WAV containing ten clicks two seconds apart:

```sh
python3 scripts/audio/generate_clicks.py clicks.wav
```

The generator refuses to overwrite an existing file. `--count`, `--interval` and `--rate` can adjust the number, spacing and sample rate. Play this file into the first computer's microphone input. On the second computer record both the original click signal (left channel) and the received speaker output (right channel) simultaneously using a stereo recorder or audio interface. The two channels must share one recording clock. Use suitable loopback cables or virtual audio routing; prevent feedback, disable extra monitoring, and ensure neither signal clips. Record the baseline routing delay with the same setup and report it separately. Export uncompressed 16-bit stereo PCM WAV.

Run:

```sh
python3 scripts/audio/click_latency.py recording.wav
```

The tool reports the individual, median and range of click delays. Set `--threshold` (a normalized absolute amplitude, default 0.1) above background noise but below both click signals, and `--max-delay-ms` for the expected upper bound. It refuses missing or ambiguous clicks and clicks spaced closer than that bound. Inspect the waveform to verify that each detected onset is the actual click; voice processing can alter or suppress clicks. Keep the same devices, routing, sample rate and settings when repeating for Invid and TeamSpeak. Record their versions, profiles, network and baseline with results. The result includes the full signal path and recording setup, not just network latency.
