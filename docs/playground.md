# Nano and Large in the browser

[Open Large](https://stt.computer/?model=large#studio) · [Open Nano](https://stt.computer/?model=nano#studio) · [Build locally](https://github.com/f2i-com/stt#build-test--run-demo-locally)

Use **Large** for the lowest measured word error rate on Australian calls. Choose **Nano** for a smaller download. Both recognise English on the browser CPU. Audio and reference text stay on your device.

| Version 1.4.0 | Browser module | Uncompressed bytes | Brotli bytes |
|---|---|---:|---:|
| Nano | `stt-nano.wasm` | 9,918,764 | 9,481,712 |
| Large (default) | `stt-large.wasm` | 19,226,418 | 18,505,358 |

These sizes cover the recognition engine, weights and embedded JavaScript SDK. The page, sample recordings and optional speech synthesis have separate downloads. Runtime memory use is higher because the engine expands the weights and processes audio in memory.

Nano is a separately fine-tuned model. It uses a compact quantisation scheme, a smaller set of word sequences and one recurrent language model. Large uses wider layers with 8-bit weights and scores possible transcripts in both directions. Both compress the quantised weights losslessly using rANS. The smaller architecture and different training also affect accuracy, so this comparison cannot isolate the cost of quantisation.

## Compare your own recording

1. Choose **Try sample** to check that the model works. For a fair comparison, use **Choose file** and give both models the same recording. **Start microphone** is available for live dictation.
2. Write down exactly what you hear before looking at the transcript. Include fillers and repeated words.
3. Open **Settings** and **Check accuracy**, paste the reference and choose **Check accuracy**. The score covers the entire displayed transcript. The reference is used only for scoring.
4. Save the score, choose **Clear transcript**, switch models and repeat with the same file and reference.

Start with word hints off. To test names and unfamiliar terms, open **Settings** and **Word hints**, enter a few words and choose **Apply**. **Add Aussie slang** provides 40 optional hints. Hints can introduce false matches. Compare the same clip with and without them using **Clear hints**.

The browser scorer ignores case and punctuation, keeps contractions and expands integers from 0 to 99. The filler and slang counters report exact matches in the word alignment. For long recordings, split the audio and reference into shorter matching sections. The product of the two word counts must be at most four million.

## Word error rates

The benchmark uses **1,127 turns and 19,808 reference words** from ten unscripted Australian customer service role-plays with ten speakers, about 113 minutes in all. Word error rate (WER) is the sum of substitutions, deletions and insertions divided by the total reference word count. Lower is better. Every complete word counts, including fillers, repetitions and false starts.

| Mode | Model | Errors | WER | Correct fillers out of 823 | Fillers predicted |
|---|---|---:|---:|---:|---:|
| File | Nano | 2,286 | 11.54% | 688 | 847 |
| File | Large | 2,150 | **10.85%** | 688 | 838 |
| Simulated streaming | Nano | 2,359 | 11.91% | 687 | 851 |
| Simulated streaming | Large | 2,220 | **11.21%** | 685 | 845 |

Large made 136 fewer errors on files and 139 fewer in streaming. **Neither model reached 10% WER.** The five counted fillers are “um”, “uh”, “ah”, “er” and “hm”. Removing those words from both sides as a diagnostic left Nano at 11.26% for files and 11.64% for streaming, and Large at 10.56% and 10.92% respectively.

We ran the browser WebAssembly modules in Node.js with word hints and speaker filtering off. File mode transcribed each speaker-channel turn at once. Simulated streaming supplied consecutive 64 ms chunks of 16 kHz audio and flushed at the end of each turn. This bypasses live microphone capture and supplies turn boundaries.

[AppTek Call Center Dialogues](https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues) supplies the evaluation material under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). We used the published short-form boundaries and human verbatim text from the speaker annotations. We removed marked partial fragments, ignored case and punctuation and kept internal apostrophes. These references differ from the normalised leaderboard transcripts. The calls were held out of training and used for comparisons across multiple releases. No AppTek audio or transcripts ship with STT.

### Accents, slang and background noise

The calls contain only six occurrences of words on the [24-word slang list](https://github.com/f2i-com/stt/blob/main/src/word_score.mjs). Large matched five of six in each mode. That sample is too small to estimate general slang recognition. The calls also provide little evidence about conversation between friends, overlapping voices or particular regional accents.

A [separate South Australian recording](mates-credits.md#south-australian-beekeeping) includes narration, conversation and outdoor noise. Across 2,689 captioned words, Large scored 30.35% WER on files and 31.76% in streaming. It matched 10 of 18 slang tokens on files and 11 in streaming. The uploader's captions lack independent verification and may omit speech. Treat this as an example of a difficult recording.

Both models also recognise read English. These file checks use different speech and references from the calls and should be compared only within each row.

| Read speech | Words | Nano WER | Large WER |
|---|---:|---:|---:|
| 521 Australian GLOBE readings | 5,130 | 5.93% | 5.54% |
| 100 LibriSpeech test-clean readings | 2,048 | 3.96% | 3.76% |

These checks cannot establish parity with the original Standard model across accents. To compare on your own voice, open the [Standard build](https://stt.computer/?model=standard#studio) with the same recording and reference.

## Reproduce the Australian call benchmark

From the repository root, follow the [build prerequisites](https://github.com/f2i-com/stt#build-test--run-demo-locally). The preparation script downloads the pinned AppTek material for evaluation and verifies the source files. Only this preparation step requires Python.

```sh
npm run build:playground
python -m pip install requests
python tools/prepare_au_calls.py
node tools/bench_wasm.mjs --nano --manifest=data/au_natural/apptek/transcripts.tsv --details --slang --by-call
node tools/bench_wasm.mjs --large --manifest=data/au_natural/apptek/transcripts.tsv --details --slang --by-call
node tools/bench_wasm.mjs --nano --manifest=data/au_natural/apptek/transcripts.tsv --details --slang --by-call --stream
node tools/bench_wasm.mjs --large --manifest=data/au_natural/apptek/transcripts.tsv --details --slang --by-call --stream
```

The benchmark reports per-call results, filler counts and slang matches. The `--slang` option scores words after recognition. Leave `--au-hints` off to reproduce the table. To serve the complete playground, run `npm run build:playground` before the other builds and `npm run build:site`, following the repository instructions.

## Model credits

Both models adapt [NVIDIA's English Conformer-CTC](https://huggingface.co/nvidia/stt_en_conformer_ctc_small) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Training includes Australian and other English speech. Some recordings have human transcripts, others use automatic captions or corrected labels, and some prompts are synthetic. Training used no AppTek calls.

Keep the [model credits](https://github.com/f2i-com/stt/blob/main/models/README.md), [sample credits](https://github.com/f2i-com/stt/blob/main/tests/data/README.md) and the following source notes with distributions. The historical names refer to stages of model development. Nano was called Australian Talk, and Large was called Australian Mates.

- [Dialogue and earlier interviews](dialogue-credits.md)
- [Everyday interviews, discussions and language data](modern-credits.md)
- [Local oral histories, company calls and meeting excerpts](local-credits.md)
- [Mates podcasts, regional interviews and evaluation recordings](mates-credits.md)
