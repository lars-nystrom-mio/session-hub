// Draws the window next to the layout that was chosen (docs/design/layout-b), with the same content, size and font, and
// says how much each part differs. Look at the pictures: the figures only tell where to begin.
//
//   cargo build && node tools/look.mjs [state ...]
//
// Needs Playwright (npm ci --prefix tools) with Chromium, or Edge on Windows. On Linux also xvfb-run, and the font
// Selawik, which has the widths of Windows' Segoe UI: https://github.com/microsoft/Selawik/releases
import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const windows = process.platform === "win32";
const design = join(root, "docs/design/layout-b");
const out = join(root, "target/look");
const program = join(root, "target/debug", windows ? "session-hub.exe" : "session-hub");
const all = readdirSync(design).filter((f) => f.endsWith(".html")).map((f) => f.slice(0, -5));
const states = process.argv.length > 2 ? process.argv.slice(2) : all;

// The window is twice as sharp, and the layout is drawn at 110%.
const [scale, zoom] = [2, 1.1];
const partsOf = (width, height) => {
  const middle = width - 321 - 462;
  return {
    list: [0, 0, 321, height],
    heading: [321, 0, width - 321, 62],
    conversation: [321, 62, middle, height - 162],
    "message box": [321, height - 100, middle, 100],
    plan: [width - 462, 62, 462, height - 62],
  };
};

if (!windows && !execFileSync("fc-list", { encoding: "utf8" }).includes("Selawik")) {
  console.error("The font Selawik is missing, so the widths would say nothing.");
  process.exit(1);
}
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

function drawWindow(state, sample = `layout/${state}`) {
  const args = [program, "--samples", sample, join(out, `${state}-window.bmp`)];
  const command = windows ? args : ["xvfb-run", "-a", "-s", "-screen 0 3840x2160x24", ...args];
  const env = { ...process.env, SLINT_SCALE_FACTOR: String(scale), SESSION_HUB_DIR: join(out, "data") };
  return new Promise((done, fail) =>
    execFile(command[0], command.slice(1), { env, timeout: 60000 }, (e, _, said) => (e ? fail(new Error(`${state}: ${said || e}`)) : done())),
  );
}

const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch(windows ? { channel: "msedge" } : {});
await Promise.all([...states.map((s) => drawWindow(s)), drawWindow("emojis", "emojis")]);
const page = await browser.newPage({ deviceScaleFactor: scale * zoom });
const sizes = {};
for (const state of states) {
  // Windows may make the window smaller than it asks to be, where the screen is small. The layout follows it.
  const bmp = readFileSync(join(out, `${state}-window.bmp`));
  const [width, height] = [bmp.readInt32LE(18), Math.abs(bmp.readInt32LE(22))].map((n) => Math.round(n / scale));
  sizes[state] = [width, height];
  await page.setViewportSize({ width: Math.round(width / zoom), height: Math.round(height / zoom) });
  await page.goto(pathToFileURL(join(design, `${state}.html`)).href);
  await page.screenshot({ path: join(out, `${state}-layout.png`) });
}

const compare = await browser.newPage({ viewport: { width: 800, height: 100 } });
const data = (file, type) => `data:image/${type};base64,${readFileSync(join(out, file)).toString("base64")}`;
for (const state of states) {
  const [width, height] = sizes[state];
  const [figures, pictures] = await compare.evaluate(
    async ({ sources, width, height, parts }) => {
      const load = async (src) => {
        const i = new Image();
        i.src = src;
        await i.decode();
        const c = new OffscreenCanvas(width, height);
        const g = c.getContext("2d", { willReadFrequently: true });
        g.drawImage(i, 0, 0, width, height);
        return [c, g, i];
      };
      const [a, b] = [await load(sources[0]), await load(sources[1])];
      const figures = {};
      for (const [name, box] of Object.entries(parts)) {
        const [p, q] = [a, b].map(([, g]) => g.getImageData(...box).data);
        let off = 0;
        for (let i = 0; i < p.length; i += 4) off += Math.max(...[0, 1, 2].map((c) => Math.abs(p[i + c] - q[i + c]))) > 24;
        figures[name] = ((400 * off) / p.length).toFixed(1) + "%";
      }
      const picture = async (w, h, draw) => {
        const c = new OffscreenCanvas(w, h);
        draw(c.getContext("2d"));
        const bytes = new Uint8Array(await (await c.convertToBlob()).arrayBuffer());
        let s = "";
        for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
        return btoa(s);
      };
      // The layout above the window, and what differs between them.
      const both = await picture(width, 2 * height + 6, (g) => {
        g.fillStyle = "#f0f";
        g.fillRect(0, 0, width, 2 * height + 6);
        g.drawImage(a[0], 0, 0);
        g.drawImage(b[0], 0, height + 6);
      });
      const differs = await picture(width, height, (g) => {
        g.drawImage(a[0], 0, 0);
        g.globalCompositeOperation = "difference";
        g.drawImage(b[0], 0, 0);
      });
      return [figures, { both, differs }];
    },
    { sources: [data(`${state}-layout.png`, "png"), data(`${state}-window.bmp`, "bmp")], width, height, parts: partsOf(width, height) },
  );
  for (const [name, picture] of Object.entries(pictures)) writeFileSync(join(out, `${state}-${name}.png`), Buffer.from(picture, "base64"));
  console.log(state.padEnd(14), `${width}x${height}`, Object.entries(figures).map(([k, v]) => `${k} ${v}`).join(", "));
}

// Emojis are in color. In the wrong font they are thin white lines, as they may be on Linux, where every font is asked.
const yellow = await compare.evaluate(async (src) => {
  const i = new Image();
  i.src = src;
  await i.decode();
  const c = new OffscreenCanvas(i.width, i.height);
  const g = c.getContext("2d");
  g.drawImage(i, 0, 0);
  const [left, top] = [2 * 321, 2 * 62];
  const p = g.getImageData(left, top, i.width - left - 2 * 462, 900).data;
  let found = 0;
  for (let n = 0; n < p.length; n += 4) found += p[n] > 200 && p[n + 1] > 140 && p[n + 2] < 110;
  return found;
}, data("emojis-window.bmp", "bmp"));
console.log(`emojis         ${yellow} yellow pixels`);
await browser.close();
console.log(`The pictures are in ${out}`);
if (windows && yellow < 1000) {
  console.error("The emojis have no color. See add_symbols in main.rs.");
  process.exit(1);
}
