// End-to-end: runs the packed plugin against a fake Stream Deck app (WebSocket) and a running
// Haidangshow Mixer. Set HDS_LINK=http://127.0.0.1:8090/?k=KEY (skipped when not set).
import { spawn } from "node:child_process";
import { once } from "node:events";
import test from "node:test";
import assert from "node:assert/strict";
import { WebSocketServer } from "ws";

const LINK = process.env.HDS_LINK;
const sdPlugin = new URL("../com.haidangshow.mixer.sdPlugin/", import.meta.url).pathname;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const svgOf = (url) => decodeURIComponent(url.replace(/^data:image\/svg\+xml,/, ""));
const texts = (svg) => [...svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((m) => m[1]);

async function mixerState() {
	const u = new URL(LINK);
	const r = await fetch(`http://${u.host}/api/state?k=${u.searchParams.get("k")}`);
	return r.json();
}

test("plugin drives the mixer and draws live keys", { skip: !LINK && "HDS_LINK not set" }, async () => {
	const wss = new WebSocketServer({ port: 0 });
	const port = wss.address().port;
	const info = {
		application: { font: ".AppleSystemUIFont", language: "en", platform: "mac", platformVersion: "15.0", version: "7.1.0.0" },
		plugin: { uuid: "com.haidangshow.mixer", version: "1.0.0.0" },
		devicePixelRatio: 2,
		colors: {},
		devices: [{ id: "dev1", name: "Macmini", size: { columns: 5, rows: 3 }, type: 0 }],
	};
	const proc = spawn(process.execPath, ["bin/plugin.js", "-port", String(port), "-pluginUUID", "com.haidangshow.mixer", "-registerEvent", "registerPlugin", "-info", JSON.stringify(info)], { cwd: sdPlugin, stdio: "inherit" });
	const [ws] = await once(wss, "connection");
	const images = new Map();
	const alerts = [];
	ws.on("message", (raw) => {
		const m = JSON.parse(raw);
		if (m.event === "getGlobalSettings") ws.send(JSON.stringify({ event: "didReceiveGlobalSettings", id: m.id, payload: { settings: { link: LINK } } }));
		if (m.event === "setImage") images.set(m.context, m.payload.image);
		if (m.event === "showAlert") alerts.push(m.context);
	});
	const keys = {
		k1: ["source", { n: "1" }],
		k2: ["source", { n: "2" }],
		k3: ["rec", {}],
		k4: ["layout", { kind: "split" }],
		k5: ["status", {}],
		k6: ["pip", { slot: "2", shape: "circle", op: "on" }],
		k7: ["tool", { tool: "laser" }],
		k8: ["transition", { kind: "WIPE" }],
	};
	let col = 0;
	const appear = (ctx) => {
		const [id, settings] = keys[ctx];
		const coordinates = { column: col % 5, row: Math.floor(col++ / 5) };
		ws.send(JSON.stringify({ event: "willAppear", action: `com.haidangshow.mixer.${id}`, context: ctx, device: "dev1", payload: { controller: "Keypad", coordinates, isInMultiAction: false, settings, state: 0 } }));
	};
	const press = (ctx) => {
		const [id, settings] = keys[ctx];
		ws.send(JSON.stringify({ event: "keyDown", action: `com.haidangshow.mixer.${id}`, context: ctx, device: "dev1", payload: { coordinates: { column: 0, row: 0 }, isInMultiAction: false, settings, state: 0 } }));
	};
	try {
		await sleep(500);
		// the source key uses a source that is not on air (an on-air key shows ON AIR, not PREVIEW)
		const before = await mixerState();
		const first = before.inputs.find((i) => i.id !== before.program) || before.inputs[0];
		assert.ok(first, "the mixer needs at least one picture source");
		keys.k1[1].n = String(first.n);
		Object.keys(keys).forEach(appear);
		await sleep(1500);
		for (const k of Object.keys(keys)) assert.ok(images.get(k), `key ${k} drawn`);
		// that source to preview: its key turns into PREVIEW
		press("k1");
		await sleep(900);
		let st = await mixerState();
		assert.equal(st.preview, first.id);
		assert.ok(texts(svgOf(images.get("k1"))).includes("PREVIEW"), texts(svgOf(images.get("k1"))).join("|"));
		// REC on, key shows time, then off
		press("k3");
		await sleep(1500);
		st = await mixerState();
		assert.equal(st.rec.on, true);
		assert.match(texts(svgOf(images.get("k3"))).join("|"), /00:00:0\d/);
		press("k3");
		await sleep(900);
		assert.equal((await mixerState()).rec.on, false);
		// layout, PiP shape, tool, transition
		press("k4");
		press("k6");
		press("k7");
		press("k8");
		await sleep(900);
		st = await mixerState();
		assert.equal(st.layout.kind, "split");
		const pip = st.pips.find((p) => p.slot === 2);
		assert.equal(pip.on, true);
		assert.equal(pip.shape, "circle");
		assert.equal(st.ink_tool, "laser");
		assert.equal(st.transition, "WIPE");
		assert.ok(texts(svgOf(images.get("k4"))).includes("Đang dùng"));
		assert.ok(texts(svgOf(images.get("k7"))).includes("Đang bật"));
		// laser again turns it off
		press("k7");
		await sleep(700);
		assert.equal((await mixerState()).ink_tool, "off");
		// status key shows fps
		assert.match(texts(svgOf(images.get("k5"))).join("|"), /FPS/);
		assert.equal(alerts.length, 0);
	} finally {
		proc.kill();
		wss.close();
	}
});
