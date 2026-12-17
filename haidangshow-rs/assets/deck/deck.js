// Haidangshow deck: one catalogue of buttons shared by the /deck web page and the Stream Deck
// plugin. Each button knows which mixer command it sends (`run`) and how its key looks for the
// current mixer state (`face`); `keySvg` draws the key (144 x 144) the same way on both.
//
// Mixer state: GET /api/state?k=KEY   Commands: GET /api/cmd?k=KEY&action=…

const TOOL_NAMES = {
	pointer: "Con trỏ", laser: "Laser", spotlight: "Tiêu điểm", zoom: "Phóng to", pen: "Bút", highlighter: "Bút dạ",
	chalk: "Phấn", eraser: "Tẩy", circle: "Khoanh", underline: "Gạch chân", arrow: "Mũi tên", rect: "Khung", text: "Chữ",
};
const OVERLAY_NAMES = { logo: "Logo", info: "Ngày giờ", timer: "Đồng hồ", score: "Tỷ số", lower: "Tên/Chức danh", ticker: "Chữ chạy", all: "Tắt lớp phủ" };
const LAYOUT_NAMES = { full: "Toàn màn", split: "Chia đôi", wide: "Nội dung lớn", sidebar: "Cột khách", grid: "Lưới khách", next: "Bố cục kế" };
const SHAPE_NAMES = { rect: "Chữ nhật", square: "Vuông", circle: "Tròn", diamond: "Thoi", portrait: "Dọc" };
const TRANSITIONS = ["next", "CUT", "FADE", "WIPE", "SLIDE", "PUSH", "ZOOM"];

const opt = (o) => Object.entries(o).map(([value, label]) => ({ value, label }));
const nums = (n, prefix) => Array.from({ length: n }, (_, i) => ({ value: String(i + 1), label: `${prefix} ${i + 1}` }));

/** input by number (n = position in the source list, from 1) */
function inputAt(st, n) {
	return st?.inputs?.find((i) => i.n === Number(n)) || st?.audio?.find((i) => i.n === Number(n));
}

/**
 * Buttons. `fields` are the settings of a key (Stream Deck property inspector / deck editor).
 * face(): { icon, label, sub, tone, big } — tone: idle | red | green | orange | blue | yellow | dim
 */
export const ACTIONS = {
	source: {
		name: "Nguồn hình",
		tooltip: "Chọn nguồn vào Preview, hoặc đưa thẳng lên Program",
		fields: [
			{ key: "n", label: "Nguồn số", type: "select", options: nums(16, "Nguồn"), default: "1" },
			{ key: "mode", label: "Khi bấm", type: "select", options: opt({ preview: "Đưa vào Preview", program: "Lên Program (CUT)", auto: "Lên Program (AUTO)" }), default: "preview" },
		],
		run: (s) => (s.mode === "preview" || !s.mode ? [{ action: "preview", n: s.n || 1 }] : [{ action: "program", n: s.n || 1, tr: s.mode === "auto" ? "auto" : "cut" }]),
		face: (s, st) => {
			const inp = inputAt(st, s.n || 1);
			if (!inp) return { icon: "cam", label: `Nguồn ${s.n || 1}`, sub: st ? "Chưa có" : "", tone: "dim" };
			// music / microphone sources only have sound: a press plays or stops them
			if (inp.audio_only) {
				const music = inp.kind === "Nhạc";
				return { icon: music ? "music" : "mic", label: inp.name, sub: music ? (inp.playing ? "▶ Đang phát" : "Bấm để phát") : inp.muted ? "Đang tắt tiếng" : "Micro", tone: inp.playing ? "green" : "idle", ring: inp.playing ? "green" : null };
			}
			const pgm = st.program === inp.id, pvw = st.preview === inp.id;
			return { icon: "cam", label: inp.name, sub: pgm ? "● ON AIR" : pvw ? "PREVIEW" : `Nguồn ${inp.n}`, tone: pgm ? "red" : pvw ? "green" : "idle", ring: pgm ? "red" : pvw ? "green" : null };
		},
	},
	cut: {
		name: "CUT",
		tooltip: "Chuyển Preview lên Program ngay lập tức",
		fields: [],
		run: () => [{ action: "cut" }],
		face: (s, st) => ({ text: "CUT", sub: st?.locked ? "Đang khoá" : "Chuyển ngay", tone: st?.locked ? "dim" : "red" }),
	},
	auto: {
		name: "AUTO",
		tooltip: "Chuyển cảnh với hiệu ứng đang chọn",
		fields: [],
		run: () => [{ action: "auto" }],
		face: (s, st) => ({ text: "AUTO", sub: st?.in_transition ? "Đang chuyển…" : st?.transition || "", tone: st?.in_transition ? "yellow" : "orange" }),
	},
	ftb: {
		name: "Màn đen (FTB)",
		tooltip: "Mờ dần về màn đen, bấm lần nữa để hiện lại",
		fields: [],
		run: () => [{ action: "ftb" }],
		face: (s, st) => ({ icon: "ftb", label: "FTB", sub: st?.ftb ? "Đang đen" : "Màn đen", tone: st?.ftb ? "red" : "idle" }),
	},
	transition: {
		name: "Kiểu chuyển cảnh",
		tooltip: "Đổi hiệu ứng dùng cho AUTO",
		fields: [{ key: "kind", label: "Kiểu", type: "select", options: TRANSITIONS.map((t) => ({ value: t, label: t === "next" ? "Lần lượt (bấm để đổi)" : t })), default: "next" }],
		run: (s) => [{ action: "transition", kind: s.kind || "next" }],
		face: (s, st) => {
			const k = s.kind && s.kind !== "next" ? s.kind : st?.transition || "FADE";
			const active = st && st.transition === k;
			return { icon: "swap", label: k, sub: s.kind && s.kind !== "next" ? (active ? "Đang dùng" : "Chọn") : "Đổi kiểu", tone: active && s.kind !== "next" ? "orange" : "idle" };
		},
	},
	rec: {
		name: "Ghi hình (REC)",
		tooltip: "Bắt đầu / dừng ghi hình Program",
		fields: [],
		run: () => [{ action: "rec" }],
		face: (s, st) => (st?.rec?.on ? { icon: "rec", label: "REC", sub: st.rec.text, tone: "red", blink: true } : { icon: "rec", label: "REC", sub: "Bấm để ghi", tone: "idle" }),
	},
	live: {
		name: "Livestream (LIVE)",
		tooltip: "Bắt đầu / dừng phát trực tiếp tới các nơi đã cài",
		fields: [],
		run: () => [{ action: "live" }],
		face: (s, st) => {
			const l = st?.live;
			if (l?.on) return { icon: "live", label: "LIVE", sub: l.text, tone: l.health?.level >= 2 ? "yellow" : "red", blink: true };
			if (l?.want) return { icon: "live", label: "LIVE", sub: "Đang nối lại…", tone: "yellow" };
			return { icon: "live", label: "LIVE", sub: "Bấm để phát", tone: "idle" };
		},
	},
	slide: {
		name: "Chuyển slide",
		tooltip: "Trang trước / trang sau của tài liệu đang chiếu",
		fields: [{ key: "dir", label: "Hướng", type: "select", options: opt({ next: "Trang sau ▶", prev: "◀ Trang trước" }), default: "next" }],
		run: (s) => [{ action: "page", delta: s.dir === "prev" ? -1 : 1 }],
		face: (s, st) => ({ icon: s.dir === "prev" ? "prev" : "next", label: s.dir === "prev" ? "Trang trước" : "Trang sau", sub: st?.page ? `Trang ${st.page.page}` : "", tone: st?.page ? "blue" : "idle" }),
	},
	tool: {
		name: "Công cụ trình chiếu",
		tooltip: "Bật / tắt laser, bút, phấn, tiêu điểm, phóng to… trên Program",
		fields: [{ key: "tool", label: "Công cụ", type: "select", options: opt(TOOL_NAMES), default: "laser" }],
		run: (s, st) => [{ action: "ink", tool: st?.ink_tool === (s.tool || "laser") ? "off" : s.tool || "laser" }],
		face: (s, st) => {
			const t = s.tool || "laser";
			const on = st?.ink_tool === t;
			return { icon: t, label: TOOL_NAMES[t] || t, sub: on ? "Đang bật" : "", tone: on ? "orange" : "idle" };
		},
	},
	ink: {
		name: "Xoá / hoàn tác nét vẽ",
		tooltip: "Xoá hết nét vẽ, hoàn tác nét cuối hoặc tắt công cụ",
		fields: [{ key: "op", label: "Việc", type: "select", options: opt({ clear: "Xoá hết nét vẽ", undo: "Hoàn tác nét cuối", off: "Tắt công cụ" }), default: "clear" }],
		run: (s) => [s.op === "off" ? { action: "ink", tool: "off" } : { action: "ink", op: s.op || "clear" }],
		face: (s, st) => {
			const op = s.op || "clear";
			const label = { clear: "Xoá vẽ", undo: "Hoàn tác", off: "Tắt công cụ" }[op];
			return { icon: op === "undo" ? "undo" : op === "off" ? "off" : "trash", label, sub: op === "off" ? (st && st.ink_tool !== "off" ? TOOL_NAMES[st.ink_tool] || "" : "") : st ? `${st.ink_strokes || 0} nét` : "", tone: "idle" };
		},
	},
	layout: {
		name: "Bố cục",
		tooltip: "Chia đôi diễn giả/nội dung, cột khách, lưới khách…",
		fields: [{ key: "kind", label: "Bố cục", type: "select", options: opt(LAYOUT_NAMES), default: "split" }],
		run: (s) => [{ action: "layout", kind: s.kind || "split" }],
		face: (s, st) => {
			const k = s.kind || "split";
			const cur = st?.layout?.kind;
			if (k === "next") return { icon: "layout-split", label: "Bố cục", sub: LAYOUT_NAMES[cur] || "", tone: "idle" };
			return { icon: `layout-${k}`, label: LAYOUT_NAMES[k], sub: cur === k ? "Đang dùng" : "", tone: cur === k ? "orange" : "idle" };
		},
	},
	pip: {
		name: "Khung hình nhỏ (PiP)",
		tooltip: "Bật / tắt PiP, đổi hình dạng hoặc nguồn",
		fields: [
			{ key: "slot", label: "PiP số", type: "select", options: nums(4, "PiP"), default: "1" },
			{ key: "op", label: "Khi bấm", type: "select", options: opt({ toggle: "Bật / tắt", on: "Luôn bật", off: "Luôn tắt" }), default: "toggle" },
			{ key: "shape", label: "Hình dạng", type: "select", options: [{ value: "", label: "Giữ nguyên" }, ...opt(SHAPE_NAMES)], default: "" },
			{ key: "n", label: "Nguồn", type: "select", options: [{ value: "", label: "Giữ nguyên" }, ...nums(16, "Nguồn")], default: "" },
		],
		run: (s) => {
			const q = { action: "pip", slot: s.slot || 1, op: s.op || "toggle" };
			if (s.shape) q.shape = s.shape;
			if (s.n) q.n = s.n;
			return [q];
		},
		face: (s, st) => {
			const p = st?.pips?.find((x) => x.slot === Number(s.slot || 1));
			const shape = s.shape || p?.shape || "rect";
			return { icon: `pip-${shape}`, label: `PiP ${s.slot || 1}`, sub: p?.on ? p.name || "Đang bật" : p?.set ? "Đang tắt" : "Chưa đặt", tone: p?.on ? "orange" : "idle" };
		},
	},
	overlay: {
		name: "Lớp phủ",
		tooltip: "Bật / tắt logo, ngày giờ, tỷ số, tên – chức danh, chữ chạy",
		fields: [{ key: "item", label: "Lớp phủ", type: "select", options: opt(OVERLAY_NAMES), default: "lower" }],
		run: (s) => [s.item === "all" ? { action: "show", item: "all", on: "0" } : { action: "show", item: s.item || "lower" }],
		face: (s, st) => {
			const it = s.item || "lower";
			const on = it !== "all" && !!st?.overlays?.[it]?.enabled;
			const sub = it === "lower" ? st?.overlays?.lower?.name || "" : on ? "Đang hiện" : "Đang ẩn";
			return { icon: it === "all" ? "off" : "layers", label: OVERLAY_NAMES[it], sub: it === "all" ? "" : sub, tone: on ? "orange" : "idle" };
		},
	},
	names: {
		name: "Tên kế tiếp",
		tooltip: "Danh sách tên khách / chữ chạy từ Excel, CSV, Google Sheets: tên kế tiếp, tên trước, tải lại",
		fields: [
			{ key: "target", label: "Danh sách", type: "select", options: opt({ lower: "Tên khách (lower third)", ticker: "Chữ chạy" }), default: "lower" },
			{ key: "op", label: "Khi bấm", type: "select", options: opt({ next: "Tên kế tiếp", prev: "Tên trước", reload: "Tải lại danh sách" }), default: "next" },
		],
		run: (s) => [{ action: "data", target: s.target || "lower", op: s.op || "next" }],
		face: (s, st) => {
			const d = st?.data?.[s.target || "lower"];
			const label = { next: "Tên kế tiếp", prev: "Tên trước", reload: "Tải lại" }[s.op || "next"];
			if (!d?.active) return { icon: "list", label, sub: st ? "Chưa có danh sách" : "", tone: "dim" };
			const name = (s.target || "lower") === "lower" ? st?.overlays?.lower?.name || "" : "";
			return { icon: s.op === "reload" ? "undo" : s.op === "prev" ? "prev" : "next", label, sub: `${d.row}/${d.rows}${name ? " · " + name : ""}`, tone: "blue" };
		},
	},
	timer: {
		name: "Đồng hồ / bấm giờ",
		tooltip: "Chạy / dừng / đặt lại đồng hồ đếm giờ hoặc giờ trận đấu",
		fields: [
			{ key: "which", label: "Đồng hồ", type: "select", options: opt({ timer: "Đồng hồ đếm giờ", match: "Giờ trận đấu" }), default: "timer" },
			{ key: "op", label: "Khi bấm", type: "select", options: opt({ toggle: "Chạy / dừng", reset: "Đặt lại" }), default: "toggle" },
		],
		run: (s) => [{ action: s.which === "match" ? "match" : "timer", op: s.op || "toggle" }],
		face: (s, st) => {
			const match = s.which === "match";
			const running = match ? st?.match_running : st?.timer_running;
			const t = match ? st?.match_clock : st?.timer;
			return { big: t || "--:--", label: s.op === "reset" ? "Đặt lại" : match ? "Giờ trận" : "Đếm giờ", tone: running ? "green" : "idle" };
		},
	},
	score: {
		name: "Tỷ số",
		tooltip: "Cộng / trừ điểm, ghi điểm theo luật môn thể thao, hoàn tác, sang set",
		fields: [
			{ key: "team", label: "Đội", type: "select", options: opt({ a: "Đội A (trái)", b: "Đội B (phải)" }), default: "a" },
			{ key: "op", label: "Khi bấm", type: "select", options: opt({ point: "Thắng 1 pha (theo luật)", plus: "+1 điểm", minus: "−1 điểm", undo: "Hoàn tác", next_set: "Sang set mới", swap: "Đổi sân" }), default: "point" },
		],
		run: (s) => {
			const team = s.team === "b" ? "b" : "a";
			switch (s.op) {
				case "plus": return [{ action: "score", team, delta: 1 }];
				case "minus": return [{ action: "score", team, delta: -1 }];
				case "undo": return [{ action: "undo" }];
				case "next_set": return [{ action: "next_set" }];
				case "swap": return [{ action: "swap" }];
				default: return [{ action: "point", team }];
			}
		},
		face: (s, st) => {
			const i = s.team === "b" ? 1 : 0;
			const sc = st?.overlays?.score;
			const name = sc ? (i ? sc.team_b : sc.team_a) || (i ? "Đội B" : "Đội A") : i ? "Đội B" : "Đội A";
			if (["undo", "next_set", "swap"].includes(s.op)) {
				const label = { undo: "Hoàn tác", next_set: "Set mới", swap: "Đổi sân" }[s.op];
				return { icon: s.op === "undo" ? "undo" : s.op === "swap" ? "swap" : "next", label, sub: st?.board?.call || "", tone: "idle" };
			}
			const pts = st?.board?.points?.[i] ?? "–";
			const sign = s.op === "minus" ? "−1 " : s.op === "plus" ? "+1 " : "";
			return { big: String(pts), label: `${sign}${name}`, sub: st?.board?.has_sets ? `Set ${(st.board.sets_won || [0, 0])[i]}` : st?.board?.period || "", tone: s.op === "minus" ? "idle" : i ? "blue" : "orange" };
		},
	},
	mute: {
		name: "Tắt / bật tiếng",
		tooltip: "Tắt / bật tiếng một nguồn (micro, video, khách mời…)",
		fields: [{ key: "n", label: "Nguồn số", type: "select", options: nums(16, "Nguồn"), default: "1" }],
		run: (s) => [{ action: "mute", n: s.n || 1 }],
		face: (s, st) => {
			const inp = st?.audio?.find((i) => i.n === Number(s.n || 1)) || inputAt(st, s.n || 1);
			if (!inp) return { icon: "mic", label: `Nguồn ${s.n || 1}`, sub: st ? "Chưa có" : "", tone: "dim" };
			return { icon: inp.muted ? "mic-off" : "mic", label: inp.name, sub: inp.muted ? "Đang tắt tiếng" : "Đang có tiếng", tone: inp.muted ? "red" : "green" };
		},
	},
	lock: {
		name: "Khoá Program",
		tooltip: "Khoá để không ai lỡ tay chuyển cảnh",
		fields: [],
		run: () => [{ action: "lock" }],
		face: (s, st) => ({ icon: "lock", label: st?.locked ? "Đang khoá" : "Khoá", sub: st?.locked ? "Bấm để mở" : "Program", tone: st?.locked ? "red" : "idle" }),
	},
	status: {
		name: "Trạng thái",
		tooltip: "Xem FPS, tín hiệu, thời gian on-air, âm thanh",
		fields: [],
		run: () => [],
		face: (s, st) => {
			const x = st?.status;
			if (!x) return { icon: "pulse", label: "Trạng thái", sub: "", tone: "dim" };
			const tone = x.signal >= 2 ? "red" : x.signal === 1 ? "yellow" : "green";
			return { big: `${Math.round(x.fps)}`, label: "FPS", sub: `${x.on_air_text} · ${x.sound ? "có tiếng" : "im lặng"}`, tone };
		},
	},
	custom: {
		name: "Lệnh tuỳ chỉnh",
		tooltip: "Gửi lệnh bất kỳ, ví dụ: action=show&item=logo",
		fields: [
			{ key: "label", label: "Tên nút", type: "text", default: "Lệnh" },
			{ key: "query", label: "Lệnh", type: "text", default: "action=show&item=logo" },
		],
		run: (s) => (s.query ? [Object.fromEntries(new URLSearchParams(s.query.replace(/^\?/, "")))] : []),
		face: (s) => ({ icon: "bolt", label: s.label || "Lệnh", sub: "", tone: "idle" }),
	},
};

/** query string for one command (without the key) */
export function toQuery(cmd) {
	return Object.entries(cmd)
		.filter(([, v]) => v !== undefined && v !== null && v !== "")
		.map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`)
		.join("&");
}

/** settings with the field defaults filled in */
export function withDefaults(id, settings) {
	const out = { ...(settings || {}) };
	for (const f of ACTIONS[id]?.fields || []) if (out[f.key] === undefined) out[f.key] = f.default;
	return out;
}

/** the key face of a button, or a grey "not connected" face */
export function faceOf(id, settings, state) {
	const a = ACTIONS[id];
	if (!a) return { icon: "bolt", label: "?", tone: "dim" };
	const f = a.face(withDefaults(id, settings), state);
	if (!state && id !== "custom") return { ...f, tone: "dim", sub: "Chưa nối mixer", ring: null, blink: false };
	return f;
}

// ------------------------------------------------------------------ drawing

const TONES = {
	idle: ["#1e2a40", "#131b2c", "#ffffff"],
	dim: ["#1a1f29", "#11151c", "#7d8796"],
	red: ["#e5293f", "#9e1023", "#ffffff"],
	green: ["#1fae5c", "#0d6b35", "#ffffff"],
	orange: ["#F37021", "#b4480b", "#ffffff"],
	blue: ["#1d5fa8", "#003A70", "#ffffff"],
	yellow: ["#f2b705", "#a87700", "#1a1300"],
};
const RING = { red: "#ff4d5e", green: "#2ee07a" };

/** 24 x 24 line icons (stroke = currentColor) */
const ICONS = {
	cut: '<circle cx="6" cy="18" r="3"/><circle cx="18" cy="18" r="3"/><path d="M8.2 15.8L19 4M15.8 15.8L5 4"/>',
	timer: '<circle cx="12" cy="13.5" r="7.5"/><path d="M12 9.5v4l2.8 1.8M9 2.5h6M12 2.5V6"/>',
	score: '<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M12 6v12M6.5 10v4M17.5 10v4"/>',
	list: '<path d="M8 6h13M8 12h13M8 18h13"/><circle cx="3.5" cy="6" r="1" fill="currentColor"/><circle cx="3.5" cy="12" r="1" fill="currentColor"/><circle cx="3.5" cy="18" r="1" fill="currentColor"/>',
	music: '<path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>',
	cam: '<rect x="2.5" y="6" width="13" height="12" rx="2.5"/><path d="M15.5 10.5l6-3.5v10l-6-3.5z"/>',
	ftb: '<circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor"/>',
	swap: '<path d="M4 8h14l-3.5-3.5M20 16H6l3.5 3.5"/>',
	rec: '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="5" fill="currentColor"/>',
	live: '<circle cx="12" cy="12" r="2.2" fill="currentColor"/><path d="M8 8a5.6 5.6 0 0 0 0 8M16 8a5.6 5.6 0 0 1 0 8M5 5a9.9 9.9 0 0 0 0 14M19 5a9.9 9.9 0 0 1 0 14"/>',
	prev: '<path d="M15 4l-8 8 8 8"/>',
	next: '<path d="M9 4l8 8-8 8"/>',
	pointer: '<path d="M5 3l13 7-5.5 1.8L10 18z"/>',
	laser: '<circle cx="12" cy="12" r="3" fill="currentColor"/><path d="M12 2v4M12 18v4M2 12h4M18 12h4M5 5l2.5 2.5M16.5 16.5L19 19M19 5l-2.5 2.5M7.5 16.5L5 19"/>',
	spotlight: '<circle cx="12" cy="12" r="6"/><path d="M2 2l5.5 5.5M22 2l-5.5 5.5M2 22l5.5-5.5M22 22l-5.5-5.5"/>',
	zoom: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21M10.5 7.5v6M7.5 10.5h6"/>',
	pen: '<path d="M4 20l1.2-4.6L16 4.6l3.4 3.4L8.6 18.8z"/><path d="M13.8 6.8l3.4 3.4"/>',
	highlighter: '<path d="M5 19h6M8 15l9-9 2 2-9 9H8z"/><path d="M3 21h18" opacity=".5"/>',
	chalk: '<path d="M5 17L16 6l3 3L8 20z"/><path d="M3 21c3 0 4-1 6-1" stroke-dasharray="1.5 2"/>',
	eraser: '<path d="M8 20l-4.5-4.5L14 5l6 6-9 9z"/><path d="M8 20h12M9 10l6 6"/>',
	circle: '<ellipse cx="12" cy="12" rx="9.5" ry="7"/>',
	underline: '<path d="M6 4v7a6 6 0 0 0 12 0V4M4 21h16"/>',
	arrow: '<path d="M4 20L19 5M10 5h9v9"/>',
	rect: '<rect x="3.5" y="5.5" width="17" height="13" rx="1.5"/>',
	text: '<path d="M5 6V4h14v2M12 4v16M9 20h6"/>',
	trash: '<path d="M4 7h16M10 7V4h4v3M6 7l1 13h10l1-13"/>',
	undo: '<path d="M9 14L4 9l5-5"/><path d="M4 9h10a6 6 0 0 1 0 12h-3"/>',
	off: '<circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/>',
	layers: '<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 13l9 5 9-5"/>',
	lock: '<rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8 10.5V7.5a4 4 0 0 1 8 0v3"/>',
	mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>',
	"mic-off": '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M3 3l18 18"/>',
	pulse: '<path d="M2 12h4l2.5-6 4 12 2.5-6H22"/>',
	bolt: '<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>',
	"layout-full": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/>',
	"layout-split": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><path d="M12 5v14"/>',
	"layout-wide": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><rect x="5" y="7.5" width="9" height="9" rx="1" fill="currentColor" opacity=".35"/><path d="M16 9h3M16 12h3M16 15h3"/>',
	"layout-sidebar": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><path d="M15.5 5v14M15.5 9.7h6M15.5 14.3h6"/>',
	"layout-grid": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><path d="M12 5v14M2.5 12h19"/>',
	"layout-next": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><path d="M12 5v14"/>',
	"pip-rect": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><rect x="12.5" y="11.5" width="7" height="5" rx="1" fill="currentColor"/>',
	"pip-square": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><rect x="13.5" y="10.5" width="6" height="6" fill="currentColor"/>',
	"pip-circle": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><circle cx="16.5" cy="13.5" r="3.4" fill="currentColor"/>',
	"pip-diamond": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><path d="M16.5 9.5l4 4-4 4-4-4z" fill="currentColor"/>',
	"pip-portrait": '<rect x="2.5" y="5" width="19" height="14" rx="1.5"/><rect x="14.5" y="8" width="5" height="9" rx="1" fill="currentColor"/>',
};

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

/** shorten to what fits a key line */
function fit(text, max) {
	const t = String(text ?? "");
	return [...t].length > max ? [...t].slice(0, max - 1).join("") + "…" : t;
}

/** font size so a line fits about 124 px */
function sizeFor(text, base, min, room = 230) {
	const n = [...String(text ?? "")].length;
	return Math.max(min, Math.min(base, Math.floor(room / Math.max(n, 1))));
}

/**
 * SVG of a key face, 144 x 144 (Stream Deck @2x key size).
 * `blinkOff` draws the alternate frame of a blinking key (REC / LIVE).
 */
export function keySvg(face, blinkOff = false) {
	const [c1, c2, fg] = TONES[face.tone] || TONES.idle;
	const font = "-apple-system,BlinkMacSystemFont,'SF Pro Display','Helvetica Neue',Arial,sans-serif";
	const parts = [];
	parts.push(`<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144">`);
	parts.push(`<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${c1}"/><stop offset="1" stop-color="${c2}"/></linearGradient></defs>`);
	parts.push(`<rect width="144" height="144" fill="#0b0f17"/>`);
	parts.push(`<rect x="0" y="0" width="144" height="144" rx="18" fill="url(#g)"${face.blink && blinkOff ? ' opacity="0.55"' : ""}/>`);
	if (face.ring && RING[face.ring]) parts.push(`<rect x="4" y="4" width="136" height="136" rx="15" fill="none" stroke="${RING[face.ring]}" stroke-width="7"/>`);
	const label = fit(face.label, 14);
	const sub = fit(face.sub, 16);
	if (face.text) {
		const s = sizeFor(face.text, 44, 24, 168);
		parts.push(`<text x="72" y="${sub ? 82 : 88}" text-anchor="middle" font-family="${font}" font-weight="800" font-size="${s}" fill="${fg}">${esc(face.text)}</text>`);
		if (sub) parts.push(`<text x="72" y="118" text-anchor="middle" font-family="${font}" font-weight="600" font-size="${sizeFor(sub, 18, 13)}" fill="${fg}" opacity="0.85">${esc(sub)}</text>`);
	} else if (face.big !== undefined) {
		const s = sizeFor(face.big, 54, 26, 200);
		parts.push(`<text x="72" y="70" text-anchor="middle" font-family="${font}" font-weight="800" font-size="${s}" fill="${fg}">${esc(face.big)}</text>`);
		parts.push(`<text x="72" y="100" text-anchor="middle" font-family="${font}" font-weight="700" font-size="${sizeFor(label, 19, 12)}" fill="${fg}">${esc(label)}</text>`);
		if (sub) parts.push(`<text x="72" y="124" text-anchor="middle" font-family="${font}" font-weight="600" font-size="${sizeFor(sub, 16, 12)}" fill="${fg}" opacity="0.8">${esc(sub)}</text>`);
	} else {
		const icon = ICONS[face.icon] || ICONS.bolt;
		parts.push(`<g transform="translate(46 ${sub ? 14 : 22}) scale(2.17)" fill="none" stroke="${fg}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" color="${fg}">${icon}</g>`);
		parts.push(`<text x="72" y="${sub ? 100 : 112}" text-anchor="middle" font-family="${font}" font-weight="700" font-size="${sizeFor(label, 21, 13)}" fill="${fg}">${esc(label)}</text>`);
		if (sub) parts.push(`<text x="72" y="124" text-anchor="middle" font-family="${font}" font-weight="600" font-size="${sizeFor(sub, 16, 12)}" fill="${fg}" opacity="0.85">${esc(sub)}</text>`);
	}
	parts.push(`</svg>`);
	return parts.join("");
}

/** a bare line icon (action list icons of the Stream Deck app) */
export function iconSvg(name, px = 40, color = "#ffffff") {
	return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 24 24"><g fill="none" stroke="${color}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" color="${color}">${ICONS[name] || ICONS.bolt}</g></svg>`;
}

/** the icon a button shows in lists (first face with no mixer state) */
export function listIcon(id) {
	const f = ACTIONS[id]?.face(withDefaults(id, {}), null) || {};
	return f.icon || { cut: "cut", auto: "swap", timer: "timer", score: "score", status: "pulse" }[id] || "bolt";
}

/** data URL for Stream Deck setImage / an <img> */
export function keyDataUrl(face, blinkOff = false) {
	return "data:image/svg+xml," + encodeURIComponent(keySvg(face, blinkOff));
}

/** parse the remote link shown in the app ("http://192.168.1.5:8090/?k=ABC") */
export function parseLink(text) {
	try {
		const u = new URL(String(text).trim());
		return { host: u.hostname, port: Number(u.port) || 8090, key: u.searchParams.get("k") || "" };
	} catch {
		return null;
	}
}

/**
 * Default 5 x 3 pages (Stream Deck MK.2 / Stream Deck Mobile 15 keys), used by the /deck page
 * and documented for the Stream Deck profile. null = empty key.
 */
export const DEFAULT_PAGES = [
	{
		name: "Điều khiển",
		keys: [
			["source", { n: "1" }], ["source", { n: "2" }], ["source", { n: "3" }], ["source", { n: "4" }], ["status", {}],
			["source", { n: "5" }], ["source", { n: "6" }], ["transition", { kind: "next" }], ["auto", {}], ["cut", {}],
			["rec", {}], ["live", {}], ["layout", { kind: "next" }], ["pip", { slot: "1" }], ["ftb", {}],
		],
	},
	{
		name: "Trình chiếu",
		keys: [
			["slide", { dir: "prev" }], ["slide", { dir: "next" }], ["tool", { tool: "laser" }], ["tool", { tool: "pen" }], ["tool", { tool: "spotlight" }],
			["tool", { tool: "circle" }], ["tool", { tool: "arrow" }], ["tool", { tool: "highlighter" }], ["tool", { tool: "zoom" }], ["ink", { op: "undo" }],
			["layout", { kind: "split" }], ["layout", { kind: "wide" }], ["layout", { kind: "full" }], ["ink", { op: "off" }], ["ink", { op: "clear" }],
		],
	},
	{
		name: "Thể thao",
		keys: [
			["score", { team: "a", op: "point" }], ["score", { team: "a", op: "minus" }], ["timer", { which: "match", op: "toggle" }], ["score", { team: "b", op: "minus" }], ["score", { team: "b", op: "point" }],
			["overlay", { item: "score" }], ["score", { op: "undo" }], ["score", { op: "next_set" }], ["score", { op: "swap" }], ["timer", { which: "match", op: "reset" }],
			["overlay", { item: "logo" }], ["overlay", { item: "lower" }], ["overlay", { item: "ticker" }], ["overlay", { item: "info" }], ["overlay", { item: "all" }],
		],
	},
];
