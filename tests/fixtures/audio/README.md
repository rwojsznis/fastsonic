# Encoded audio fixtures

A quarter of a second of one rising tone, encoded as MP3 and Ogg Vorbis at
44.1 kHz and as Opus at 48 kHz. An encoder adds silence before and after the
music, and each of the three files says how much in a different place. The
tests in `src/engine/decode.rs` check that all of the tone plays and nothing
else.

The tone is made by this script, so there is nothing to attribute:

```python
import math, struct, sys, wave

rate = int(sys.argv[1])
with wave.open(f"tone-{rate}.wav", "wb") as out:
    out.setnchannels(2)
    out.setsampwidth(2)
    out.setframerate(rate)
    for frame in range(rate // 4 + 1):
        t = frame / rate
        turns = 300 * t + 1000 * t * t
        level = round(32767 * 0.5 * math.sin(2 * math.pi * turns))
        out.writeframes(struct.pack("<hh", level, level))
```

Encoded with LAME 4.1 and FFmpeg 9.1:

```sh
python3 tone.py 44100
python3 tone.py 48000
lame -b 64 -m m tone-44100.wav tone.mp3
ffmpeg -i tone-44100.wav -c:a vorbis -strict -2 -b:a 64k -bitexact tone.ogg
ffmpeg -i tone-48000.wav -c:a libopus -b:a 64k -bitexact tone.opus
```

The MP3 is mono because LAME would otherwise lower its rate at 64 kbps.
