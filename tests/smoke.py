import json
import socket
import sys
import time
import wave
from pathlib import Path

ADDRESS = (sys.argv[1], int(sys.argv[2]))
SAMPLES = Path(__file__).parent / "samples"
EXPECTED = {
    "pl.wav": "Włącz światło w kuchni.",
    "en.wav": "Turn off the lights in the living room.",
}


def send(stream, kind, payload=b"", **data):
    header = {"type": kind, "data": data, "payload_length": len(payload)}
    stream.write(json.dumps(header).encode() + b"\n" + payload)


def ask(*events):
    with socket.create_connection(ADDRESS, 60) as connection, connection.makefile("rwb") as stream:
        for kind, payload, data in events:
            send(stream, kind, payload, **data)
        stream.flush()
        header = json.loads(stream.readline())
        return header["type"], json.loads(stream.read(header["data_length"]))


def wait_until_ready(seconds=60):
    deadline = time.monotonic() + seconds
    while True:
        try:
            return ask(("describe", b"", {}))[1]
        except (OSError, ValueError):
            if time.monotonic() > deadline:
                raise
            time.sleep(0.5)


def transcribe(path):
    with wave.open(str(path)) as sample:
        pcm = sample.readframes(sample.getnframes())
    audio = {"rate": 16000, "width": 2, "channels": 1}
    chunks = [("audio-chunk", pcm[i:i + 2048], audio) for i in range(0, len(pcm), 2048)]
    return ask(("transcribe", b"", {"language": "pl"}), ("audio-start", b"", audio), *chunks, ("audio-stop", b"", {}))


languages = [code for model in wait_until_ready()["asr"][0]["models"] for code in model["languages"]]
print("languages:", ", ".join(languages))
failed = False
for name, expected in EXPECTED.items():
    kind, data = transcribe(SAMPLES / name)
    heard = data.get("text")
    print(f"{name}: {kind} {heard!r}")
    failed |= (kind, heard) != ("transcript", expected)
sys.exit(failed)
