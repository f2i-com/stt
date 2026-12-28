# Speech-to-speech demo

"Hear your words in another voice", the demo on [tts.computer](https://tts.computer/#speech-to-speech)
and [stt.computer](https://stt.computer/#speech-to-speech). It is transcription followed by
synthesis: STT writes down a short recording, the visitor corrects the words, and a TTS character
reads them. It doesn't clone a voice, translate, or keep the way something was said.

This folder is the original. `f2i-com/stt` has a pinned copy in `demo/speech-demo`, so please change
it here first.

## How it fits together

Plain ES modules, with nothing to install or bundle.

| Part | What it does |
|---|---|
| `demo.js`, `demo.css`, `markup.js` | The demo, its styles, and the HTML that the builds write into the page. `markup.js` also makes the bar at the top of both sites. |
| `session.js` | Every state and how one leads to another. No page or engine is involved, so the rules can be tested alone. |
| `engines.js`, `worker.js` | Each engine runs in its own worker, starts on the first press, and is reused. |
| `recorder.js`, `tap.js`, `player.js`, `audio.js` | The microphone, playback, and audio files. |
| `text.js` | Plain speech in, and word differences out. |
| `panel.js`, `measure.js` | "On this device". |
| `assets.js` | Finds the engines through `speech-assets.json`, which each build writes. |
| `voices.js` | The thirteen voices, made from the studio's own by `node tools/build_voices.mjs`. |
| `looks.js`, `avatars/`, `people/` | The characters. The drawing code is from [bot.computer](https://github.com/f2i-com/bot). |
| `build/` | Used by both site builds. Not part of the sites. |

A site gives `mount()` its engines and the voice that is already chosen. See `site/speech.js` here and
`demo/speech.js` in STT. Colours come from the site's own styles through the `--sd-*` variables.

## Privacy

Recordings, words and speech stay in the page's memory. Nothing is stored, sent or put in a link, and
the timings aren't either. The microphone is only asked for after **Record**, and is switched off on
stop, cancel, clear, failure, and when the page is left.

## The engine from the other project

Each site carries the released engine of the other in `companion/<name-version>/`. A lock file pins
every file by size and SHA-256: `tools/stt.lock.json` here, and `tools/tts.lock.json` in STT. A build
downloads them once into the ignored `target/companion`, checks them every time, runs the engine on
the sample, and stops with a message if anything is missing, different or doesn't fit.

To move to a new release, then build, test and review the change:

```sh
node speech-demo/build/companion.mjs tools/stt.lock.json 1.3.0        # in f2i-com/tts
node demo/speech-demo/build/companion.mjs tools/tts.lock.json 1.9.0   # in f2i-com/stt
```

## Trying changes across both projects

With the two checkouts side by side:

```sh
# In f2i-com/tts: build the site with the STT you have built next door
npm run build:site -- --stt ../stt

# In f2i-com/stt: copy this folder over, and build with the TTS next door
npm run update:speech-demo -- ../tts
npm run build:site -- --tts ../tts
```

A build that uses a checkout says it isn't for release. The STT copy has a lock file too,
`tools/speech-demo.lock.json`, with the commit it came from. Before a release, commit here, run
`update:speech-demo` again, and check that `uncommitted` is `false`.

After any change the visitor would notice, raise the version in `version.json`.

## Tests

```sh
npm run test:demo     # the rules, sums, files, workers, recorder and lock files. Needs Node 22

# A built page in real browsers, with the real engines. Needs Playwright.
npm run demo
node speech-demo/tests/browser.mjs http://localhost:8080/dist/ chromium,firefox,webkit
```

The browser checks cover a whole visit, both voices getting the edited words, WAV downloads, network
requests, working offline, the microphone and its 30-second limit, bad files, failed downloads,
clearing part-way, memory use, the keyboard, and four screen widths. Set `AXE` to the folder of
axe-core to add its accessibility scan.

## Licences

The code is under the Apache License 2.0, like the rest of TTS. See `avatars/NOTICE` for the
characters and `sample-credits.md` for the recording.
