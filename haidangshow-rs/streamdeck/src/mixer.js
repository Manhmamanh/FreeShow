// Connection to Haidangshow Mixer's LAN control server.
import { parseLink } from "../../assets/deck/deck.js";

export class Mixer {
	constructor() {
		this.host = "127.0.0.1";
		this.port = 8090;
		this.key = "";
		this.state = null;
		this.ok = false;
		this.error = "Chưa nhập link mixer";
		this.onChange = null;
		this.timer = null;
		this.busy = false;
		this.lastJson = "";
	}

	get configured() {
		return !!this.key;
	}

	/** "http://192.168.1.5:8090/?k=KEY" (from the app: Lớp phủ → Điều khiển từ xa → Stream Deck) */
	setLink(link) {
		const p = parseLink(link);
		if (p && p.key) {
			const changed = p.host !== this.host || p.port !== this.port || p.key !== this.key;
			Object.assign(this, p);
			if (changed) {
				this.lastJson = "";
				this.error = "";
			}
		} else {
			this.key = "";
			this.ok = false;
			this.state = null;
			this.error = link ? "Link không đúng (cần dạng http://IP:8090/?k=MÃ)" : "Chưa nhập link mixer";
		}
	}

	base() {
		return `http://${this.host.includes(":") ? `[${this.host}]` : this.host}:${this.port}`;
	}

	/** poll the state while keys are visible */
	wanted(on) {
		if (on && !this.timer) {
			this.timer = setInterval(() => this.poll(), 400);
			this.poll();
		} else if (!on && this.timer) {
			clearInterval(this.timer);
			this.timer = null;
		}
	}

	async poll() {
		if (!this.configured) {
			if (this.ok || this.state) {
				this.ok = false;
				this.state = null;
				this.onChange?.();
			}
			return;
		}
		if (this.busy) return;
		this.busy = true;
		const wasOk = this.ok;
		try {
			const r = await fetch(`${this.base()}/api/state?k=${encodeURIComponent(this.key)}`, { cache: "no-store", signal: AbortSignal.timeout(1500) });
			if (r.status === 403) throw new Error("Sai mã truy cập: copy lại link trong app");
			if (!r.ok) throw new Error(`Mixer trả lỗi ${r.status}`);
			const text = await r.text();
			if (text !== this.lastJson) {
				this.lastJson = text;
				this.state = JSON.parse(text);
				this.ok = true;
				this.error = "";
				this.onChange?.();
			} else if (!wasOk) {
				this.ok = true;
				this.onChange?.();
			}
		} catch (e) {
			this.ok = false;
			this.lastJson = "";
			this.error = e.name === "TimeoutError" || e.cause ? "Không thấy mixer: mở app, bật Điều khiển từ xa, cùng mạng" : e.message;
			if (wasOk) this.onChange?.();
		} finally {
			this.busy = false;
		}
	}

	async send(query) {
		const r = await fetch(`${this.base()}/api/cmd?k=${encodeURIComponent(this.key)}&${query}`, { cache: "no-store", signal: AbortSignal.timeout(2000) });
		if (!r.ok) throw new Error(`Mixer trả lỗi ${r.status}`);
	}

	statusText() {
		if (this.ok) {
			const n = this.state?.inputs?.length ?? 0;
			return `Đã kết nối ${this.host}:${this.port} · ${n} nguồn hình`;
		}
		return this.error || "Chưa kết nối";
	}
}
