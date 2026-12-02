/**
 * Fetches the openly licensed sample images the README and site screenshots show into
 * target/screenshot-images/ (`GHOST_TV_SCENE_IMAGES` for the headless scenes; see
 * apps/desktop/src/app/scenes/scene_images.rs). Every file is pinned by URL and SHA-256; one
 * already there with the right hash is kept. Credits: docs/images/CREDITS.md.
 *
 * Usage: node scripts/screenshot-images.ts [--out <dir>]
 *
 * Exits 1 when a download fails or a file's hash doesn't match (Wikimedia Commons got a new
 * version of it: check its licence again before pinning the new hash).
 */
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { root } from "./lib/repo.ts";

interface Pinned {
  readonly file: string;
  readonly url: string;
  readonly sha256: string;
}

/** The images, named as the scenes' sample data names them. */
export const images: readonly Pinned[] = [
  { file: "bbb-meadow.png", url: "https://upload.wikimedia.org/wikipedia/commons/e/e6/Big.Buck.Bunny.-.Landscape.png", sha256: "b2c4065bd7d79cbb5e0337dc91aa81e1722dadf53926a12f9d755a4c5e72ea93" },
  { file: "artemis-night.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/3/35/Artemis_I_Launch_%28NHQ202211160014%29.jpg", sha256: "a71e84453cd436b1a82f762aa2d0f64ceefb296315319df55051c541489ca061" },
  { file: "iss.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/0/04/International_Space_Station_after_undocking_of_STS-132.jpg", sha256: "b59016d5d1f66a88778d35021c8a4174b11451a03ccbcfd31bef0b064af28500" },
  { file: "sintel-dragon.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/6/6d/Durian_-_Sintel-wallpaper-dragon.jpg", sha256: "e2266814d231ed777bab473e9c9c8adbb95434f935888a5e745d61eb8442eb61" },
  { file: "llamigos.png", url: "https://upload.wikimedia.org/wikipedia/commons/a/aa/Blender_Foundation_-_Caminandes_-_Episode_3_-_Llamigos_-_Cover_thumbnail.png", sha256: "34ad3974a78453d93ba5d4604a11665e1d09845bf5f64e79433b940c13a7887b" },
  { file: "earthrise.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/5/57/NASA-Apollo8-Dec24-Earthrise-b.jpg", sha256: "abb63e3126d2641e3adb4a1d16884c4ffba12ac9c3a9643252bd13d70240b69a" },
  { file: "cosmos.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/8/88/CosmosLaundromatYouTubeThumbnail.jpg", sha256: "2f92b2333d3b943d4294bc05865a5a20c44950521d87343b3aefa30bc8cfa9be" },
  { file: "charge.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/2/2a/Charge_-_Blender_Open_Movie-YouTube_thumbnail.jpg", sha256: "d6c0692eed4de539f95433ad7515ca5b2906eb418f5f5516188e352d9dbc6574" },
  { file: "aurora.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/9/9c/ISS-44_Aurora_australis_is_back_in_town.jpg", sha256: "182103899d0e459e9e5cc97e64bfe059a9a67b58cafb7bc8547f0f7765a6fb0d" },
  { file: "tos-city.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/9/9b/Tears_of_Steel_frame_00_1c.jpg", sha256: "56f12744321f85027e8840c9312c1528cc9bbe3f8faae56312ebd2e95d2787e4" },
  { file: "sprite-fright.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/7/7c/Sprite_Fright-concept_art-group_02.jpg", sha256: "541b43116f818db1e4b528441fe0388e207e2bc72397c246d9c3e1685855606a" },
  { file: "blue-marble.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/1/1a/Blue_Marble.jpg", sha256: "017dbceef7a9fb90739a8a99d375483060873a911901dd2ff9035380653f8f30" },
  { file: "elephants-dream.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/e/e8/Elephants_Dream_s5_both.jpg", sha256: "a1b38f331a313055ecdf85800c2a9832f666cf6b9ecfbd650262d3bd71dbf37e" },
  { file: "saturn-rollout.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/2/22/Apollo_11_Saturn_V_near_the_end_of_rollout.jpg", sha256: "6d16aa2580c7b20b1d68167a061ffb5705e6c173f51884e90026c8b1f1725e66" },
  { file: "atlantis.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/5/51/STS132_Atlantis_undocking_1.jpg", sha256: "f9edb73447e05767317f8a7adf9d3790234bf2d3f205b26f3c5d5d038d11ceb0" },
  { file: "sintel-painting.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/c/cf/Durian_-_Sintel-wallpaper-sintel.jpg", sha256: "6c495b1f8d64d4e64a27657ddc3e470e50ecfe5be725ef8a408922bdcbd8419a" },
  { file: "llama-night.png", url: "https://upload.wikimedia.org/wikipedia/commons/b/b2/Blender_Foundation_-_Caminandes_-_Episode_3_-_Llamigos_-_Koro_and_Oti_share_more_food_to_eat_at_night.png", sha256: "c5ffdf53500bc66bca4a18a7e88a14995419de065cdf1b811538d2ce13748bf4" },
  { file: "ed-machine.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/0/0c/Elephants_Dream_Machine.jpg", sha256: "d2ae37508193d97f310bad89a1556237a51cca2a5163c35fa8e8c69ecd48cbd6" },
  { file: "artemis-day.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/c/cb/Artemis_I_Launch_%28NHQ202211160023%29.jpg", sha256: "68b011d4f6921700615a0a912e8158f1e8073547751357872377ac83df63f4e7" },
  { file: "bbb-bow.png", url: "https://upload.wikimedia.org/wikipedia/commons/4/44/Big.Buck.Bunny.-.Bunny.with.Bow.png", sha256: "9d9e0c0bcc2dc83e6b296adb54caad38f0d31acc6d57a9084034a477e53daf18" },
  { file: "ingenuity.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/0/0e/Mastcam-Z_Gives_Ingenuity_a_Close-up.jpg", sha256: "b9043c1effd10826a8761a9ac4c293aaa3d203250354fed127e89017842aba3a" },
  { file: "coffee-run.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/5/5a/Coffee_Run_-_concept_art.jpg", sha256: "ab2811dbf02e18188384a8c1d116bc09c9db59f84562ba3f8a1ebb18724c80f4" },
  { file: "night-lights.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/4/49/Night_lights_2012-the_black_marbel.jpg", sha256: "9ad9fad8e4c5690f46eea8195f9a325af211e039b2c31c206bfbb1ba62c66bd0" },
  { file: "bbb-forest.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/6/69/Big_Buck_Bunny_-_forest.jpg", sha256: "5c644e4338c75add583710fa987afc07d9accc7a6b6ee18695b313875918a5bb" },
  { file: "bbb-portrait.png", url: "https://upload.wikimedia.org/wikipedia/commons/2/22/Big.Buck.Bunny.-.Bunny.Portrait.png", sha256: "c3913e76990caf4d8ad52b3eb6ca1819a6607b354b7b5e18a2505acbdb0f39d4" },
  { file: "llama-drama.png", url: "https://upload.wikimedia.org/wikipedia/commons/6/61/Pablo_Vazquez_-_Caminandes_-_Episode_1_-_Llama_Drama_-_Cover_thumbnail.png", sha256: "9f819fcbaef028a7e035bfe6d741f1a59f9dac1f37144fccdb9c994a37beb837" },
  { file: "bbb-poster.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/c/c5/Big_buck_bunny_poster_big.jpg", sha256: "57bf73fa60189919929a9e413e9e0e37a1a3923375067f11dca7c07254734d4e" },
  { file: "sintel-poster.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/8/8f/Sintel_poster.jpg", sha256: "7bfeaaa9e69df11188d5520b002196ea127275c482880b84c5b875d5addcb67b" },
  { file: "cosmos-poster.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/c/c5/CosmosLaundromatPoster.jpg", sha256: "cb96fbda161e10d96c5b130cd57b87d1dcb7879dd64b521fb846b5f0a8ae430f" },
  { file: "spring-poster.jpg", url: "https://upload.wikimedia.org/wikipedia/commons/2/25/Spring2019AlphaPosterBlender.jpg", sha256: "5231033cb35a84606df236372f9d10a39faf33f248259db3fe3f19e1d4fa7a4e" },
];

/** Wikimedia asks scripts for a User-Agent of their own (meta.wikimedia.org/wiki/User-Agent_policy). */
const userAgent = "screenshot-images/1.0 (sample images for app screenshots; +https://meta.wikimedia.org/wiki/User-Agent_policy)";

export const defaultDir = join(root, "target", "screenshot-images");

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

const wait = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));

type Download = { readonly kind: "ok"; readonly bytes: Uint8Array } | { readonly kind: "failed"; readonly why: string };

/** The file's bytes, retrying a few times when the server asks to slow down. */
async function download(url: string): Promise<Download> {
  for (let attempt = 1; ; attempt += 1) {
    let response: Response;
    try {
      response = await fetch(url, { headers: { "User-Agent": userAgent } });
    } catch (error) {
      return { kind: "failed", why: error instanceof Error ? error.message : "network error" };
    }
    if (response.ok) return { kind: "ok", bytes: new Uint8Array(await response.arrayBuffer()) };
    if (attempt === 4 || (response.status !== 429 && response.status < 500)) return { kind: "failed", why: `HTTP ${response.status}` };
    await wait(attempt * 5000);
  }
}

/** Fetches what's missing into `dir`; returns the problems (none: every file is there and checks out). */
export async function fetchImages(dir: string): Promise<string[]> {
  mkdirSync(dir, { recursive: true });
  const problems: string[] = [];
  for (const image of images) {
    const path = join(dir, image.file);
    if (existsSync(path) && sha256(readFileSync(path)) === image.sha256) continue;
    const fetched = await download(image.url);
    if (fetched.kind === "failed") {
      problems.push(`${image.file}: couldn't download ${image.url} (${fetched.why})`);
      continue;
    }
    const { bytes } = fetched;
    const got = sha256(bytes);
    if (got !== image.sha256) {
      problems.push(`${image.file}: ${image.url} has SHA-256 ${got}, expected ${image.sha256} (changed upstream?)`);
      continue;
    }
    writeFileSync(`${path}.part`, bytes);
    renameSync(`${path}.part`, path);
    console.log(`  fetched ${image.file}`);
    // One at a time, unhurried: Wikimedia's servers rate-limit scripts.
    await wait(500);
  }
  return problems;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
  const argv = process.argv.slice(2);
  const at = argv.indexOf("--out");
  const unknown = argv.find((arg, i) => !(arg === "--out" || (at !== -1 && i === at + 1)));
  if (unknown !== undefined || (at !== -1 && argv[at + 1] === undefined)) {
    console.error("usage: node scripts/screenshot-images.ts [--out <dir>]");
    process.exit(2);
  }
  const dir = resolve(at === -1 ? defaultDir : (argv[at + 1] ?? defaultDir));
  const problems = await fetchImages(dir);
  for (const problem of problems) console.error(`screenshot-images: ${problem}`);
  console.log(`screenshot-images: ${images.length - problems.length} of ${images.length} images in ${dir}`);
  process.exit(problems.length === 0 ? 0 : 1);
}
