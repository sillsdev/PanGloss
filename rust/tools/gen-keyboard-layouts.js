// Generates crates/pg-keyboard/data/layouts.generated.json from the CLDR release-42 LDML keyboards (#1052).
//   node tools/gen-keyboard-layouts.js            regenerate the file
//   node tools/gen-keyboard-layouts.js --check    fail when the committed file differs from a regeneration, byte for byte
// The source files are named by URL and sha256 in crates/pg-keyboard/data/cldr-pins.json and are fetched once into
// $PANGLOSS_CLDR_CACHE (default ~/.cache/pangloss/cldr-keyboards/<commit>); a file whose sha256 differs is refused.
// The layouts to read and the language map are crates/pg-keyboard/data/layouts.json.
const crypto = require("crypto");
const fs = require("fs");
const os = require("os");
const path = require("path");

const DATA = path.join(__dirname, "..", "crates", "pg-keyboard", "data");
const pins = JSON.parse(fs.readFileSync(path.join(DATA, "cldr-pins.json"), "utf8"));
const cfg = JSON.parse(fs.readFileSync(path.join(DATA, "layouts.json"), "utf8"));
const cache =
  process.env.PANGLOSS_CLDR_CACHE ||
  path.join(os.homedir(), ".cache", "pangloss", "cldr-keyboards", pins.commit);

const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

// Retries 429, 5xx, and network errors up to TRIES times using Retry-After (clamped to RETRY_AFTER_MAX_MS) or WAITS_MS.
const TRIES = 5;
const WAITS_MS = [2000, 5000, 15000, 30000];
const RETRY_AFTER_MAX_MS = 60000;

function retryAfterMs(res) {
  const h = res.headers.get("retry-after");
  if (h === null) return undefined;
  const ms = /^\s*\d+\s*$/.test(h) ? Number(h) * 1000 : Date.parse(h) - Date.now();
  return Number.isFinite(ms) && ms >= 0 ? Math.min(ms, RETRY_AFTER_MAX_MS) : undefined;
}

async function fetchBytes(url) {
  for (let attempt = 1; ; attempt++) {
    let why;
    let retry = true;
    let retryAfter;
    try {
      const res = await fetch(url);
      if (res.ok) return Buffer.from(await res.arrayBuffer());
      why = `HTTP ${res.status}`;
      retry = res.status === 429 || (res.status >= 500 && res.status <= 599);
      retryAfter = retryAfterMs(res);
    } catch (e) {
      why = `network error: ${e.message}`;
    }
    if (!retry) throw new Error(`${url}: ${why}`);
    if (attempt === TRIES) throw new Error(`${url}: ${why} on each of ${TRIES} tries`);
    const wait = retryAfter ?? WAITS_MS[attempt - 1];
    console.error(`${url}: ${why}; try ${attempt + 1} of ${TRIES} in ${wait / 1000} s`);
    await new Promise((r) => setTimeout(r, wait));
  }
}

/** Layout id `fr-windows-azerty` is platform `windows`, file `fr-t-k0-windows-azerty.xml`. */
function fileOf(id) {
  const m = /^(.+?)-(windows|osx)(-.+)?$/.exec(id);
  if (!m) throw new Error(`layout id ${id} must contain -windows or -osx`);
  return { platform: m[2], file: `${m[1]}-t-k0-${m[2]}${m[3] ?? ""}.xml` };
}

async function source(id) {
  const { platform, file } = fileOf(id);
  const key = `${platform}-${file}`;
  const want = pins.files[key];
  if (!want) throw new Error(`${key} has no sha256 in cldr-pins.json`);
  const local = path.join(cache, key);
  let bytes = fs.existsSync(local) ? fs.readFileSync(local) : undefined;
  if (!bytes || sha(bytes) !== want) {
    const url = `${pins.urlBase}${platform}/${file}`;
    bytes = await fetchBytes(url);
    if (sha(bytes) !== want) throw new Error(`${url}: sha256 ${sha(bytes)} is not the pinned ${want}`);
    fs.mkdirSync(cache, { recursive: true });
    fs.writeFileSync(local, bytes);
  }
  return bytes.toString("utf8");
}

const ENT = { amp: "&", apos: "'", quot: '"', lt: "<", gt: ">" };
const ldmlUnescape = (s) =>
  s
    .replace(/&(amp|apos|quot|lt|gt);/g, (_, n) => ENT[n])
    .replace(/&#x([0-9a-fA-F]+);/g, (_, h) => String.fromCodePoint(Number.parseInt(h, 16)))
    .replace(/\\u\{([0-9a-fA-F]+)\}/g, (_, h) => String.fromCodePoint(Number.parseInt(h, 16)));
const attrs = (s) =>
  Object.fromEntries([...s.matchAll(/([\w:-]+)="([^"]*)"/g)].map((m) => [m[1], m[2]]));

/** The layer a `modifiers` attribute means: only its required tokens count (`x?` is optional). */
function layerOf(modifiers) {
  if (modifiers === undefined || modifiers === "") return "base";
  for (const alt of modifiers.split(/\s+/)) {
    const req = alt
      .split("+")
      .filter((t) => !t.endsWith("?"))
      .sort()
      .join("+");
    if (req === "shift") return "shift";
    if (req === "altR" || req === "opt" || req === "optR") return "altgr";
    if (req === "altR+shift" || req === "opt+shift" || req === "optR+shift") return "altgr-shift";
  }
  return undefined;
}

async function generate() {
  const layouts = {};
  for (const id of cfg.layouts) {
    const xml = await source(id);
    const layers = {};
    for (const km of xml.matchAll(/<keyMap\b([^>]*)>([\s\S]*?)<\/keyMap>/g)) {
      const layer = layerOf(attrs(km[1]).modifiers);
      if (!layer || layers[layer]) continue;
      const keys = {};
      for (const m of km[2].matchAll(/<map\b([^>]*?)\/?>/g)) {
        const a = attrs(m[1]);
        if (a.iso && a.to !== undefined) keys[a.iso] = ldmlUnescape(a.to);
      }
      layers[layer] = keys;
    }
    if (!layers.base) throw new Error(`${id} has no base keyMap`);
    const name = /<name value="([^"]*)"/.exec(xml)?.[1] ?? id;
    layouts[id] = { name: ldmlUnescape(name), layers };
  }
  for (const [tag, v] of Object.entries(cfg.languages))
    if (!layouts[v.layout]) throw new Error(`language ${tag} maps to unbundled layout ${v.layout}`);
  for (const [script, v] of Object.entries(cfg.scripts ?? {}))
    if (!layouts[v.layout]) throw new Error(`script ${script} maps to unbundled layout ${v.layout}`);
  if (!layouts[cfg.default]) throw new Error("default layout is not bundled");
  return `${JSON.stringify(
    {
      _comment:
        "Generated by tools/gen-keyboard-layouts.js. Do not edit. CLDR release-42 keyboards (windows, osx), pinned in cldr-pins.json; Unicode licence: see ../UNICODE-LICENSE.txt.",
      cldr: { tag: pins.tag, commit: pins.commit },
      layouts,
    },
    null,
    1,
  )}\n`;
}

(async () => {
  const out = await generate();
  const target = path.join(DATA, "layouts.generated.json");
  if (process.argv.includes("--check")) {
    const have = fs.existsSync(target) ? fs.readFileSync(target, "utf8") : "";
    if (have !== out) {
      console.error("layouts.generated.json differs from a regeneration: run `node tools/gen-keyboard-layouts.js`");
      process.exit(1);
    }
    console.log(`layouts.generated.json reproduces from the ${Object.keys(pins.files).length} pinned CLDR files`);
  } else {
    fs.writeFileSync(target, out);
  }
})().catch((e) => {
  console.error(e.message);
  process.exit(1);
});
