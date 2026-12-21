# Embedded speech and language models

The default `embedded-model` feature compiles `conformer_small_compact.bin` (10,476,296 bytes) into `stt.wasm` for free-form English dictation. The optional `small-model` feature selects `conformer_small_6bit.bin` (8,932,912 bytes) and enables extra alignment checks in the enhanced decoder. The earlier `conformer_small_mixed7.bin` (12,244,644 bytes) and `conformer_small_int8.bin` (13,731,492 bytes) can be used as custom models for comparisons. Only one set of speech weights is embedded. All expand to the same number of floating-point values during initialization.

## Attribution & License

These files are flat weight conversions of **NVIDIA's `stt_en_conformer_ctc_small`** (Conformer-CTC, 16 layers, 13 million parameters, 1,024 SentencePiece tokens), published at <https://huggingface.co/nvidia/stt_en_conformer_ctc_small> under the [Creative Commons Attribution 4.0 International (CC-BY-4.0)](https://creativecommons.org/licenses/by/4.0/) license. NVIDIA trained the checkpoint on its NeMo ASRSET 2.0 collection of English speech. Keep this attribution wherever the weights or embedded WASM binary are distributed.

Changes made during conversion (`tools/export_conformer.py`):
- Each quantized matrix uses one scale per output row. The standard compact export uses `f32` scales and 103 signed levels (−51 through 51) for feed-forward, attention and pointwise projections. The earlier 7-bit export used 127 levels. Subsampling, depthwise convolution and the CTC head retain 8-bit precision in both.
- The small export uses 63 levels (−31 through 31) for encoder projections and 103 levels for the subsampling output projection. The other quantized matrices retain 8-bit precision. Scales, biases and normalisation parameters use binary16 storage. The original mel coefficients stay in a sparse, full-precision table. The analysis window is unchanged.
- `--rans` stores the quantized codes using range asymmetric numeral systems (rANS) with a 4,096-slot frequency table for each matrix that benefits from compression. This step preserves the codes exactly. Quantization itself is lossy. The loader decodes weights once at initialization and also accepts the earlier bit-plane, int8 and full-precision formats.
- Depthwise convolution batch normalization is folded into the convolution weights and biases.
- Subsampling convolution layouts are pre-transposed for contiguous Rust SIMD inner products. No weights were retrained.

## Regenerating Weights from Checkpoint

```sh
curl -L -o small.nemo https://huggingface.co/nvidia/stt_en_conformer_ctc_small/resolve/main/stt_en_conformer_ctc_small.nemo
mkdir extracted && tar -xf small.nemo -C extracted
python tools/export_conformer.py extracted models/conformer_small_compact.bin --mixed compact --rans
python tools/export_conformer.py extracted models/conformer_small_6bit.bin --mixed small --rans
python tools/export_conformer.py extracted models/conformer_small_mixed7.bin --mixed 7
python tools/export_conformer.py extracted models/conformer_small_int8.bin --int8
```

Omit the precision flag and choose a separate output path to export full-precision `f32` weights (52.7 MB) for `tools/parity_check.py` or `examples/bench.rs`.

## Personal voice filter

The default `speaker-separation` feature embeds three networks trained for this project. Both training datasets are licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Keep these credits with distributions.

| Model | Purpose | Parameters | Bytes |
|---|---|---:|---:|
| `speaker_mask.bin` | Estimate each speaker's share of the mixture | 329,056 | 223,211 |
| `voice_filter.bin` | Match a voice and detect overlap | 74,881 | 51,879 |
| `speaker_contrast.bin` | Resolve competing estimates across the full spectrum and within individual bands | 129,400 | 86,520 |

- Pete Warden, [Speech Commands v0.02](https://storage.googleapis.com/download.tensorflow.org/data/speech_commands_v0.02.tar.gz), [dataset paper](https://arxiv.org/abs/1804.03209). The training recipe excludes speakers in the validation and test lists and uses 1,849 remaining speakers with enough audio.
- Vassil Panayotov et al., [Mini LibriSpeech, OpenSLR 31](https://www.openslr.org/31/), `train-clean-5.tar.gz`, 28 speakers. The separate LibriSpeech `test-clean` set is used for evaluation.

The preparation tool groups mono recordings by speaker. Training mixes two different speakers at varying levels and speeds, with a separate reference from the target speaker. It also includes unmixed speech from each speaker. The network learns a soft magnitude mask from 512-sample windows of 16 kHz audio with 50% overlap. The exporter stores matrix weights at 6 bits per value with a scale per output row. Biases and normalization parameters use floating point. Training is independent of the user's enrolment audio.

The separator's second training stage freezes the encoder so the original 96-value speaker references still work. It trains the decoder to predict both voices from the same mixture. Of the normalized pairs, 36% keep equal gain. Both inference rounds estimate local foreground and background references from complementary masks. For each reference, 25% comes from unmasked frames weighted toward moments where that speaker dominates. The mask combines the fixed reference logits, 40% of the local foreground logits and the negative background logits. These estimates reuse the same weights and never update a manually enrolled profile.

The separate voice matcher uses the same spectrum, centres log magnitudes over time and pools the mean and standard deviation of its hidden features. Its outputs are a 64-value normalized voice vector and an overlap score. Automatic mode combines this with the acoustic profile to group solo windows across pauses. It averages references from the leading group by duration. The summaries are private to one file or stream and are never exported.

Normal builds use the checked-in weights. To retrain, install Python, NumPy, soundfile, PyYAML and CUDA PyTorch supporting BF16, TF32, fused AdamW and CUDA graphs. Unpack Speech Commands in `data/speech_commands_full` and save the Mini LibriSpeech archive in `data/`. Prepare the NVIDIA checkpoint in `extracted` as described above. Allow about 3.25 GB of temporary disk space for the audio cache. Run these commands from the repository root.

```sh
python tools/prepare_separator.py --commands data/speech_commands_full --libri data/train-clean-5.tar.gz --out target/sepdata
python tools/train_separator.py --data target/sepdata --out target/separator
python tools/finetune_separator.py --data target/sepdata --checkpoint target/separator/final.pt --out target/fine --steps 19000
python tools/train_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --out target/contrast
python tools/export_conformer.py extracted target/teacher.bin
python tools/finetune_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --head target/contrast/final.pt --teacher target/teacher.bin --out target/refined
python tools/finetune_contrast.py --subbands --data target/sepdata --checkpoint target/fine/final.pt --head target/refined/final.pt --teacher target/teacher.bin --out target/bands
python tools/finetune_joint.py --data target/sepdata --checkpoint target/fine/final.pt --head target/bands/final.pt --teacher target/teacher.bin --out target/joint
python tools/export_separator.py target/joint/mask.pt models/speaker_mask.bin --bits 6 --rans --half-decoder
python tools/export_separator.py target/joint/contrast.pt models/speaker_contrast.bin --bits 6 --rans --half
python tools/train_voice.py --data target/sepdata --out target/verifier --steps 32000
python tools/export_separator.py target/verifier/final.pt models/voice_filter.bin --bits 6 --rans
```

The base separator uses 40,000 updates. Each training stage begins with six additional warmup steps. GPU arithmetic can vary by hardware and PyTorch version. The preparation script checks input and PCM digests.

The [contrast network](../tools/train_contrast.py) learns a correction to the difference between two independent mask predictions. The separator stays frozen. For 40% of pairs, the competing voice comes from the closest other training speakers, ranked by the average of five acoustic embeddings per speaker. The remaining pairs are random. Each voice supplies a separate reference clip.

Training starts with 26,000 updates using 128-frame clips. Another 16,000 updates use 224 frames, partial overlaps and occasional mismatched second references to represent changes of speaker. This stage also measures the difference between the recovered and clean speech in the recogniser's mel bands. The script reads the filterbank from `conformer_small_compact.bin`. The `--rans` export compresses the six-bit matrices without changing the decoded values.

The [next 10,000 updates](../tools/finetune_contrast.py) add a fifth temporal layer and 256 inputs describing changes in spectral magnitude. The new weights start at zero on the additional inputs and residual branch. This stage uses 160-frame clips and draws a nearby voice for 55% of pairs. Both speakers usually have equal gain before cropping. A frozen, full-precision Conformer compares the clean and recovered audio at encoder blocks 2, 5 and 8. The contrast network learns to preserve sounds that affect recognition even when the two speakers have similar features. The full-precision Conformer is used only in training.

The next 10,500 updates train the full-band prediction and a shared subband correction together. The subband network follows 16 frequency bins at a time, with eight neighbouring bins of context on either side. It reads both the centred spectrum and the full-band mask logits. Its four temporal layers have 24 channels and dilations of 1, 2, 4 and 1. The output starts at zero so the first prediction matches the earlier model. This stage draws a nearby voice for 60% of pairs and increases the weight of the recognition loss from 10 to 13.

The final [14,000 updates](../tools/finetune_joint.py) train the mask decoder and the contrast network together. The sampler chooses an acoustically nearby training speaker for 58% of pairs and keeps equal gain for 60% before cropping. Some mixtures have only partial overlap or a mismatched second reference. A second task estimates the competing voice from the sound left over after masking the foreground. The frozen recogniser scores one of the two reconstructions per pair. This teaches the separator to preserve sounds needed for transcription even when only the target speaker has enrolled.

The `--half` export stores scales, biases and normalisation parameters in binary16. The matrices retain six-bit quantisation. For the mask network, `--half-decoder` limits this change to the decoder and its input projection. The speaker encoder stays frozen and retains its original precision so saved enrolments still work.

## English context scores (`english_context.bin`)

The `context-model` feature embeds 529,536 bytes derived from the public-domain [LibriSpeech language model resources on OpenSLR 11](https://www.openslr.org/11/) by Vassil Panayotov, Daniel Povey and Sanjeev Khudanpur. The source is `3-gram.pruned.3e-7.arpa.gz`. Its text statistics help choose between acoustically similar words in a phrase.

The exporter keeps 32,768 words, 100,000 two-word sequences and 24,000 three-word sequences. A bitset links 30,588 shared words to the spelling index. The remaining 2,180 have full fingerprints. Pairs are grouped by their first word, triples by their first pair. For each group the index stores a boundary bit followed by one zero per row, with offsets every 64 groups. The decoder searches the remaining 16-bit word IDs in place. Scores and backoff weights use steps of 1/16 of a base-10 log unit.

The 289,536 scores and backoff weights fit in six bits each after subtracting a fixed offset of 32 from unigram costs. The lookup reads the low four bits and high two bits directly from the model. This preserves the previous quantized scores exactly.

Generate the spelling index first. Then run `python tools/export_language_model.py`, or add `--source path/to/3-gram.pruned.3e-7.arpa.gz` to use a local copy. The script checks the SHA-256 digests of both inputs. Normal builds and inference run offline.

## English spelling index (`english_words.bin`)

The default `enhanced-decoding` feature embeds a 219,680-byte index derived from [Lists of the most frequently used (top) English words](https://github.com/david47k/top-english-wordlists) by **david47k**, based on [Google Books Ngrams](https://books.google.com/ngrams), under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). Keep this attribution with distributions that include the index. The standalone WASM includes the credit in its embedded JS.

The exporter selects lowercase ASCII alphabetic entries from the 100,000-word list and stores 97,592 sorted 32-bit FNV-1a fingerprints. The high 16 bits select a group in the same prefix index used for context. The low 16 bits are stored in sorted order within each group. A hash collision can make an unseen spelling look familiar. This index only helps select among similar acoustic predictions. It does not limit the model to those words.

To regenerate the index, run `python tools/export_vocabulary.py`. It downloads the pinned list, verifies the SHA-256 checksum and writes `models/english_words.bin`. Normal builds use the checked-in file offline.
