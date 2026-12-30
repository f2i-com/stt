# Embedded speech and language models

The [playground](../docs/playground.md) defaults to Large. Nano and Large use the [adapted weights](#nano-and-large) below. The SDK and Cargo defaults still use Standard.

The default `embedded-model` feature compiles `conformer_small_compact.bin` (10,476,296 bytes) into `stt.wasm` for free-form English dictation. The optional `small-model` feature selects `conformer_small_6bit.bin` (8,932,912 bytes) and enables extra alignment checks in the enhanced decoder. The earlier `conformer_small_mixed7.bin` (12,244,644 bytes) and `conformer_small_int8.bin` (13,731,492 bytes) can be used as custom models for comparisons. Only one set of speech weights is embedded. All expand to the same number of floating-point values during initialization.

## Attribution & License

The original speech weight files are flat conversions of **NVIDIA's `stt_en_conformer_ctc_small`** (Conformer-CTC, 16 layers, 13 million parameters, 1,024 SentencePiece tokens), published at <https://huggingface.co/nvidia/stt_en_conformer_ctc_small> under the [Creative Commons Attribution 4.0 International (CC-BY-4.0)](https://creativecommons.org/licenses/by/4.0/) license. NVIDIA trained the checkpoint on its NeMo ASRSET 2.0 collection of English speech. Keep this attribution wherever the weights or embedded WASM binary are distributed.

Changes made during conversion (`tools/export_conformer.py`):
- Each quantized matrix uses one scale per output row. The standard compact export uses `f32` scales and 103 signed levels (−51 through 51) for feed-forward, attention and pointwise projections. The earlier 7-bit export used 127 levels. Subsampling, depthwise convolution and the CTC head retain 8-bit precision in both.
- The small export uses 63 levels (−31 through 31) for encoder projections and 103 levels for the subsampling output projection. The other quantized matrices retain 8-bit precision. Scales, biases and normalisation parameters use binary16 storage. The original mel coefficients stay in a sparse, full-precision table. The analysis window is unchanged.
- `--rans` stores the quantized codes using range asymmetric numeral systems (rANS) with a 4,096-slot frequency table for each matrix that benefits from compression. This step preserves the codes exactly. Quantization itself is lossy. The loader decodes weights once at initialization and also accepts the earlier bit-plane, int8 and full-precision formats.
- Depthwise convolution batch normalization is folded into the convolution weights and biases.
- Subsampling convolution layouts are pre-transposed for contiguous Rust SIMD inner products. The general English conversions retain NVIDIA's original parameters apart from these transformations.

## Nano and Large

### Nano

The `australian` feature (Nano, originally Australian Talk) embeds one acoustic model, `conformer_au.bin` (8,377,852 bytes). It adapts NVIDIA's Conformer checkpoint (CC BY 4.0, credited above). The export chooses the quantisation step of each encoder projection row for error and storage cost, then applies rANS compression. A first conversational pass tuned the layer normalisation parameters, biases and CTC output projection. The latest pass also trained the encoder matrices with their deployed rounding steps. The training started from an earlier adaptation to read speech.

Sources used for this adaptation are listed below. The CC BY 4.0 sources are covered by the [Creative Commons Attribution 4.0 International licence](https://creativecommons.org/licenses/by/4.0/). Keep these credits with any copy of the Australian weights or WASM.

- Australian read speech from Wang, Song and Jha's [GLOBE](https://huggingface.co/datasets/MushanW/GLOBE) (CC0-1.0) and audiobook excerpts from Vassil Panayotov et al.'s [Mini LibriSpeech train-clean-5](https://www.openslr.org/31/) (CC BY 4.0). Both contributed to the earlier adaptation and were replayed during conversational training.
- [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/corpus/), Carletta et al., [Edinburgh CSTR headset release](https://huggingface.co/datasets/edinburghcstr/ami) (CC BY 4.0). Selected training clips and normalised the transcripts, retaining hesitations.
- [MInDS-14](https://huggingface.co/datasets/PolyAI/minds14), Gerz et al. (2021), PolyAI (CC BY 4.0). Selected 174 Australian English enquiries across two training rounds, transcribed them again to include repetitions and hesitations, and resampled them from 8 to 16 kHz.
- [Gridspace-Stanford HarperValleyBank](https://github.com/cricketclub/gridspace-stanford-harper-valley/tree/0bd721e877c4a85d8c13ff837e68661ea6200a98), Wu et al. (CC BY 4.0). Selected and cut 4,600 role-played English call segments, using the corrected human transcripts and resampling from 8 to 16 kHz. The development speakers are separate.
- [Australian English Speech](https://huggingface.co/datasets/ablmontazer/australian-english-speech) curated by ablmontazer from LibriVox volunteers (CC0-1.0). Selected 24 clips from readers Algy Pug and Daniel Gosson, checked the words by ear, and resampled them from 24 to 16 kHz. A further 2,000 real Australian GLOBE readings were added from 60 new speakers.
- Synthetic Australian prompts generated locally with [Data Craftsman Australia's en_AU-librivox-medium](https://huggingface.co/DataCraftsmanAustralia/piper-en_AU-librivox-medium), based on Jenny by Dioco (CC BY 4.0). See [voice and reader credits](https://huggingface.co/DataCraftsmanAustralia/piper-en_AU-librivox-medium/blob/main/ATTRIBUTION.md). The synthesiser and its training recordings are separate from the recogniser.

### Additional sources for Australian Talk

- Bundaberg Regional Council, [Bundaberg Now](https://www.brcnow.bundaberg.qld.gov.au/about/), Adele Bennett, Dana Maggacis and Michael Gorey, 2020–22, [podcast feed](https://feeds.buzzsprout.com/1104665.rss) (CC BY 4.0). We aligned the published transcripts with the recordings, resampled and cut the audio, normalised spelling and punctuation, inferred omitted repetitions and hesitations and checked selected excerpts by ear. The first 40 training episodes contributed 4,045 excerpts. A separate pass added 16 colloquial excerpts.
- Xinjian Li et al., ASRU 2023, ESPnet [YODAS2.1](https://huggingface.co/datasets/espnet/yodas2.1) (CC BY 4.0 collection, original audio under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)). We resampled the audio, selected excerpts with aligned automatic captions, filtered the host in the podcast and normalised text. The collection IDs and creators follow.
  - en100 kEbDxLHTLk0, Australian National University, [Australian resilience re visited](https://www.anu.edu.au/events/all-videos?page=1), chaired by Kate Henne.
  - en100 u31P6fcNrGY, Royal Society of Victoria, [Dr Ashleigh Hood's Phillip Law lecture](https://www.rsv.org.au/articles/life-on-earth).
  - en100 Bd5ez2iZwpE, Dr Melissa Bond, University of South Australia, systematic and rapid reviews webinar with Q&A. Uploader unspecified.
  - en100 9RsNG7jnjxI, Microsoft Learn Live [Hybrid Infrastructure Study Hall 2](https://learn.microsoft.com/en-us/shows/learn-live/hybrid-study-hall-ep02-manage-hybrid-workloads-azure-arc), Orin Thomas, Sonia Cuff and Eric Kamor.
  - en101 D7nKnmWQQYE, [Plant Yourself 439](https://plantyourself.com/the-queens-gambit-the-heros-journey-veganism-and-exercise-tyson-yunkaporta-on-pyp-439/), Howard Jacobson interviewing Tyson Yunkaporta.
- Additional training clips from the GLOBE, AMI, MInDS-14 and Australian English Speech collections listed above. We added 7,217 Australian readings, 7,920 mixed-accent meeting clips, 191 Australian banking enquiries and 375 LibriVox clips from Ophelia Darcy, Kirsty Leishman, Algy Pug, Daniel Gosson, Magdalena and Lucy Burgoyne. Selection included aligned automatic labels, transcript corrections and 16 kHz resampling.
- The 226,816-byte `speech_prior.bin` ranks wordpiece alternatives from the acoustic decoder. Training used normalised transcripts from the training splits and synthetic prompts listed above, the spoken portion of Adam Smith and Pam Peters' [ICE-AUS](https://doi.org/10.25949/24769173.v1) (CC BY 4.0), and Google's [Taskmaster 1 spoken dialogues](https://github.com/google-research-datasets/Taskmaster/tree/master/TM-1-2019) and [Taskmaster 2](https://github.com/google-research-datasets/Taskmaster/tree/master/TM-2-2020) by Bill Byrne et al. (CC BY 4.0). No recording from these last three text sources was used. The Australian module also carries the 277,660-byte `au_context.bin`, a subset of the English context scores below with 46,000 pairs and 8,000 triples.

The [AppTek benchmark](../docs/playground.md#word-error-rates) was used only for evaluation. The distribution contains no AppTek recordings or reference texts.

### Large

The `australian-mates` feature (Large, originally Australian Mates) embeds `conformer_au_mates.bin` (16,240,425 bytes). All 16 encoder blocks use 1,152-wide feed-forward layers with INT8 projections trained with simulated quantisation. The decoder uses the full `english_context.bin` and two 712,704-byte INT8 recurrent language models, `everyday_forward.bin` and `everyday_reverse.bin`. They score alternatives from left to right and right to left. An additional check at slightly faster and slower speaking rates helps resolve some uncertain phrases.

Large builds on the earlier Australian adaptations. The papers, programmes and datasets below are part of the attribution record. The development names describe successive training stages. The two released playground models are Nano and Large.

- [Additional interview and public speech credits](../docs/dialogue-credits.md#additional-australian-interview-recordings) cover the wider encoder’s early training.
- [Dialogue](../docs/dialogue-credits.md) added 40 NSW oral histories, captioned speech, meetings and service calls.
- [Everyday](../docs/modern-credits.md) added contemporary interviews, discussions and enquiries, radio text and a sampled word-error objective. Large retains both of its language models.
- [Local](../docs/local-credits.md) documents additional oral history, Australian company Q&A and meeting material. Large reused selected recordings and the speaking-rate check.
- [Mates](../docs/mates-credits.md) documents podcast turns, regional interviews and two experiments excluded from the final weights. The selected update used 1,882 new clips totalling 2 hours 56 minutes, plus replay of earlier training material. The acoustic weights combine this update and Everyday in equal proportions.

Keep the linked credits and the earlier model attributions with copies of Large. The checked-in weights are sufficient to build each module. The repository excludes the additional training recordings, preparation caches and intermediate checkpoints.

## Regenerating the original general English exports

These commands produce the original conversions. Rebuilding the adapted browser modules uses the additional checked-in weights and `npm run build:playground`.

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

The default `speaker-separation` feature embeds three networks trained for this project. The training datasets are licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Keep these credits with distributions.

| Model | Purpose | Parameters | Bytes |
|---|---|---:|---:|
| `speaker_mask.bin` | Estimate each speaker's share of the mixture | 329,056 | 222,916 |
| `voice_filter.bin` | Match a voice and detect overlap | 74,881 | 51,879 |
| `speaker_contrast.bin` | Resolve competing estimates across the full spectrum and within individual bands | 129,400 | 86,485 |

- Pete Warden, [Speech Commands v0.02](https://storage.googleapis.com/download.tensorflow.org/data/speech_commands_v0.02.tar.gz), [dataset paper](https://arxiv.org/abs/1804.03209). The training recipe excludes speakers in the validation and test lists and uses 1,849 remaining speakers with enough audio.
- Vassil Panayotov et al., [Mini LibriSpeech, OpenSLR 31](https://www.openslr.org/31/), `train-clean-5.tar.gz`, 28 speakers.
- Vassil Panayotov et al., [LibriSpeech, OpenSLR 12](https://www.openslr.org/12/), `train-clean-100.tar.gz`, 251 speakers, for the two final joint training runs. The separate LibriSpeech `test-clean` set is used for evaluation.

The preparation tool groups mono recordings by speaker. Training mixes two different speakers at varying levels and speeds, with a separate reference from the target speaker. It also includes unmixed speech from each speaker. The network learns a soft magnitude mask from 512-sample windows of 16 kHz audio with 50% overlap. The exporter stores matrix weights at 6 bits per value with a scale per output row. Biases and normalization parameters use floating point. Training is independent of the user's enrolment audio.

The separator's second training stage freezes the encoder so the original 96-value speaker references still work. It trains the decoder to predict both voices from the same mixture. Of the normalized pairs, 36% keep equal gain. Both inference rounds estimate local foreground and background references from complementary masks. For each reference, 25% comes from unmasked frames weighted toward moments where that speaker dominates. The mask combines the fixed reference logits, 40% of the local foreground logits and the negative background logits. These estimates reuse the same weights and never update a manually enrolled profile.

The separate voice matcher uses the same spectrum, centres log magnitudes over time and pools the mean and standard deviation of its hidden features. Its outputs are a 64-value normalized voice vector and an overlap score. Automatic mode combines this with the acoustic profile to group solo windows across pauses. It averages references from the leading group by duration. The summaries are private to one file or stream and are never exported.

Normal builds use the checked-in weights. The following commands describe the earlier separator training stages. The subsequent spectral augmentation, reader training and calibration experiments are documented below but their scripts are outside this release. For the earlier stages, install Python, NumPy, soundfile, PyYAML and CUDA PyTorch supporting BF16, TF32, fused AdamW and CUDA graphs. Unpack Speech Commands in `data/speech_commands_full` and save the Mini LibriSpeech archive in `data/`. Prepare the NVIDIA checkpoint in `extracted` as described above. Allow about 15 GB of temporary disk space for both audio caches. The last stage keeps the training audio on the GPU. Run these commands from the repository root.

```sh
python tools/prepare_separator.py --commands data/speech_commands_full --libri data/train-clean-5.tar.gz --out target/sepdata
python tools/train_separator.py --data target/sepdata --out target/separator
python tools/finetune_separator.py --data target/sepdata --checkpoint target/separator/final.pt --out target/fine --steps 19000
python tools/train_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --out target/contrast
python tools/export_conformer.py extracted target/teacher.bin
python tools/finetune_contrast.py --data target/sepdata --checkpoint target/fine/final.pt --head target/contrast/final.pt --teacher target/teacher.bin --out target/refined
python tools/finetune_contrast.py --subbands --data target/sepdata --checkpoint target/fine/final.pt --head target/refined/final.pt --teacher target/teacher.bin --out target/bands
python tools/finetune_joint.py --data target/sepdata --checkpoint target/fine/final.pt --head target/bands/final.pt --teacher target/teacher.bin --out target/joint
python tools/train_voice.py --data target/sepdata --out target/verifier --steps 32000
python tools/export_separator.py target/verifier/final.pt models/voice_filter.bin --bits 6 --rans
```

The base separator uses 40,000 updates. Each training stage begins with six additional warmup steps. GPU arithmetic can vary by hardware and PyTorch version. The preparation script checks input and PCM digests.

The [contrast network](https://github.com/f2i-com/stt/blob/main/tools/train_contrast.py) learns a correction to the difference between two independent mask predictions. The separator stays frozen. For 40% of pairs, the competing voice comes from the closest other training speakers, ranked by the average of five acoustic embeddings per speaker. The remaining pairs are random. Each voice supplies a separate reference clip.

Training starts with 26,000 updates using 128-frame clips. Another 16,000 updates use 224 frames, partial overlaps and occasional mismatched second references to represent changes of speaker. This stage also measures the difference between the recovered and clean speech in the recogniser's mel bands. The script reads the filterbank from `conformer_small_compact.bin`. The `--rans` export compresses the six-bit matrices without changing the decoded values.

The [next 10,000 updates](https://github.com/f2i-com/stt/blob/main/tools/finetune_contrast.py) add a fifth temporal layer and 256 inputs describing changes in spectral magnitude. The new weights start at zero on the additional inputs and residual branch. This stage uses 160-frame clips and draws a nearby voice for 55% of pairs. Both speakers usually have equal gain before cropping. A frozen, full-precision Conformer compares the clean and recovered audio at encoder blocks 2, 5 and 8. The contrast network learns to preserve sounds that affect recognition even when the two speakers have similar features. The full-precision Conformer is used only in training.

The next 10,500 updates train the full-band prediction and a shared subband correction together. The subband network follows 16 frequency bins at a time, with eight neighbouring bins of context on either side. It reads both the centred spectrum and the full-band mask logits. Its four temporal layers have 24 channels and dilations of 1, 2, 4 and 1. The output starts at zero so the first prediction matches the earlier model. This stage draws a nearby voice for 60% of pairs and increases the weight of the recognition loss from 10 to 13.

The next [14,000 updates](https://github.com/f2i-com/stt/blob/main/tools/finetune_joint.py) train the mask decoder and the contrast network together. The sampler chooses an acoustically nearby training speaker for 58% of pairs and keeps equal gain for 60% before cropping. Some mixtures have only partial overlap or a mismatched second reference. A second task estimates the competing voice from the sound left over after masking the foreground. The frozen recogniser scores one of the two reconstructions per pair. This teaches the separator to preserve sounds needed for transcription even when only the target speaker has enrolled.

The next 12,000 updates augment training audio with spectral variation. The sampler selects nearby speakers for 68% of pairs and keeps equal gain for 65% before cropping. Each speaker and the shared microphone can have a different smooth frequency response. Each voice keeps its response across speech and reference clips. The training code restores each clip's original energy after filtering, so a difference in volume cannot identify the target. This stage also increases the recognition loss weight from 16 to 30. The recogniser and speaker encoder stay frozen.

Two reader training runs start from the same augmented checkpoints. Each batch draws 28 pairs from `train-clean-100` and four from Speech Commands. For 72% of pairs the competing voice comes from the 24 nearest training speakers in the same corpus. The rest use a random other speaker. The sampler keeps equal gain for 70% of pairs before cropping, applies each frequency response with 72% probability and raises the recognition loss weight to 32. The first mask also helps decide whether to accept, reject or separate a turn. The first run uses 8,000 updates to preserve these decisions. A frozen copy of the previous decoder scores the same mixtures and single-speaker clips. The loss penalises changes in mask logits using smooth L1 with weights of 80 for mixed speech and 40 for a single speaker paired with the other reference. The voice matcher and speaker encoder remain frozen.

The second run uses 12,000 updates with a peak learning rate of 0.00022. It omits the penalty on mask changes so the decoder can adapt to overlapping voices. This helps recover words but makes the estimated share of the target unreliable when that voice is absent.

The calibration step fixes the contrast network from the second run and updates only its mask decoder for 5,000 steps. Each batch contains 16 pairs from Speech Commands and 32 from `train-clean-5`. About 20% of examples have only the target speaking, 20% have only the other voice and 60% have both. Some target references include part of the competing voice. The first run supplies the target share of spectral magnitude in each 64 ms window. The loss also penalises changes to the second run’s joint prediction, individual target mask and difference between the two masks. The packaged model uses this calibrated decoder and the second run’s contrast network. Neither training reference model is needed at runtime.

The final export stores scales, biases and normalisation parameters in binary16. The matrices retain six-bit quantisation. For the mask network, the export limits this change to the decoder and its input projection. The speaker encoder stays frozen and retains its original precision so saved enrolments still work.

## English context scores (`english_context.bin`)

The `context-model` feature embeds 529,536 bytes derived from the public-domain [LibriSpeech language model resources on OpenSLR 11](https://www.openslr.org/11/) by Vassil Panayotov, Daniel Povey and Sanjeev Khudanpur. The source is `3-gram.pruned.3e-7.arpa.gz`. Its text statistics help choose between acoustically similar words in a phrase.

The exporter keeps 32,768 words, 100,000 two-word sequences and 24,000 three-word sequences. A bitset links 30,588 shared words to the spelling index. The remaining 2,180 have full fingerprints. Pairs are grouped by their first word, triples by their first pair. For each group the index stores a boundary bit followed by one zero per row, with offsets every 64 groups. The decoder searches the remaining 16-bit word IDs in place. Scores and backoff weights use steps of 1/16 of a base-10 log unit.

The 289,536 scores and backoff weights fit in six bits each after subtracting a fixed offset of 32 from unigram costs. The lookup reads the low four bits and high two bits directly from the model. This preserves the previous quantized scores exactly.

Generate the spelling index first. Then run `python tools/export_language_model.py`, or add `--source path/to/3-gram.pruned.3e-7.arpa.gz` to use a local copy. The script checks the SHA-256 digests of both inputs. Normal builds and inference run offline.

## English spelling index (`english_words.bin`)

The default `enhanced-decoding` feature embeds a 219,680-byte index derived from [Lists of the most frequently used (top) English words](https://github.com/david47k/top-english-wordlists) by **david47k**, based on [Google Books Ngrams](https://books.google.com/ngrams), under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). Keep this attribution with distributions that include the index. The standalone WASM includes the credit in its embedded JS.

The exporter selects lowercase ASCII alphabetic entries from the 100,000-word list and stores 97,592 sorted 32-bit FNV-1a fingerprints. The high 16 bits select a group in the same prefix index used for context. The low 16 bits are stored in sorted order within each group. A hash collision can make an unseen spelling look familiar. This index only helps select among similar acoustic predictions. It does not limit the model to those words.

To regenerate the index, run `python tools/export_vocabulary.py`. It downloads the pinned list, verifies the SHA-256 checksum and writes `models/english_words.bin`. Normal builds use the checked-in file offline.
