// What each voice looks like. Six are bot.computer's own characters. Where a voice is
// already that character's voice on bot.computer (Marcus, Aria, Chloe, Viktor), the pair is
// the same here. The other seven are drawn with the same avatar maker.
import { AVATAR_PRESETS, DEFAULT_AVATAR } from "./avatars/avatar-renderer.js";

const bot = Object.fromEntries(AVATAR_PRESETS.map((p) => [p.id, p.avatar]));
const own = { ...DEFAULT_AVATAR, headsetMic: false, nameBadge: false };
const masculine = {
  genderStyle: "masculine", neckWidth: 1.04, shoulderWidth: 1.1, chestWidth: 1.06, waistWidth: 0.93, hipWidth: 0.95,
  armThickness: 1.04, headWidth: 1.01, jawWidth: 1.03, chinRoundness: 0.78, blushIntensity: 0.12, eyeSize: 0.96, eyeTilt: 0,
  lashStyle: "subtle", browThickness: 1.2, browArch: 0.08, noseWidth: 1.05, mouthWidth: 1.02, lipFullness: 0.9, posture: "relaxed",
};

export const LOOKS = {
  cedar: { ...bot.marcus, restSmile: 0.57 },
  ivy: { ...bot.aria, restSmile: 0.76 },
  pippa: { ...bot.chloe, restSmile: 0.95 },
  basil: { ...bot.viktor },
  rowan: { ...bot.arthur, restSmile: 0.66 },
  nell: { ...bot.nova, restSmile: 0.28 },
  ryan: { ...own, ...masculine, restSmile: 0.95, browMood: 0.15, skinColor: "#f1c6b0", irisColor: "#4b7a5a", freckles: 0.3, lipColor: "#c0777a",
    hairStyle: "side_sweep", hairColor: "#8a4b2a", hairHighlight: "#c67a48", browColor: "#7a4428",
    outfitStyle: "hoodie", outfitPrimary: "#e8a23a", outfitSecondary: "#fff4dc", outfitAccent: "#7a4a12" },
  serena: { ...own, restSmile: 0.76, browMood: 0.25, skinColor: "#884e32", blushIntensity: 0.14, irisColor: "#4a2f1e", lipColor: "#a14a55",
    hairStyle: "curly_halo", hairColor: "#241a1c", hairHighlight: "#4c3430", earrings: "hoops",
    outfitStyle: "scoop", outfitPrimary: "#2f6f8f", outfitSecondary: "#e7f4f8", outfitAccent: "#9ed3e6", neckwear: "necklace" },
  kit: { ...own, ...masculine, shoulderWidth: 1.02, chestWidth: 0.99, jawWidth: 0.96, restSmile: 0.95, browMood: 0.2, skinColor: "#eab69b",
    irisColor: "#3a2a20", lipColor: "#b8747a", eyeSize: 1.02, hairStyle: "quiff", hairColor: "#16161c", hairHighlight: "#3d4356",
    outfitStyle: "track_jacket", outfitPrimary: "#1f7a63", outfitSecondary: "#f3f7f2", outfitAccent: "#f2b84b" },
  mara: { ...own, restSmile: 0.76, browMood: 0.2, skinColor: "#dfa482", irisColor: "#5a4630", lipColor: "#b2595f", ageLines: 0.3,
    hairStyle: "updo_bun", hairColor: "#7d7f8c", hairHighlight: "#c3c6d2", browColor: "#55525c", earrings: "drops",
    outfitStyle: "cardigan", outfitPrimary: "#5d4a86", outfitSecondary: "#f4eefb", outfitAccent: "#c8b5ea" },
  theo: { ...own, ...masculine, restSmile: 0.66, skinColor: "#633724", blushIntensity: 0.06, irisColor: "#2f1d14", lipColor: "#8a4a4c",
    hairStyle: "buzz", hairColor: "#17120f", hairHighlight: "#3a2c25", facialHair: "beard",
    outfitStyle: "field_overshirt", outfitPrimary: "#b3542f", outfitSecondary: "#f3e6d5", outfitAccent: "#f2c48a" },
  june: { ...own, restSmile: 0.85, browMood: 0.2, skinColor: "#bd7e58", irisColor: "#3a2518", lipColor: "#b0505a",
    hairStyle: "braids", hairColor: "#2a1a18", hairHighlight: "#5e3a30", earrings: "studs",
    outfitStyle: "shirt", outfitPrimary: "#f1d9a6", outfitSecondary: "#ffffff", outfitAccent: "#8a5a1c" },
  alice: { ...own, restSmile: 0.3, browMood: -0.05, eyeOpen: -0.12, skinColor: "#f6d8c8", blushIntensity: 0.1, freckles: 0.45, irisColor: "#5f8466",
    lipColor: "#7c2438", eyeliner: 0.5, eyeshadow: 0.3, eyeshadowColor: "#4a3348",
    hairStyle: "long_straight", fringe: true, hairColor: "#a8391d", hairHighlight: "#ee7f45", browColor: "#7d3220",
    outfitStyle: "jacket", outfitPrimary: "#17151b", outfitSecondary: "#0f0d12", outfitAccent: "#8b8794",
    earrings: "drops", earringColor: "#c9ccd6", neckwear: "necklace", neckwearColor: "#c9ccd6" },
};
for (const look of Object.values(LOOKS)) Object.assign(look, { bgStyle: "transparent", stageShape: "cutout", haloGlow: false });

// Voices a script can name that don't have a face of their own.
const ALSO = {
  male: "theo", female: "june", deep: "rowan", husky: "basil", crisp: "cedar", elder: "rowan", bright: "pippa", soft: "serena",
  mellow: "mara", whisper: "nell", woman_a: "ivy", woman_b: "serena", man_a: "kit", man_b: "basil",
  soprano: "ivy", alto: "mara", tenor: "kit", baritone: "cedar",
  "profile:arctic_slt": "ivy", "profile:arctic_clb": "serena", "profile:arctic_bdl": "kit", "profile:arctic_rms": "basil",
};
const BY_PITCH = {
  male: [["rowan", 74], ["basil", 90], ["theo", 104], ["ryan", 112], ["cedar", 117], ["kit", 136]],
  female: [["alice", 154], ["june", 162], ["mara", 172], ["serena", 187], ["ivy", 205], ["nell", 216], ["pippa", 229]],
};
const pinned = new Map();

/** The face for a voice name, or the nearest by pitch when nobody has that name. */
export function faceFor(name, gender = "", hz = 0) {
  const key = String(name || "").toLowerCase();
  const known = LOOKS[key] ? key : pinned.get(key) || ALSO[key];
  if (known || !gender || !(hz > 0)) return known || "";
  const away = ([, pitch]) => Math.abs(Math.log2(hz / pitch));
  return BY_PITCH[gender === "female" ? "female" : "male"].reduce((a, b) => (away(b) < away(a) ? b : a))[0];
}

/** Keep the same face when a voice is saved under a new name. */
export const rememberFace = (name, face) => pinned.set(name, face);
