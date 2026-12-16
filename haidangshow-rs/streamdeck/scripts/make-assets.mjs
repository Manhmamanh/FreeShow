// Generates manifest.json and the images of the plugin from the shared button catalogue
// (assets/deck/deck.js). Run after adding or renaming a button: npm run assets
// Needs Playwright's Chromium (rasterizes the SVGs to PNG).
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { ACTIONS, faceOf, iconSvg, keySvg, listIcon, withDefaults } from "../../assets/deck/deck.js";

const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PLAYWRIGHT_PATH || "playwright");

const root = new URL("../com.haidangshow.mixer.sdPlugin/", import.meta.url);
const PREFIX = "com.haidangshow.mixer";
const version = JSON.parse(readFileSync(new URL("../package.json", import.meta.url))).version;

const browser = await chromium.launch();
const page = await browser.newPage();

/** render an SVG string to a PNG file of w x h pixels (transparent background) */
async function png(svg, w, h, file) {
	await page.setViewportSize({ width: w, height: h });
	const src = "data:image/svg+xml," + encodeURIComponent(svg);
	await page.setContent(`<html><body style="margin:0;background:transparent"><img src="${src}" style="width:${w}px;height:${h}px;display:block"></body></html>`);
	await page.waitForFunction(() => document.images[0]?.complete);
	const buf = await page.screenshot({ omitBackground: true, clip: { x: 0, y: 0, width: w, height: h } });
	const url = new URL(file, root);
	mkdirSync(new URL(".", url), { recursive: true });
	writeFileSync(url, buf);
}

// plugin icon (marketplace / plugin list) from the app logo
const logo = readFileSync(new URL("../../assets/logo/logo.svg", import.meta.url), "utf8");
await png(logo, 256, 256, "imgs/plugin/marketplace.png");
await png(logo, 512, 512, "imgs/plugin/marketplace@2x.png");

// category icon: white H + play mark
const mark = `<svg xmlns="http://www.w3.org/2000/svg" width="56" height="56" viewBox="0 0 28 28"><g fill="#fff"><rect x="4" y="5" width="4" height="18" rx="2"/><rect x="14" y="5" width="4" height="18" rx="2"/><rect x="4" y="12" width="14" height="4" rx="2"/><path d="M20.5 9.5l5 4.5-5 4.5z"/></g></svg>`;
await png(mark, 28, 28, "imgs/plugin/category-icon.png");
await png(mark, 56, 56, "imgs/plugin/category-icon@2x.png");

const actions = [];
for (const [id, a] of Object.entries(ACTIONS)) {
	const icon = listIcon(id);
	await png(iconSvg(icon, 20), 20, 20, `imgs/actions/${id}/icon.png`);
	await png(iconSvg(icon, 40), 40, 40, `imgs/actions/${id}/icon@2x.png`);
	// the key before the plugin has drawn it
	const f = faceOf(id, withDefaults(id, {}), null);
	const face = { ...f, tone: "idle", sub: "", ring: null, blink: false };
	await png(keySvg(face), 72, 72, `imgs/actions/${id}/key.png`);
	await png(keySvg(face), 144, 144, `imgs/actions/${id}/key@2x.png`);
	actions.push({
		Name: a.name,
		UUID: `${PREFIX}.${id}`,
		Icon: `imgs/actions/${id}/icon`,
		Tooltip: a.tooltip,
		Controllers: ["Keypad"],
		PropertyInspectorPath: "ui/inspector.html",
		UserTitleEnabled: false,
		States: [{ Image: `imgs/actions/${id}/key`, ShowTitle: false }],
	});
}
await browser.close();

const manifest = {
	$schema: "https://schemas.elgato.com/streamdeck/plugins/manifest.json",
	UUID: PREFIX,
	Name: "Haidangshow Mixer",
	Version: `${version}.0`,
	Author: "Haidangshow",
	Description: "Điều khiển Haidangshow Mixer từ Stream Deck và Stream Deck Mobile: nguồn hình, CUT/AUTO, REC, LIVE, slide, bút/laser, bố cục, PiP, lớp phủ, tỷ số… Nút đổi màu theo trạng thái thật (đang phát, preview, đang ghi).",
	Category: "Haidangshow Mixer",
	CategoryIcon: "imgs/plugin/category-icon",
	Icon: "imgs/plugin/marketplace",
	CodePath: "bin/plugin.js",
	SDKVersion: 2,
	Software: { MinimumVersion: "7.1" },
	OS: [
		{ Platform: "mac", MinimumVersion: "13" },
		{ Platform: "windows", MinimumVersion: "10" },
	],
	Nodejs: { Version: "24" },
	Actions: actions,
};
writeFileSync(new URL("manifest.json", root), JSON.stringify(manifest, null, "\t") + "\n");
console.log(`manifest: ${actions.length} actions, version ${manifest.Version}`);
