# Test recordings

`address.wav` is a four-second excerpt (1.00 to 5.00 seconds) from Australian
English clip `en-AU~ADDRESS/response_25.wav` in [MInDS-14](https://huggingface.co/datasets/PolyAI/minds14/tree/40ce77cb32a384e4d50a568e1ec39ac804019d33/en-AU)
by Gerz et al. (2021), PolyAI, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
The excerpt was trimmed, resampled from 8 to 16 kHz mono PCM and transcribed
by ear (“Hi, how would I go about changing my, um, address?”). It is a
prompted enquiry selected as a demo after training. It was excluded from
training and all benchmark scores. Speaker IDs are unknown.

`report.wav` comes from the validation split of [GLOBE](https://huggingface.co/datasets/MushanW/GLOBE/tree/579ae1077cac8fda90fbc880c4146f2e4dcf5f03),
an enhanced Common Voice subset released under CC0-1.0 by Wang, Song and Jha.
It is the Australian English development clip `015966-val-03220` ("you'll find
the results at the tail end of that report"), resampled from 24 to 16 kHz. It is excluded from both fine-tuning and test scoring.

`henry.wav` is utterance `61-70968-0048` of the LibriSpeech test-clean set ("and henry
might return to england at any moment"), converted from FLAC to 16-bit WAV.

`fellow.wav` is a different utterance by the same reader, `61-70968-0018`
("so i did push this fellow"). `beauty.wav` is a different reader,
`121-127105-0033` ("it was the beauty of it"). Both are from the same set,
converted to mono 16 kHz PCM WAV. The speaker tests mix them in memory.
The test recordings are excluded from the WASM.

`automatic.tsv` lists 120 simulated conversations for the optional native
benchmark in `src/isolation/benchmark.rs`. Each tab-separated row gives the
reader pairing (`same` or `cross` according to LibriSpeech's sex labels), the
target and interfering utterance IDs for the equal-RMS mixture, then the
preceding solo IDs in playback order. The 720 IDs refer to distinct local
`test-clean` WAVs. Only the final target transcript is scored.

## Similar voices at equal loudness

`similar.tsv` uses the same format for 80 conversations. Each of the 40
`test-clean` readers is the target twice, with two different readers of the
same sex. The 478 trial recordings and 80 calibration recordings are all
distinct. They exclude the three WAVs above, `automatic.tsv` and the recordings
reserved for developing the automatic selector. The holdout is by recording.
Readers recur across sets.

To reproduce the benchmark, convert the full `test-clean` subset with Python
and `soundfile`, then run the native tests from the repository root.

```sh
python tools/librispeech_to_wav.py data/librispeech/LibriSpeech/test-clean data/librispeech_wav
cargo test --release --features small-model --lib isolation::benchmark::similar -- --include-ignored --nocapture --test-threads=1
```

`similar_calibration` reconstructs the reader pairs independently of the
transcripts and recognition results. For each reader, the two eligible clips
closest to six seconds were set aside for calibration, with up to 22 more
reserved for trials. `CALIBRATION` in `src/isolation/benchmark.rs` records both
calibration IDs and the available trial count. The test concatenates the two
clips and ranks all 760 ordered same-sex pairs by the voiceprint dot product
plus twice the sum of spectral embedding cosine similarity and
`SpeakerProfile::similarity` (cepstral statistics and pitch). This measures
acoustic similarity without human listener ratings.

Starting with the highest score, take each pair if the target needs another
partner and the other reader has two spare recordings. Reserve eight recordings
per reader for their own target trials, or six for the smallest pool. Ties go
by numeric target ID then partner ID. Of the 19 possible partners per target,
37 trials use the closest, 37 the second closest and six the third closest.

[`closest.txt`](closest.txt) lists the 37 target utterances paired with their
closest partner. The calibration test recomputes this subset from the separate
clips. `node tools/bench_wasm.mjs --auto --similar` reports it alongside the
80-trial result, using the IDs only after recognition. The subset contains
747 target words. Add `--small` to check the smaller module.

`similar_conversations` always replays the fixed manifest. Mixed utterances
were matched by duration without reuse. Both last at least two seconds, and
the shorter is at least 86% as long as the longer (median 99.7%). Two, three
or four target turns and one other turn precede each mixture, capped at four
seconds per turn. Turn boundaries are given. The other voice is centered,
cropped or zero-padded, then scaled to match the full target's RMS (0 dB).
The benchmark scores every target word, including when the selector abstains.
It also repeats the same history with a clean final target and checks whether
the filter passes the samples through unchanged.

`similar_enrolled` reuses the same mixtures for manual enrolment. It joins
only the target reader's earlier solo clips, taking up to four seconds per
clip in playback order. The filter gets no sample of the other reader.
It scores the full final sentence for all 80 trials and for the 37 closest
partners. Run it with the same `isolation::benchmark::similar` filter above.

### New sentences for the closest pairs

[`closest-replay.tsv`](closest-replay.tsv) repeats 25 of the 37 closest
ordered pairs with new final sentences. Each row keeps the same target,
partner and preceding solo clips in the same order as its row in
`similar.tsv`. Nine pairs have one new mixture and 16 have two, for 41
mixtures in total. The repeated histories make these trials related.

All 82 final clips are distinct. They exclude the original trial and
calibration clips, the three bundled WAVs and the recordings used for
local development. Pairs were selected by duration without using recognition
results. Both clips last 2 to 15 seconds, and the shorter is at least 90%
as long as the longer. The two voices have equal RMS over the target span.

With the packaged WASM and converted `test-clean` WAVs, run the unfiltered,
automatic and enrolled checks separately. Add `--small` for the smaller model.

```sh
node tools/bench_wasm.mjs --closest-replay
node tools/bench_wasm.mjs --auto --closest-replay
node tools/bench_wasm.mjs --enrolled --closest-replay
```

The unfiltered and automatic checks supply one continuous recording with
0.8-second pauses between turns. The scorer uses word midpoints to isolate
the final turn. The enrolled check clears the previous profile, enrols from
up to four seconds of each earlier target clip and transcribes only the
final mixture. It never supplies a solo sample of the competing reader.
This follows the native `similar_enrolled` test. The `--enrolled` option
also works with `--similar` and `--mixtures`. Run
`cargo test --lib isolation::benchmark::similar_manifest -- --exact` to
check the recording IDs, speaker assignments and histories without audio.

### New mixtures for similar voices

[`transfer.tsv`](transfer.tsv) contains 48 additional equal-RMS mixtures.
Each competitor ranked among the five most similar of 19 same-sex readers
on the original calibration clips. The shorter final clip lasts at least
90% as long as the longer one. There are 16 trials each with two, three
and four earlier target turns, plus one earlier turn by the other reader.

The manifest was fixed before scoring. All 288 clip IDs within it are
distinct. The 96 final clips are absent from the 120, 80 and 41 recording
manifests and speaker calibration. These are new combinations of speech
from familiar readers. The audio was available for solo evaluation, and
some clips served as earlier context in other experiments. The score
measures transfer to new mixtures, with no claim about new speakers.

```sh
node tools/bench_wasm.mjs --auto --transfer
node tools/bench_wasm.mjs --auto --transfer --small
```

## Transfer to CMU ARCTIC

`arctic.tsv` fixes 84 equal-RMS mixtures on seven speakers from
[CMU ARCTIC 0.95](http://www.festvox.org/cmu_arctic/). It follows the same
column order as `automatic.tsv`. Each ID combines the speaker code and the
utterance name, for example `awb-arctic_a0198`. Only the IDs are included here.

Extract each speaker's archive under `data/arctic095/<speaker>/`, or set
`STT_DATA` to the parent of `arctic095`. For example, AWB's directory should
contain `cmu_us_awb_arctic/etc/txt.done.data` and `cmu_us_awb_arctic/wav/`.
Run from the repository root with the default model or the smaller model.

```sh
cargo test --release --lib isolation::benchmark::arctic -- --include-ignored --nocapture --test-threads=1
cargo test --release --lib --features small-model isolation::benchmark::arctic -- --include-ignored --nocapture --test-threads=1
```

The manifest test runs without recordings. The audio test skips when the
`arctic095` directory is absent so the LibriSpeech suite can run independently.
With the directory present, all seven voices are required.

Each speaker is the target 12 times. AWB, BDL, JMK, KSP and RMS each face
the four other male speakers three times apiece. CLB and SLT are the only
female pair and appear 12 times in each direction. These are all 22 ordered
same-sex pairings. No acoustic similarity ranking was applied. Each speaker
has four trials with two, three and four prior target turns respectively,
plus one solo turn from the other voice in each trial.

The 504 recordings use distinct prompts and last two to four seconds each.
For each target the other utterance was chosen by closest available duration.
The shorter recording is at least 97.8% as long as the longer one. Mixing,
target selection and clean replay follow the LibriSpeech protocol above.
Scoring uses the same word boundaries as the clean ARCTIC benchmark in
`examples/bench.rs`. It ignores punctuation and case and keeps apostrophes
within words.

## Source

LibriSpeech (c) 2014 by Vassil Panayotov, licensed under
[Creative Commons Attribution 4.0](https://creativecommons.org/licenses/by/4.0/);
see <https://www.openslr.org/12>. The reading is from a LibriVox public-domain audiobook.
