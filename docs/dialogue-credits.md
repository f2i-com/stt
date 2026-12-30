# Australian Dialogue sources and credits

Keep these credits together with the [training history](playground.md#model-credits) and model credits. The website archive includes `model-credits.md` at its root. The source tree has them in `models/README.md`.

The additions below were used offline. The browser bundle contains the trained weights. It does not distribute the interview recordings or their transcripts. The underlying NVIDIA model and previously used datasets retain their respective terms. Credit to the project teams does not imply endorsement.

For the Blue Gum Forest material, preserve the attribution and [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) terms below, including ShareAlike for adaptations. This includes the derived training excerpts. No change to the licence of the host software is intended.

## From Farms to Freeways

Chambers, Deborah, Liston, Carol and Wieneke, Christine (2015). [Interview material from Western Sydney women’s oral history project, *From farms to freeways, Women’s memories of Western Sydney*](https://doi.org/10.4225/35/555d661071c76). Copyright University of Western Sydney. [Archive record and rights](https://research-data.westernsydney.edu.au/published/31f45ab0519411ecb15399911543e199/) under [CC BY 3.0 Australia](https://creativecommons.org/licenses/by/3.0/au/).

The 34 interviews concern Blacktown and Penrith. We joined audio parts, resampled to 16 kHz mono and matched the human transcripts to the audio. The previous acoustic network located matching spans. We kept complete matching excerpts, skipped opening material, removed formatting and normalised case and punctuation. No model-generated words or filler restoration were used for this source. The text models also used longer passages with headings and introductory material filtered out.

## Blue Gum Forest Oral History Project

Interviews recorded by Andy Macqueen in 1994, Blue Mountains Library, New South Wales, Australia.
Recordings and transcripts are attributed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The same licence applies to the adapted interview clips and their labels.

Each PDF credits the transcriber on the title page and links to the licence on the final page. Audio was resampled to mono 16 kHz, aligned and excerpted for speech recognition training. Text was lowercased, with speaker labels, punctuation and editorial notes removed. Clips near damaged audio frames were excluded. The transcripts have some editorial changes and omit some hesitations. An acoustic model selected matching spans. No words were supplied by the model.

- [Interview with Ron and Olive Campagnoni](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017501/0) ([transcript by Jan Webster](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017501/1)), 279 clips totalling 31.2 minutes.
- [Interview with John and Laurie Wood](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017503/0) ([transcript by Philippa Coleman](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017503/1)), 178 clips totalling 13.8 minutes.
- [Interview with Joe Turner](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017504/0) ([transcript by Kerry Kirk](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017504/1)), 282 clips totalling 22.6 minutes.
- [Interview with Lewis Hodgkinson](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017505/0) ([transcript by Aine Gliddon and Andy Macqueen](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017505/1)), 337 clips totalling 28.6 minutes.
- [Interview with Ray Bean](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017506/0) ([transcript by Erica Gray](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017506/1)), 130 clips totalling 8.6 minutes.
- [Interview with Jack Watson](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017507/0) ([transcript by Andy Macqueen](https://library.bmcc.nsw.gov.au/client/en_AU/search/asset/1017507/1)), 90 clips totalling 8.2 minutes.

## Supplementary Australian creator captions

These are training sources only. Xinjian Li et al., [YODAS](https://arxiv.org/abs/2406.00899), ASRU 2023, via [ESPnet YODAS2.1](https://huggingface.co/datasets/espnet/yodas2.1/tree/1b8ee741784192802c676d3a168eb5f6bbda5059), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The collection identifies the original content as [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/). The identifiers below are YODAS recording IDs. Titles, interviewees and captioners are credited where supplied or identifiable. The dataset omits channel names and original video IDs.

| Batch | YODAS subset, shard, recording | Source |
| --- | --- | --- |
| au_verbatim_chat | en003, 0, `5Bh46fe2LTY` | Riverland AgTech panel Q&A with Ben Wiblin, Brett Proud, David Zadow and other panellists. Captions credited to ES Media (esmedia.com.au). |
| au_verbatim_extra | en003, 31, `ddYd7gM90du` | South Australian webinar on COVID-19 and Aboriginal communities with Premier Steven Marshall, Klynton and other speakers. |
| au_verbatim_extra | en005, 12, `efflPMLN5VY` | Parlour and Monash University, [Light at the End of the Tunnel, Open Mic](https://parlour.org.au/parlour-live/light-at-the-end-of-the-tunnel/open-mic/), introduced by Naomi Stead. |
| au_verbatim_extra | en002, 24, `9v5GLHn2EBU` | Libraries Australia, second virtual town hall, introduced by Monika Szunejko. |
| au_verbatim_extra | en002, 47, `fKA7SevjPb8` | [PIRSA AgTech](https://pir.sa.gov.au/regions-and-support/programs-and-initiatives/agtech) forum on farm business performance, Chris Scheid of ProAdvice. Captions credited to ES Media. |
| au_verbatim_extra | en005, 9, `ddxen-iLrWo` | WizardTim, [ZFS Disk Failure and Recovery](https://www.youtube.com/watch?v=DpSCvqqJvsw), [manual en-AU captions](https://github.com/WizardTim/WizardTim-captions/blob/main/WT-YT-V-5/en-AU.vtt), CC BY 4.0. Intro scene excluded. |
| au_verbatim_extra | en001, 97, `qUt0aghM7ng` | WizardTim, [Teardown & Cleaning a Laser Dust Sensor PMS7003 After 2 Years](https://www.youtube.com/watch?v=QgO0iWpK7Ho), [manual en-AU captions](https://github.com/WizardTim/WizardTim-captions/blob/main/WT-YT-V-3/en-AU.vtt), CC BY 4.0. |
| au_verbatim_slang | en002, 25, `9E6okz_zGgu` | Australian English A-to-Z vocabulary lesson and acted examples. The speaker introduces the topic as his favourite Aussie lingo. Creator name absent from the supplied metadata. |

Changes include 16 kHz resampling, segmentation, text normalisation, removal of speaker tags and rejection of mismatches using the earlier acoustic model. The extra batch also rejects likely omissions of high-confidence hesitation words. The slang batch uses 34 selected clips checked by ear and includes small transcription corrections. The recogniser supplied no training words or restored fillers. Caption provenance varies. Some speakers give prepared talks or act out example phrases, accents vary and captioning may omit hesitations. These batches cannot measure conversational accuracy. No recordings from these sources are included in the Studio and no endorsement is implied.

## Australian interview text

2,103 interviews from 1997–2015, 121,014 distinct excerpts and 1,638,225 words. Used for offline language modelling only.

Licensed from the Commonwealth of Australia under a Creative Commons Attribution 4.0 International Licence.
The Commonwealth of Australia does not necessarily endorse the content of this publication.

- [Prime Minister and Cabinet archive](https://pmtranscripts.pmc.gov.au) and [terms](https://pmtranscripts.pmc.gov.au/copyright)
- [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
- [Tim Sherratt, GLAM Workbench archive mirror](https://github.com/wragge/pm-transcripts-data/tree/4e2409546a80bd1fafb67416d8245d6bc9bc5987)

These are edited interview records published by the Commonwealth. They predate modern
machine caption datasets and include marked speaker turns and editorial cues.
The archive does not certify the transcription method of each item. Hesitations may be
omitted. Use them as text only. No duration or audio training hours are implied.

Selected speaker-attributed interview extracts, removed speaker tags, filtered likely
contact details, duplicate lines and production notes, and normalised casing and punctuation.
The local text-lines.tsv maps line number to release date and original transcript URL.
The only inputs are archived government XML records. No evaluation data were used.

## Additional human-labelled calls and meetings

- [HarperValleyBank](https://github.com/cricketclub/gridspace-stanford-harper-valley/tree/0bd721e877c4a85d8c13ff837e68661ea6200a98), Wu et al., Gridspace and Stanford. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Selected 371 additional human-transcribed segments from training speakers, normalised labels and resampled audio from 8 kHz.
- [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/corpus/), Carletta et al., via the [Edinburgh CSTR distribution](https://huggingface.co/datasets/edinburghcstr/ami). [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Selected 9,549 additional English training segments, excluded development speakers, removed duplicate transcript lines and normalised punctuation and case. The extra calls and meetings supplement hesitation labels. Neither source counts towards Australian hours.
- [AppTek Call Center Dialogues](https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues), Australian subset, used for evaluation only. No training, model selection, hints or redistribution of the calls.

## Earlier training of the wider encoder

The recognition model is a modified version of NVIDIA’s [English Conformer CTC Small](https://huggingface.co/nvidia/stt_en_conformer_ctc_small). Keep the accompanying model and sample credits, including earlier training sources, with distributions. The additional read-dialogue clips are from LibriVox volunteers via [ablmontazer’s Australian English Speech](https://huggingface.co/datasets/ablmontazer/australian-english-speech), CC0. We resampled the recordings, selected excerpts and revised some labels. The [AppTek benchmark](https://huggingface.co/datasets/apptek-com/apptek_callcenter_dialogues) is used solely for evaluation and analysis. The bundle contains no AppTek recordings or transcripts.

### Additional Australian interview recordings

These three podcast series contributed excerpts for training under [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/). The engine runs locally. This distribution includes no podcast recordings or full transcripts. The publishers and speakers do not endorse this software.

* © Commonwealth of Australia. Source: based on Productivity Commission data. [The ProdCast](https://www.pc.gov.au/media-speeches/the-prodcast/), hosted by Richard Aedy, 15 episodes, 2025–26. [Copyright and attribution](https://www.pc.gov.au/copyright/).
* © Copyright State of Victoria (Victorian Academy of Teaching and Leadership). [Academy podcasts](https://www.academy.vic.gov.au/resources/collections/podcasts), 14 episodes. [Copyright and attribution](https://www.academy.vic.gov.au/copyright).
* Bundaberg Regional Council, [Bundaberg Now](https://feeds.buzzsprout.com/1104665.rss), 18 additional episodes, 2020–21. Episode pages by Adele Bennett, Dana Maggacis and Beau Jackson. [Copyright and reuse](https://www.brcnow.bundaberg.qld.gov.au/about/).

The preparation script resampled the recordings, selected short sections of speech, aligned words and filtered automatically generated transcripts for agreement between two recognisers. It retained some high-confidence repetitions and hesitations absent from one recogniser. The transcripts may still contain errors. Conversations include interviews, some prepared material, local reporting and speakers with varied accents. These clips are for training only.

The alignment pass used the earlier Australian Voices model. A second pass used [Telegram TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) on seven interviews and [Meta Wav2Vec2 Base 960h](https://huggingface.co/facebook/wav2vec2-base-960h) on the remainder. Neither of those additional recognisers is required in the browser.

### Additional Australian public speech

The Australian training mix includes clips derived from the [ESPnet YODAS2.1 collection](https://huggingface.co/datasets/espnet/yodas2.1), Xinjian Li, Shinnosuke Takamichi, Takaaki Saeki, William Chen, Sayaka Shiota and Shinji Watanabe, *YODAS: YouTube-Oriented Dataset for Audio and Speech*, ASRU 2023. The dataset card specifies [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) for the collection and [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) for the underlying materials.

The table identifies the original presenters, organisations or programmes to the extent identifiable from introductions and programme listings. The source keys refer to the [pinned collection](https://huggingface.co/datasets/espnet/yodas2.1/tree/1b8ee741784192802c676d3a168eb5f6bbda5059/data). Its per-recording metadata supplies internal IDs and captions without uploader attribution or original URLs. Programme links help identify the material. The audio came from YODAS.

| YODAS source | Programme or contributors |
| --- | --- |
| en100 / 166 / `mmFa24wQ-Qc` | Australian farming and food enterprise panel about adapting during COVID-19, with Open Food Network Australia and Foodprint Melbourne |
| en100 / 230 / `wwGhkldTZzc` | [Open Food Network Australia](https://about.openfoodnetwork.org.au/resources/webinars/), panel with Food Connect Brisbane |
| en101 / 276 / `H6c5ILKxVyo` | Australian National University Energy Change Institute, [Digging deeper into the Technology Investment Roadmap](https://physics.anu.edu.au/news_events/?EventID=1152) |
| en101 / 317 / `N5_tiKRhljg` | Greater Sydney Local Land Services speaker, webinar and audience questions |
| en102 / 47 / `jEPWu3-vRYc` | The Sam Panetta Show, episode 60, interview with Michael about commercial property on Sydney’s Northern Beaches |
| en101 / 9 / `87Vwk1YfaT0` | Western Australian grain growers’ webinar with Steve and Jo |
| en101 / 105 / `lEmpvfNAMNA` | Australian National University Energy Change Institute, [Developments in community-based battery storage](https://physics.anu.edu.au/news_events/?EventID=1121) |
| en100 / 462 / `1s2DcAKGOEk` | National Archives of Australia, 2015 Constitution Day speakers’ forum with Paul Barclay |
| en104 / 156 / `I1r-ekVP9wu` | Australian Charities and Not-for-profits Commission, webinar about the [Australian Charities Report 2015](https://www.acnc.gov.au/tools/reports/australian-charities-report-2015) |
| en103 / 326 / `YQH0JjwYAaI` | Australian Strategic Policy Institute, [Lessons in Leadership with Joel Fitzgibbon](https://www.youtube.com/watch?v=-ce0RZCWEwQ) |
| en103 / 471 / `kZS_KDdz-zk` | Australian National University Crawford Australian Leadership Forum, discussion about young people during the pandemic |
| en103 / 451 / `hiIQCno6_r0` | Public street conversations about animal welfare in Adelaide, original uploader unspecified |
| en104 / 80 / `ZgBBgO8feA8` | Avril Duck and Aaron Lee discussing *True Friends* |
| en102 / 437 / `9u9m3jb3F_U` | Brisbane guest on a video-production business interview, original uploader unspecified |
| en105 / 407 / `pWId98_wYiY` | Geelong-area farmer and consultant discussing decision making, original uploader unspecified |
| en105 / 205 / `WPxIi0ZO5_c` | Australian National University School of Cybernetics, [Provocations with Peter Greste](https://cybernetics.anu.edu.au/news/2022/10/02/event-provocations/) |

The preparation script resamples to 16 kHz, aligns and filters automatic captions with an earlier acoustic model, restores some high-confidence hesitations and extracts short, non-overlapping segments. A microphone-based classifier favours the Australian guest on the Brisbane interview. Fourteen more clips in unused gaps received manually checked labels. The recordings include both prepared and spontaneous speech, some non-Australian voices and imperfect captions. These training labels cannot establish accuracy. No source recordings from these sets are included in the Studio, and no endorsement by the speakers or publishers is implied.
