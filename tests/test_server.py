"""End-to-end test of a running server, with the client library and the event order Home Assistant uses.

usage: test_server.py HOST PORT TESTDATA_DIR [--show]
"""
import asyncio, json, re, socket, sys, time, wave
from pathlib import Path
import numpy as np
from wyoming.asr import Transcribe, Transcript
from wyoming.audio import AudioChunk, AudioStart, AudioStop
from wyoming.client import AsyncTcpClient
from wyoming.error import Error
from wyoming.info import Describe, Info
from wyoming.ping import Ping, Pong

HOST, PORT, DATA = sys.argv[1], int(sys.argv[2]), Path(sys.argv[3])
SHOW = "--show" in sys.argv


def load(path):
    """16 kHz mono WAV (16-bit or float) as 16-bit PCM."""
    b = path.read_bytes()
    i = b.index(b"data") + 8
    if b[20] == 3:
        return (np.frombuffer(b[i:i + (len(b) - i) // 4 * 4], "<f4").clip(-1, 1) * 32767).astype("<i2").tobytes()
    with wave.open(str(path)) as w:
        return w.readframes(w.getnframes())


async def ask(pcm, lang="pl", rate=16000):
    """(result event, seconds from the end of the audio to the answer)"""
    async with AsyncTcpClient(HOST, PORT) as c:
        await c.write_event(Transcribe(language=lang).event())
        await c.write_event(AudioStart(rate=rate, width=2, channels=1).event())
        for i in range(0, len(pcm), 2048):
            await c.write_event(AudioChunk(rate=rate, width=2, channels=1, audio=pcm[i:i + 2048]).event())
        await c.write_event(AudioStop().event())
        t = time.monotonic()
        ev = await asyncio.wait_for(c.read_event(), 30)
        assert ev is not None, "connection closed without an answer"
        return (Transcript if Transcript.is_type(ev.type) else Error).from_event(ev), time.monotonic() - t


def norm(s):
    return re.sub(r"[^\w ]", "", s.lower().replace("-", " ")).split()


def distance(a, b):
    d = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        p, d[0] = d[0], i
        for j, y in enumerate(b, 1):
            p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (x != y))
    return d[-1]


async def score(name):
    refs = json.loads((DATA / name / "refs.json").read_text())
    errs = words = exact = 0
    secs = []
    for f, ref in refs.items():
        r, s = await ask(load(DATA / name / f))
        assert isinstance(r, Transcript), r
        e, n = distance(norm(ref), norm(r.text)), len(norm(ref))
        errs, words, exact = errs + e, words + n, exact + (e == 0)
        secs.append(s)
        if SHOW and e:
            print(f"  {f} {e}/{n}\n    ref: {ref}\n    got: {r.text}")
    secs.sort()
    print(f"{name}: WER {100 * errs / words:.1f}% ({errs}/{words}), exact {exact}/{len(refs)}, "
          f"answer after {1000 * secs[len(secs) // 2]:.0f} ms median, {1000 * secs[-1]:.0f} ms worst")


async def main():
    async with AsyncTcpClient(HOST, PORT) as c:
        await c.write_event(Describe().event())
        info = Info.from_event(await asyncio.wait_for(c.read_event(), 5))
        asr = info.asr[0]
        languages = [language for model in asr.models for language in model.languages]
        print("info:", asr.name, asr.version, languages, "external VAD:", asr.requires_external_vad)
        assert asr.installed and "pl" in languages
        await c.write_event(Ping(text="x").event())
        assert Pong.from_event(await asyncio.wait_for(c.read_event(), 5)).text == "x"

    await score("commands")
    await score("fleurs")

    cmd = load(DATA / "commands" / "00.wav")
    want = (await ask(cmd))[0].text
    assert (await ask(cmd, "pl-PL"))[0].text == want
    assert (await ask(cmd, None))[0].text == want, "default language"
    r, _ = await ask(cmd, "de")
    assert isinstance(r, Error) and "not supported" in r.text
    r, _ = await ask(cmd, rate=44100)
    assert isinstance(r, Error)
    print("languages and errors: ok")

    noise = (np.random.default_rng(1).normal(0, 300, 48000)).astype("<i2").tobytes()
    for what, pcm in [("no audio", b""), ("silence", bytes(96000)), ("noise", noise), ("5 ms", cmd[:160])]:
        r, _ = await ask(pcm)
        assert isinstance(r, Transcript) and r.text == "", (what, r)
    print("silence, noise, empty and tiny audio: no text")

    rs = await asyncio.gather(*(ask(cmd) for _ in range(12)))
    assert all(r.text == want for r, _ in rs)
    print("12 requests at once: ok")

    for junk in [b"GET / HTTP/1.1\r\n\r\n", b"\x00" * 100000, b'{"type":"audio-chunk","payload_length":99999999999}\n',
                 b'{"type":"audio-chunk","payload_length":100}\nabc']:
        with socket.create_connection((HOST, PORT), 5) as s:
            try:
                s.sendall(junk)
            except ConnectionError:
                pass
    assert (await ask(cmd))[0].text == want
    print("still answers after malformed input: ok")

asyncio.run(main())
