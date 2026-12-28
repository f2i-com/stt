// Updates demo/speech-demo, the pinned copy of the speech-to-speech demo from f2i-com/tts.
//
//   npm run update:speech-demo -- ../tts      copy from a TTS checkout
//   npm run update:speech-demo -- --check     compare the copy with tools/speech-demo.lock.json
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const at = (file) => fileURLToPath(new URL(`../${file}`, import.meta.url));
const folder = at("demo/speech-demo");
const lockFile = at("tools/speech-demo.lock.json");
const [from] = process.argv.slice(2);
if (!from) {
  console.error("Give the path of a checkout of f2i-com/tts, or --check.");
  process.exit(1);
}
// The first copy has nothing here to run yet, so the checkout's own script does the copying.
const checkout = path.resolve(from);
const { vendor, checkVendored } = await import(from === "--check" ? "../demo/speech-demo/build/vendor.mjs" : pathToFileURL(path.join(checkout, "speech-demo/build/vendor.mjs")).href);
const lock = from === "--check" ? checkVendored({ folder, lockFile }) : vendor({ checkout, to: folder, lockFile });
console.log(`The speech-to-speech demo is version ${lock.version} from f2i-com/tts ${lock.commit.slice(0, 7)}${lock.uncommitted ? ", with changes that aren't committed there yet" : ""}.`);
