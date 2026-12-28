// The HTML both sites share. The builds write it into the page, so it is there without scripts,
// and mount() adds it when a page is opened straight from the source folder.
import { VOICES } from "./voices.js";

export const HEADING_ID = "speechToSpeechTitle";
export const ANCHOR = "speech-to-speech";

const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;");

/**
 * The bar at the top of both sites. `links` is [[text, href], ...] in the order they appear, and
 * the first one, Studio, stays in view on a phone while the others move into the menu.
 */
export function bar({ name, mark, home, companion, links }) {
  const [first, ...rest] = links;
  const link = ([text, href]) => `<a href="${esc(href)}">${esc(text)}</a>`;
  return `<div class="sh-bar">
      <a class="sh-name" href="${esc(home)}">${mark}<span>${esc(name)}</span></a>
      <a class="sh-companion" href="${esc(companion.href)}"><b>${esc(companion.name)}</b> <span>${esc(companion.label)}</span></a>
      <nav class="sh-nav" aria-label="Main">
        ${link(first)}
        <button class="sh-toggle" type="button" aria-expanded="false" aria-controls="siteMenu">Menu</button>
        <div class="sh-menu" id="siteMenu">
          ${rest.map(link).join("\n          ")}
          <button id="themeBtn" type="button" title="Switch between automatic, light and dark">Theme: Auto</button>
        </div>
      </nav>
    </div>`;
}

const step = (n, title, body) => `
    <li class="sd-step" data-step="${n}">
      <h3><span class="sd-n" aria-hidden="true">${n}</span> ${title}</h3>${body}
      <div class="sd-problem" data-sd="problem${n}" role="alert"></div>
    </li>`;

/**
 * `people` is the folder with the characters' pictures. Spell check stays off in the text box:
 * some browsers can be set to send what is typed to an online checker.
 */
export function demo({ people }) {
  const voices = VOICES.map((v) => `
          <label class="sd-voice"><input type="radio" name="sd-voice" value="${v.id}"${v.id === "ryan" ? " checked" : ""}><span class="sd-face"><img src="${people}${v.id}-face.webp" alt="" width="96" height="96" loading="lazy" decoding="async"></span><span class="sd-voice-name">${v.name}</span> <span class="sd-voice-kind">${v.kind}</span></label>`).join("");
  return `
  <div class="sd-head">
    <h2 id="${HEADING_ID}" tabindex="-1">Hear your words in another voice</h2>
    <p>Say a sentence, see what STT heard, and correct anything you like. Then a TTS character reads your words aloud.</p>
    <p class="sd-small">It all happens on this device, so your recording and your words are never sent anywhere. The character reads the text in its own way. It doesn’t copy your voice or how you said it.</p>
  </div>
  <ol class="sd-steps">${step(1, "Record or choose audio", `
      <p class="sd-hint" id="sdLimit">Up to 30 seconds of English. The microphone is only used after you press Record. The first time, the two speech engines download.</p>
      <div class="sd-row">
        <button type="button" class="sd-primary" data-sd="record" aria-describedby="sdLimit">Record</button>
        <button type="button" data-sd="choose">Choose audio</button>
        <input type="file" data-sd="file" accept="audio/*,.wav,.mp3,.m4a,.ogg,.webm,.flac" aria-label="Choose audio" tabindex="-1" hidden>
        <button type="button" data-sd="sample">Try sample</button>
      </div>
      <div class="sd-meter" data-sd="meter" hidden>
        <span class="sd-level" aria-hidden="true"><i data-sd="level"></i></span>
        <span class="sd-time"><b data-sd="elapsed">0:00</b> of 0:30</span>
      </div>
      <p class="sd-state" data-sd="state1"></p>`)}${step(2, "Review what STT heard", `
      <p class="sd-state" data-sd="state2"></p>
      <div data-sd="original" hidden>
        <button type="button" data-sd="playOriginal">Play your recording</button>
        <ol class="sd-words" data-sd="words" aria-label="What STT heard, with the time of each word in seconds"></ol>
      </div>
      <div class="sd-label"><label for="sdText">Words to speak</label> <span class="sd-badge" data-sd="edited" hidden>Edited</span></div>
      <textarea id="sdText" data-sd="text" rows="4" maxlength="1000" autocomplete="off" spellcheck="false" placeholder="What STT hears will appear here. You can also type." aria-describedby="sdEditNote"></textarea>
      <p class="sd-hint" id="sdEditNote" data-sd="editNote"></p>
      <button type="button" class="sd-plain" data-sd="restore" hidden>Restore original</button>`)}${step(3, "Choose a voice and listen", `
      <div class="sd-stage">
        <div class="sd-person" data-sd="person"><img src="${people}ryan.webp" alt="" width="520" height="605" loading="lazy" decoding="async"></div>
        <p class="sd-who"><b data-sd="name">Ryan</b> <span data-sd="about">${esc(VOICES.find((v) => v.id === "ryan").about)}</span></p>
      </div>
      <fieldset class="sd-voices">
        <legend>Voice</legend>${voices}
      </fieldset>
      <p class="sd-state" data-sd="state3"></p>
      <div class="sd-row">
        <button type="button" class="sd-primary" data-sd="speak" disabled>Speak as Ryan</button>
        <button type="button" data-sd="stop" disabled>Stop</button>
        <button type="button" data-sd="replay" disabled>Replay</button>
        <button type="button" data-sd="download" disabled>Download WAV</button>
      </div>
      <div class="sd-compare" data-sd="compare" role="group" aria-label="Switch between the two recordings" hidden>
        <span>Listen to</span>
        <button type="button" data-sd="hearOriginal" aria-pressed="false">Your recording</button>
        <button type="button" data-sd="hearGenerated" aria-pressed="false">Ryan</button>
      </div>`)}
  </ol>
  <div class="sd-check" data-sd="checkBox" hidden>
    <h3>What did STT hear?</h3>
    <p>This is a round-trip experiment. STT listens to <span data-sd="checkName">Ryan</span>’s audio directly, without the microphone, and writes down what it hears. A difference can come from either engine, or from how each one writes numbers and spellings.</p>
    <div class="sd-row">
      <button type="button" data-sd="check">Check with STT</button>
      <button type="button" class="sd-plain" data-sd="uncheck" hidden>Remove the result</button>
    </div>
    <div data-sd="checkResult"></div>
  </div>
  <div class="sd-foot">
    <p role="status" data-sd="status"></p>
    <button type="button" data-sd="clear">Clear session</button>
  </div>
  <div data-sd="panel"></div>
  <noscript><p>The demo runs in your browser, so it needs JavaScript.</p></noscript>`;
}
