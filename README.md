# wyoming-tinyasr

![TinyASR for Home Assistant: offline speech-to-text on CPU](docs/banner.png)

Polish and English speech-to-text for Home Assistant, both at once: [TinyASR](https://github.com/dkaraush/tinyasr)
served over the [Wyoming](https://github.com/OHF-Voice/wyoming) protocol. CPU only.

A fork of [jarekmor/TinyASR_HomeAssistant](https://github.com/jarekmor/TinyASR_HomeAssistant). What it adds:

- **Several languages at once.** One assistant understands both "zgaś światło w kuchni" and "turn off the kitchen
  light". Every command is recognised in each language and the best transcript wins.
- **Names from Home Assistant.** Rooms, floors, devices and their aliases are favoured, so they are misheard less often,
  also English names inside Polish sentences. New ones are picked up within five minutes.
- **A ready image**, `ghcr.io/gucio1200/wyoming-tinyasr`, with the Polish and the English model inside.

## Run

On a machine Home Assistant can reach (or the one it runs on), with Docker:

    docker run -d --name tinyasr --restart unless-stopped -p 10300:10300 \
      ghcr.io/gucio1200/wyoming-tinyasr:0.3.0 --language pl,en

Or with Docker Compose, from this repository's `compose.yaml`: `docker compose up -d`. The server works offline.

In Home Assistant:

1. Settings → Devices & services → Add integration → **Wyoming Protocol**: the machine's IP, port `10300`.
   (Home Assistant on the same machine with `network_mode: host`: use `127.0.0.1`, and bind the port to it in
   `compose.yaml`.)
2. Settings → Voice assistants → your assistant: language Polish, Speech-to-text **tinyasr**.

Wyoming has no password or encryption: don't expose port 10300 to the internet.

## Languages

`--language pl,en` lists the languages people speak to it, the main one first. The assistant's language in Home
Assistant decides which one is favoured when two sound alike. Each extra language takes about as much CPU time as the
first; they run side by side. With one language in the list the server works like the original.

A language detector (`--detector`) and the recognizers' own scores choose between the transcripts.

The image has two models, so Czech, Slovak, Russian and Ukrainian work too. For other languages build your own:

    docker build -t wyoming-tinyasr --build-arg MODELS="pl-cs-sk fr-de" .

| `MODELS` | languages |
|---|---|
| `pl-cs-sk` | Polish, Czech, Slovak |
| `en-ru-uk` | English, Russian, Ukrainian |
| `en-es-it-pt` | English, Spanish, Italian, Portuguese |
| `fr-de` | French, German |
| `nl-sv-no-da-is-af` | Dutch, Swedish, Norwegian, Danish, Icelandic, Afrikaans |
| `hu-fi-et` | Hungarian, Finnish, Estonian |
| `lt-lv` | Lithuanian, Latvian |

More are in [TinyASR's `models/`](https://github.com/dkaraush/tinyasr/tree/main/models); leave out `.tzf.gz`.

## Names from Home Assistant

With `--hass http://ADDRESS:8123` and a long-lived access token in the `HASS_TOKEN` variable, the server reads the
names of areas, floors and the entities exposed to Assist, with their aliases, and favours them in every language. The
token must belong to an administrator, because only they may list the exposed entities. The connection is not
encrypted: use it inside your own network.

`--phrases` adds a file with your own words, one per line.

## Hardware

About 200 MB of memory for the two languages.

One image for every 64-bit Intel and AMD CPU: TinyASR checks the CPU when it starts and uses the fastest code it has
for it (AVX-512, AVX2, AVX or SSSE3). There is nothing to choose when building. Very old CPUs without SSSE3 (AMD
Athlon 64, Phenom II) work too, but several times slower.

The SSSE3 code, for CPUs without AVX such as Celeron J and N models, is our addition: `patches/sse.patch`, applied to
TinyASR during the build.

## Settings

After the image's name in `docker run`, or in `command:` in `compose.yaml`.

| option | default | |
|---|---|---|
| `--language` | the model's first | languages to listen for, the main one first: `pl,en` |
| `--threads` | 4 | CPU threads, shared by the languages; at most the number of fast cores |
| `--beam` | 4 | 1 is fastest, 4 most accurate |
| `--phrases` | | file with names to favour (`phrases.txt`) |
| `--hass` | | Home Assistant's address, to favour its names; token in `HASS_TOKEN` |
| `--debug` | off | log what was said |

Newer TinyASR: change `TINYASR_REV` in the `Dockerfile` (if the build then stops at `git apply`, a patch needs
updating).

## Development

    # TinyASR at the commit the Dockerfile uses, with our patches
    git clone --filter=blob:none --no-checkout https://github.com/dkaraush/tinyasr.git vendor/tinyasr
    git -C vendor/tinyasr sparse-checkout set src include
    git -C vendor/tinyasr checkout "$(sed -n 's/^ARG TINYASR_REV=//p' Dockerfile)"
    git -C vendor/tinyasr apply ../../patches/score-and-names.patch ../../patches/sse.patch
    cargo test --release

    # two short samples, against a running server
    python3 tests/smoke.py 127.0.0.1 10300

    # end to end, against a running server
    python3 tests/fetch_audio.py testdata
    uv run --no-project --with piper-tts --with numpy tests/make_commands.py testdata/voice/gosia.onnx testdata/commands
    uv run --no-project --with wyoming --with numpy tests/test_server.py 127.0.0.1 10300 testdata --show

    # two versions side by side, on ports 10300 and 10301
    uv run --no-project --with wyoming tests/compare.py 127.0.0.1 10300 10301 testdata

## Licence

GPL-3.0-or-later, as the original project. TinyASR and its models: Apache-2.0. Voice activity detection: Silero VAD
(MIT).
