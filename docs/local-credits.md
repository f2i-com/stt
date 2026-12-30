# Australian Local sources and changes

Keep these credits with the [Everyday sources](modern-credits.md), [Dialogue sources](dialogue-credits.md), [earlier training sources](dialogue-credits.md#earlier-training-of-the-wider-encoder) and model credits from the earlier versions. No endorsement by an organisation, speaker or transcriber is implied. No source recordings or interview transcripts are bundled in the recogniser. The existing sample is credited separately.

## Additional New South Wales excerpts

The [original oral history attributions](dialogue-credits.md) give full names, sources and licences for all 40 interviews. These are new **audio intervals from the same interviews**. The earlier language models have already seen some of the Sydney text.

- Chambers, Liston and Wieneke, University of Western Sydney, [From Farms to Freeways](https://doi.org/10.4225/35/555d661071c76), [CC BY 3.0 Australia](https://creativecommons.org/licenses/by/3.0/au/). All 34 interviews, 3,662 extra excerpts with 14,013 words.
- Andy Macqueen, [Blue Gum Forest Oral History Project](dialogue-credits.md#blue-gum-forest-oral-history-project), Blue Mountains Library, 1994. Six interviews, 967 extra excerpts with 5,344 words. Preserve the original [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) terms, including ShareAlike for adapted excerpts and labels.

The preparation tool resampled these interviews to 16 kHz mono, selected matching pauses and excluded every previously trained interval. It uses only contiguous sequences of human transcript words. Earlier acoustic predictions locate the words and reject mismatches. They supply no new labels. We removed editorial cues and normalised case and punctuation. We skipped the opening two minutes, the end of each recording, known damaged sections and likely personal introductions. These transcripts are edited and often omit filled pauses. Selection favours audio that already matched well.

## Australian company question and answer sessions

Miguel Del Rio, Corey Miller, Jan Profant, Jennifer Drexler-Fox, Quinn McNamara,
Nishchal Bhandari, Natalie Delworth, Ilya Pirkin, Miguel Jetté, Shipra Chandra,
Peter Ha and Ryan Westerman (2023). [Accents in Speech Recognition through the
Lens of a World Englishes Evaluation Set](https://czasopisma.uni.lodz.pl/research/article/view/21579).
Rev.com, [Earnings-22 source data](https://github.com/revdotcom/speech-datasets/tree/c05ab6fd8b4b627d123c922a22a39e993dd37635/earnings22),
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Preserve attribution
and ShareAlike on adaptations, including these derived training clips and labels.

The [authors](https://arxiv.org/pdf/2203.15591#page=2) describe human verbatim
transcription with separate graders. We used the original verbatim transcript rows
and audio, selected Q&A including some read-out questions, and excluded opening
presentations. We converted the audio to 16 kHz mono, located pause boundaries
with Australian Everyday, normalised punctuation, lowercased, expanded simple
numbers and dropped marked partial words. The words and hesitations come
from the human transcripts. No model predictions were added as labels.

Country is based on the issuer's ticker. Some callers may have international
accents. Company calls contain technical language and do not represent casual
banter or prove geographic coverage. Four calls are used in training. This
model cannot report the complete Earnings-22 as an independent benchmark.
The Studio does not include the source calls or transcripts.

All five calls were screened for alignment feasibility using Everyday. We then
reserved the lowest numbered call, 4481952 (CAHPF), for evaluation in full.
It was excluded from training and development, although that initial screening
means this check was not blind. Its first
two consecutive analyst Q&As include all speech from 1,363.775 to 1,919.975
seconds. These five adjacent excerpts use gaps between Rev's timestamped
speaker turns. We scored every excerpt without model-based filtering or corrections.
The original verbatim words are retained, with numbers expanded, marked
partial words and inaudible tags removed and all fillers scored.

| Recording | Ticker | Clips | Seconds | Words | Hesitations |
|---|---|---:|---:|---:|---:|
| 4482383 | PBTHF | 124 | 987.86 | 3089 | 111 |
| 4482968 | ELKMF | 38 | 283.23 | 730 | 63 |
| 4482976 | SYAAF | 86 | 609.34 | 1507 | 102 |
| 4482983 | PILBF | 121 | 791.40 | 1933 | 95 |

## Australian speaker in the AMI Meeting Corpus

Jean Carletta et al., *The AMI Meeting Corpus: A Pre-announcement*, MLMI 2005.
AMI Consortium and University of Edinburgh, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
[Headset recordings](https://huggingface.co/datasets/edinburghcstr/ami/tree/46f28f2503e2ec48f8867a84eef356c70476beab/ihm)
and [AMI manual annotations 1.6.2](https://huggingface.co/datasets/FluidInference/ami-corpus-mirror) via Fluid Inference.

309 additional clips, 1,046.49 seconds and 2,679 words, including 50 hesitations. These are individual turns from one project manager in four
simulated design meetings, ES2006a–d, in Edinburgh in January 2005.
The [participant metadata](https://groups.inf.ed.ac.uk/ami/corpus/participantids.shtml)
list English as the native language and Australia as the main region. They do
not identify an Australian state. The same speaker contributed 153
different clips in previous training. All earlier spans were excluded.

The [human word transcripts](https://groups.inf.ed.ac.uk/ami/corpus/transcription.shtml)
include repetitions and hesitations. We selected existing headset segments,
matched words by time, omitted utterances with marked word fragments,
lowercased and normalised punctuation and mapped mm-hmm to mhm. No machine
transcripts were used. No source audio or transcripts ship with the Studio.

## Regional and national broadcast text experiment

Licensed from the Commonwealth of Australia under a Creative Commons Attribution 4.0 International Licence.
The Commonwealth of Australia does not necessarily endorse the content of this publication.

[Prime Minister and Cabinet archive](https://pmtranscripts.pmc.gov.au/), [archive terms](https://pmtranscripts.pmc.gov.au/copyright), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), [Tim Sherratt, GLAM Workbench mirror](https://github.com/GLAM-Workbench/pm-transcripts-data/tree/4e2409546a80bd1fafb67416d8245d6bc9bc5987).

From 1,676 interview records dated 2016–2026, we selected 61,947 short or conversational passages with 468,567 words. These are edited interview records for **language modelling only**. The archive does not certify a transcription method for each record. The experiment uses no broadcast audio and establishes no regional accents. Speakers include national political figures as well as local interviewers. We extracted labelled turns, filtered out contact details, duplicate text, production cues and marked exclusions, then normalised case and punctuation. The working records retained the original document ID and date for each selected line.

## Evaluation

[AppTek Call Center Dialogues](https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues) was used solely for evaluation and analysis. The normalisation and segmentation are described in the [evaluation protocol](playground.md#word-error-rates). The additional company Q&A evaluation used excerpts from one held-out source call as described above. Its recordings were never presented for training. The other diagnostic sets retain their previous attributions.
