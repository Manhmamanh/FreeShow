// Haidangshow Mixer plugin for Stream Deck (keys on a Stream Deck device or Stream Deck Mobile).
// Every key reads the mixer state (GET /api/state) to show live tally / time / scores and sends
// its command (GET /api/cmd) when pressed. The buttons are the same as the mixer's /deck page.
import streamDeck, { SingletonAction } from "@elgato/streamdeck";
import { ACTIONS, faceOf, keyDataUrl, toQuery, withDefaults } from "../../assets/deck/deck.js";
import { Mixer } from "./mixer.js";

const PREFIX = "com.haidangshow.mixer.";
const mixer = new Mixer();

/** visible keys: action instance id -> { id, action, settings, last } */
const visible = new Map();
let blinkOff = false;

function render(entry) {
	const face = faceOf(entry.id, entry.settings, mixer.ok ? mixer.state : null);
	const url = keyDataUrl(face, !!face.blink && blinkOff);
	if (url !== entry.last) {
		entry.last = url;
		entry.action.setImage(url).catch(() => {});
	}
}
const renderAll = () => visible.forEach(render);

class DeckAction extends SingletonAction {
	constructor(id) {
		super();
		this.id = id;
		this.manifestId = PREFIX + id;
	}

	onWillAppear(ev) {
		if (!ev.action.isKey()) return;
		const entry = { id: this.id, action: ev.action, settings: ev.payload.settings || {}, last: "" };
		visible.set(ev.action.id, entry);
		render(entry);
		mixer.wanted(visible.size > 0);
	}

	onWillDisappear(ev) {
		visible.delete(ev.action.id);
		mixer.wanted(visible.size > 0);
	}

	onDidReceiveSettings(ev) {
		const entry = visible.get(ev.action.id);
		if (entry) {
			entry.settings = ev.payload.settings || {};
			entry.last = "";
			render(entry);
		}
	}

	async onKeyDown(ev) {
		const settings = withDefaults(this.id, ev.payload.settings);
		const cmds = ACTIONS[this.id].run(settings, mixer.state);
		if (!cmds.length) {
			await mixer.poll();
			renderAll();
			return;
		}
		if (!mixer.configured) {
			await ev.action.showAlert();
			return;
		}
		try {
			for (const c of cmds) await mixer.send(toQuery(c));
		} catch (e) {
			streamDeck.logger.warn(`command failed: ${e.message}`);
			await ev.action.showAlert();
		}
		setTimeout(async () => {
			await mixer.poll();
			renderAll();
		}, 120);
	}

	/** messages from the property inspector */
	async onSendToPlugin(ev) {
		const p = ev.payload || {};
		if (p.event === "hello" || p.event === "test") {
			if (p.link !== undefined) mixer.setLink(p.link);
			await mixer.poll();
			renderAll();
			await streamDeck.ui.sendToPropertyInspector({
				event: "status",
				ok: mixer.ok,
				text: mixer.statusText(),
				inputs: mixer.state?.inputs?.map((i) => ({ n: i.n, name: i.name })) || [],
				audio: mixer.state?.audio?.map((i) => ({ n: i.n, name: i.name })) || [],
			});
		}
	}
}

for (const id of Object.keys(ACTIONS)) streamDeck.actions.registerAction(new DeckAction(id));

// connection settings are shared by every key ("Link mixer" in the property inspector)
streamDeck.settings.onDidReceiveGlobalSettings((ev) => {
	mixer.setLink(ev.settings?.link || "");
	mixer.poll().then(renderAll);
});

mixer.onChange = renderAll;
setInterval(() => {
	blinkOff = !blinkOff;
	visible.forEach((e) => {
		if (e.last && faceOf(e.id, e.settings, mixer.ok ? mixer.state : null).blink) render(e);
	});
}, 700);

await streamDeck.connect();
const g = await streamDeck.settings.getGlobalSettings();
mixer.setLink(g?.link || "");
mixer.wanted(visible.size > 0);
