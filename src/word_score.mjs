const ones = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen".split(" ");
const tens = "zero ten twenty thirty forty fifty sixty seventy eighty ninety".split(" ");

// Apply the same English normalization to references and both hypotheses.
// Dates, decimals, leading zeros, larger numbers and abbreviations can still
// count as errors when the recognizers format them differently.
export function words(text) {
  const clean = text.normalize("NFC").toLowerCase().replace(/[‘’]/g, "'")
    .replace(/(\d),(?=\d{3}\b)/g, "$1");
  const tokens = clean.match(/[\p{L}\p{N}]+(?:'[\p{L}\p{N}]+)*/gu) ?? [];
  return tokens.flatMap(token => {
    if (!/^(?:0|[1-9]\d?)$/.test(token)) return token;
    const n = Number(token);
    if (n < 20) return ones[n];
    const ten = tens[Math.floor(n / 10)];
    return n % 10 ? [ten, ones[n % 10]] : ten;
  });
}

export function distance(reference, hypothesis) {
  const costs = Array.from({ length: hypothesis.length + 1 }, (_, j) => j);
  for (const word of reference) {
    let diagonal = costs[0]++;
    for (let j = 0; j < hypothesis.length; j++) {
      const cost = Math.min(costs[j] + 1, costs[j + 1] + 1, diagonal + (word !== hypothesis[j]));
      diagonal = costs[j + 1];
      costs[j + 1] = cost;
    }
  }
  return costs.at(-1);
}

// Scoring only. Never pass this list to STT as word hints.
export const slangTerms = new Set(("g'day arvo brekkie servo footy barbie mozzie mozzies bloke heaps aussie " +
  "mate nah reckon dunno dinkum ute esky sunnies thongs chockers tradie bikkie cuppa").split(" "));

// AppTek's five hesitation tags. Keep them in verbatim WER and also
// report exact word matches along a minimum-edit alignment. Counting
// occurrences alone would reward fillers inserted in the wrong place.
export function hesitationScores(reference, hypothesis) {
  return termScores(reference, hypothesis, w => /^(um|uh|ah|er|hm)$/.test(w));
}

// Fixed before scoring the additional human-voice sets. These are a mix
// of regional terms and informal spoken forms. Never supply them as hints.
export const aussieTerms = new Set(("g'day arvo brekkie servo footy barbie mozzie mozzies bloke heaps " +
  "aussie mate nah reckon dunno dinkum ute esky sunnies thongs chockers tradie bikkie cuppa " +
  "mates blokes reckons sorta tucker swag yarn billy shed woolies outback bush drover swagman " +
  "youse cheers ya yep yeah yup gonna gotta wanna kinda").split(" "));

export function termScores(reference, hypothesis, selected) {
  const content = w => !selected(w);
  const costs = Array.from({ length: hypothesis.length + 1 }, (_, j) => j);
  const hits = costs.map(() => 0);
  for (const word of reference) {
    let previous = costs[0]++, matches = 0;
    for (let j = 1; j < costs.length; j++) {
      const equal = word === hypothesis[j - 1];
      let cost = previous + Number(!equal);
      let count = matches + Number(equal && selected(word));
      if (costs[j] + 1 < cost) [cost, count] = [costs[j] + 1, hits[j]];
      if (costs[j - 1] + 1 < cost) [cost, count] = [costs[j - 1] + 1, hits[j - 1]];
      previous = costs[j];
      matches = hits[j];
      costs[j] = cost;
      hits[j] = count;
    }
  }
  const plain = reference.filter(content);
  return {
    expected: reference.length - plain.length, predicted: hypothesis.filter(selected).length,
    correct: hits.at(-1), total: plain.length, errors: distance(plain, hypothesis.filter(content)),
  };
}
